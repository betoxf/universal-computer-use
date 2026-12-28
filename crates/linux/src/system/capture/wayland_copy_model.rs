//! The pure model of Wayland output capture: checked buffer layout, the four
//! measured 8-bit formats, undoing the output transform and `y_invert`, and the
//! event state machines of the ext and screencopy routes.
use std::fs::File;
use std::os::fd::AsFd;
use std::os::unix::fs::FileExt;

use agent_desktop_core::{AdapterError, ErrorCode};
use rustix::fs::{MemfdFlags, memfd_create};
use wayland_client::protocol::{
    wl_buffer::WlBuffer, wl_shm, wl_shm::WlShm, wl_shm_pool::WlShmPool,
};
use wayland_client::{Dispatch, QueueHandle};

use super::pixels::MAX_PIXELS;

const BYTES_PER_PIXEL: usize = 4;

/// Why a route produced no image. `Unsupported`, `Failed` and `Stopped` let the
/// next route run; `Stopped` means this session is over (P8-10).
#[derive(Debug)]
pub(crate) enum CopyFailure {
    Unsupported(String),
    Stopped(String),
    Failed(AdapterError),
}

impl CopyFailure {
    pub(crate) fn failed(reason: impl Into<String>) -> Self {
        Self::Failed(AdapterError::new(ErrorCode::ActionFailed, reason))
    }
}

impl From<AdapterError> for CopyFailure {
    fn from(error: AdapterError) -> Self {
        Self::Failed(error)
    }
}

impl From<CopyFailure> for AdapterError {
    fn from(failure: CopyFailure) -> Self {
        match failure {
            CopyFailure::Unsupported(why) => {
                AdapterError::new(ErrorCode::PlatformNotSupported, why)
            }
            CopyFailure::Stopped(why) => AdapterError::new(ErrorCode::ActionFailed, why),
            CopyFailure::Failed(error) => error,
        }
    }
}

fn refused(what: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        format!("The compositor offered an unusable capture buffer: {what}"),
    )
}

/// The `wl_output.transform` of the captured output. Raw buffers are never
/// swapped by the compositor; the image is upright only after this is undone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Transform {
    Normal,
    Rotate90,
    Rotate180,
    Rotate270,
    Flipped,
    Flipped90,
    Flipped180,
    Flipped270,
}

impl Transform {
    pub(crate) const ALL: [Self; 8] = [
        Self::Normal,
        Self::Rotate90,
        Self::Rotate180,
        Self::Rotate270,
        Self::Flipped,
        Self::Flipped90,
        Self::Flipped180,
        Self::Flipped270,
    ];

    pub(crate) fn from_wire(code: u32) -> Option<Self> {
        Self::ALL.get(code as usize).copied()
    }

    fn quarters(self) -> usize {
        (self as usize) % 4
    }

    fn is_flipped(self) -> bool {
        (self as usize) >= 4
    }
}

/// The advertised formats that are read. Any other format is unsupported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Xrgb8888,
    Argb8888,
    Xbgr8888,
    Abgr8888,
}

impl Format {
    const PREFERENCE: [Self; 4] = [
        Self::Xrgb8888,
        Self::Argb8888,
        Self::Xbgr8888,
        Self::Abgr8888,
    ];

    pub(crate) fn wire(self) -> u32 {
        match self {
            Self::Argb8888 => 0,
            Self::Xrgb8888 => 1,
            Self::Xbgr8888 => 0x3432_4258,
            Self::Abgr8888 => 0x3432_4241,
        }
    }

    pub(crate) fn choose(offered: &[u32]) -> Option<Self> {
        Self::PREFERENCE
            .into_iter()
            .find(|format| offered.contains(&format.wire()))
    }

    fn red_first(self) -> bool {
        matches!(self, Self::Xbgr8888 | Self::Abgr8888)
    }
}

/// A buffer shape that passed every check the compositor enforces by killing the
/// connection: positive sizes, `stride >= width * 4`, and a pool size that fits
/// the protocol's signed 32-bit fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Layout {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) stride: usize,
}

impl Layout {
    pub(crate) fn new(width: u32, height: u32, stride: u32) -> Result<Self, AdapterError> {
        let (w, h, s) = (u64::from(width), u64::from(height), u64::from(stride));
        if w == 0 || h == 0 || w * h > MAX_PIXELS {
            return Err(refused("its size is zero or past the pixel limit"));
        }
        if s < w * BYTES_PER_PIXEL as u64 {
            return Err(refused("its stride is shorter than one row"));
        }
        let fields = [w, h, s, s * h];
        if fields.iter().any(|field| *field > i32::MAX as u64) {
            return Err(refused("it does not fit the protocol's size fields"));
        }
        Ok(Self {
            width: width as usize,
            height: height as usize,
            stride: stride as usize,
        })
    }

    pub(crate) fn tight(width: u32, height: u32) -> Result<Self, AdapterError> {
        Self::new(width, height, width.saturating_mul(BYTES_PER_PIXEL as u32))
    }

    pub(crate) fn byte_len(&self) -> usize {
        self.stride * self.height
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Upright {
    pub(crate) rgb: Vec<u8>,
    pub(crate) width: usize,
    pub(crate) height: usize,
}

/// Opaque upright RGB from raw rows. With wire name N the raw buffer is
/// `rotate_ccw_N(flip_horizontal_if_flipped(logical))`, so the upright image is
/// the raw rotated clockwise by N, then flipped if the name is `Flipped*`. A set
/// `y_invert` means rows arrived bottom to top and is undone first. The alpha or
/// padding byte is dropped.
pub(crate) fn upright(
    bytes: &[u8],
    layout: &Layout,
    format: Format,
    transform: Transform,
    y_invert: bool,
) -> Result<Upright, AdapterError> {
    if bytes.len() < layout.byte_len() {
        return Err(AdapterError::internal(
            "The capture buffer is shorter than its layout",
        ));
    }
    let (raw_w, raw_h) = (layout.width, layout.height);
    let (width, height) = if transform.quarters() % 2 == 1 {
        (raw_h, raw_w)
    } else {
        (raw_w, raw_h)
    };
    let mut rgb = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        for x in 0..width {
            let turned = if transform.is_flipped() {
                width - 1 - x
            } else {
                x
            };
            let (src_x, src_y) = match transform.quarters() {
                0 => (turned, y),
                1 => (y, raw_h - 1 - turned),
                2 => (raw_w - 1 - turned, raw_h - 1 - y),
                _ => (raw_w - 1 - y, turned),
            };
            let src_y = if y_invert { raw_h - 1 - src_y } else { src_y };
            let at = src_y * layout.stride + src_x * BYTES_PER_PIXEL;
            let pixel = &bytes[at..at + BYTES_PER_PIXEL];
            rgb.extend_from_slice(&if format.red_first() {
                [pixel[0], pixel[1], pixel[2]]
            } else {
                [pixel[2], pixel[1], pixel[0]]
            });
        }
    }
    Ok(Upright { rgb, width, height })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fail {
    Unknown,
    BufferConstraints,
    Stopped,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Batch {
    pub(crate) size: Option<(u32, u32)>,
    pub(crate) formats: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    Waiting,
    Ready(Transform),
    Retry,
    Stopped,
    Failed,
}

/// Model of one ext session and its single live frame. Each `done` replaces the
/// whole batch. A frame event of another generation is stale. A `ready` outranks
/// a stop, because pixels completed before the stop are valid.
#[derive(Debug, Default)]
pub(crate) struct ExtMachine {
    pub(crate) pending: Batch,
    pub(crate) current: Option<Batch>,
    pub(crate) done_count: u32,
    pub(crate) stopped: bool,
    frame: u32,
    transform: Option<Transform>,
    end: Option<Result<(), Fail>>,
}

impl ExtMachine {
    pub(crate) fn done(&mut self) {
        self.current = Some(std::mem::take(&mut self.pending));
        self.done_count += 1;
    }

    pub(crate) fn transform(&mut self, frame: u32, transform: Transform) {
        if frame == self.frame && self.end.is_none() {
            self.transform = Some(transform);
        }
    }

    pub(crate) fn end(&mut self, frame: u32, end: Result<(), Fail>) {
        if frame == self.frame {
            self.end.get_or_insert(end);
        }
    }

    pub(crate) fn begin(&mut self) -> u32 {
        (self.frame, self.transform, self.end) = (self.frame + 1, None, None);
        self.frame
    }

    pub(crate) fn verdict(&self) -> Verdict {
        match self.end {
            Some(Ok(())) => Verdict::Ready(self.transform.unwrap_or(Transform::Normal)),
            Some(Err(Fail::BufferConstraints)) => Verdict::Retry,
            Some(Err(Fail::Stopped)) => Verdict::Stopped,
            Some(Err(Fail::Unknown)) => Verdict::Failed,
            None if self.stopped => Verdict::Stopped,
            None => Verdict::Waiting,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Offer {
    pub(crate) format: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) stride: u32,
}

/// Model of one screencopy frame. The compositor picks size and stride, and
/// `failed` carries no reason. Only bit 0 of the flags is `y_invert`.
#[derive(Debug, Default)]
pub(crate) struct WlrMachine {
    pub(crate) offer: Option<(Offer, Format)>,
    pub(crate) closed: bool,
    pub(crate) flags: u32,
    pub(crate) end: Option<Result<bool, ()>>,
}

impl WlrMachine {
    pub(crate) fn offer(&mut self, offer: Offer) {
        if let (None, Some(format)) = (self.offer, Format::choose(&[offer.format])) {
            self.offer = Some((offer, format));
        }
    }

    pub(crate) fn ready(&mut self) {
        self.end.get_or_insert(Ok(self.flags & 1 != 0));
    }

    pub(crate) fn failed(&mut self) {
        self.end.get_or_insert(Err(()));
    }

    pub(crate) fn offers_ready(&self, version: u32) -> bool {
        self.end.is_some() || self.closed || (version < 3 && self.offer.is_some())
    }
}

/// One anonymous shared-memory buffer, never a named file. Dropping it destroys
/// the buffer and the pool, so a failure path leaves nothing behind.
pub(crate) struct ShmBuffer {
    file: File,
    pool: WlShmPool,
    pub(crate) buffer: WlBuffer,
    pub(crate) layout: Layout,
    pub(crate) format: Format,
}

fn memory(error: impl std::fmt::Display) -> AdapterError {
    AdapterError::internal(format!("The capture memory failed: {error}"))
}

impl ShmBuffer {
    pub(crate) fn create<S>(
        shm: &WlShm,
        qh: &QueueHandle<S>,
        layout: Layout,
        format: Format,
    ) -> Result<Self, AdapterError>
    where
        S: Dispatch<WlShmPool, ()> + Dispatch<WlBuffer, ()> + 'static,
    {
        let wire = wl_shm::Format::try_from(format.wire()).map_err(|_| memory("no wl_shm code"))?;
        let file =
            File::from(memfd_create("agent-desktop-capture", MemfdFlags::CLOEXEC).map_err(memory)?);
        file.set_len(layout.byte_len() as u64).map_err(memory)?;
        let pool = shm.create_pool(file.as_fd(), layout.byte_len() as i32, qh, ());
        let (w, h, s) = (
            layout.width as i32,
            layout.height as i32,
            layout.stride as i32,
        );
        let buffer = pool.create_buffer(0, w, h, s, wire, qh, ());
        Ok(Self {
            file,
            pool,
            buffer,
            layout,
            format,
        })
    }

    pub(crate) fn read_after_ready(&self) -> Result<Vec<u8>, AdapterError> {
        let mut bytes = vec![0u8; self.layout.byte_len()];
        self.file.read_exact_at(&mut bytes, 0).map_err(memory)?;
        Ok(bytes)
    }
}

impl Drop for ShmBuffer {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
    }
}

#[cfg(test)]
#[path = "wayland_copy_model_tests.rs"]
mod tests;
