//! Output capture over shared-memory Wayland protocols: `ext-image-copy-capture-v1`
//! first, `wlr-screencopy` second. The caller owns the fallback to the portal.
//! Property: a capture ends in exactly one of an image, `Unsupported`, `Stopped`
//! or `Failed`; a session never has two live frames; no file is written.
use agent_desktop_core::{Deadline, ImageBuffer};
use std::path::Path;

use wayland_client::protocol::{wl_output::WlOutput, wl_shm::WlShm};
use wayland_client::{Dispatch, Proxy, QueueHandle};
use wayland_protocols::ext::image_capture_source::v1::client as source;
use wayland_protocols::ext::image_copy_capture::v1::client as copy;
use wayland_protocols_wlr::screencopy::v1::client as wlr;

use copy::ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1 as ExtFrame;
use copy::ext_image_copy_capture_manager_v1::{
    ExtImageCopyCaptureManagerV1 as CopyManager, Options,
};
use copy::ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1 as ExtSession;
use source::ext_image_capture_source_v1::ExtImageCaptureSourceV1 as Source;
use source::ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1 as SourceManager;
use wlr::zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1 as WlrFrame;
use wlr::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1 as WlrManager;

use super::png_encode::encode_png;
use super::wayland_copy_model::{CopyFailure, Format, Layout, ShmBuffer, Transform};
use super::wayland_copy_model::{Verdict, WlrMachine, upright};
use super::wayland_copy_wire::{Seen, State};
use crate::system::display::wayland_registry::{Link, open};

const MAX_ATTEMPTS: u32 = 3;
const NO_FORMAT: &str = "The compositor offers no shared-memory format this tool reads";

fn unsupported(what: &str) -> CopyFailure {
    CopyFailure::Unsupported(format!("The compositor does not offer {what}"))
}

fn broken(error: impl std::fmt::Display) -> CopyFailure {
    CopyFailure::failed(format!(
        "The Wayland connection failed during capture: {error}"
    ))
}

fn timed_out(deadline: Deadline) -> CopyFailure {
    CopyFailure::Failed(deadline.timeout_error())
}

fn gone(when: &str) -> CopyFailure {
    CopyFailure::Stopped(format!("The display went away {when}"))
}

struct Capture {
    link: Link<State>,
    state: State,
    shm: WlShm,
    outputs: Vec<WlOutput>,
}

impl Capture {
    /// Opens the capture over the one Wayland connect of the adapter. A socket
    /// nobody answers on, or a compositor with no `wl_shm`, is unsupported.
    fn open(path: &Path, deadline: Deadline) -> Result<Self, CopyFailure> {
        let mut link = open::<State>(path, deadline)
            .map_err(CopyFailure::Failed)?
            .ok_or_else(|| unsupported("a reachable socket"))?;
        let mut state = State::default();
        link.roundtrip(&mut state, deadline)
            .map_err(CopyFailure::Failed)?;
        let qh = link.handle();
        let shm = bind_global::<WlShm, _>(&link, &state, 1, &qh, ())
            .ok_or_else(|| unsupported("wl_shm"))?;
        let mut outputs = Vec::new();
        for (at, (global, version)) in state.record.advertised("wl_output").into_iter().enumerate()
        {
            state.outputs.push(Seen {
                global,
                name: None,
                transform: Transform::Normal,
            });
            outputs.push(
                link.registry()
                    .bind::<WlOutput, _, _>(global, version.min(4), &qh, at),
            );
        }
        link.roundtrip(&mut state, deadline)
            .map_err(CopyFailure::Failed)?;
        Ok(Self {
            link,
            state,
            shm,
            outputs,
        })
    }

    fn pick(&self, name: Option<&str>) -> Result<usize, CopyFailure> {
        let found = self
            .state
            .outputs
            .iter()
            .position(|o| name.is_none_or(|w| o.name.as_deref() == Some(w)));
        found.ok_or_else(|| {
            CopyFailure::failed("The requested display is not advertised by the compositor")
        })
    }

    fn advertises(&self, interface: &str, global: Option<u32>) -> bool {
        let found = self.state.record.advertised(interface);
        found
            .iter()
            .any(|(name, _)| global.is_none_or(|wanted| *name == wanted))
    }

    fn bind<I: Proxy + 'static, U: Send + Sync + 'static>(
        &self,
        newest: u32,
        data: U,
    ) -> Option<(I, u32)>
    where
        State: Dispatch<I, U>,
    {
        bind_global(&self.link, &self.state, newest, &self.link.handle(), data).map(|proxy: I| {
            let version = proxy.version();
            (proxy, version)
        })
    }

    fn buffer(&self, layout: Layout, format: Format) -> Result<ShmBuffer, CopyFailure> {
        Ok(ShmBuffer::create(
            &self.shm,
            &self.link.handle(),
            layout,
            format,
        )?)
    }

    fn settle(&mut self, deadline: Deadline) -> Result<(), CopyFailure> {
        match self.link.roundtrip(&mut self.state, deadline) {
            Ok(true) => Ok(()),
            Ok(false) => Err(broken("the stream closed")),
            Err(error) => Err(CopyFailure::Failed(error)),
        }
    }

    fn flush(&self) -> Result<(), CopyFailure> {
        self.link.flush().map_err(CopyFailure::Failed)
    }

    /// Dispatches until `done` holds. `Ok(false)` means `deadline` ran out first.
    fn wait(
        &mut self,
        deadline: Deadline,
        done: impl Fn(&State) -> bool,
    ) -> Result<bool, CopyFailure> {
        self.link
            .wait(&mut self.state, deadline, done)
            .map_err(CopyFailure::Failed)
    }
}

fn bind_global<I: Proxy + 'static, U: Send + Sync + 'static>(
    link: &Link<State>,
    state: &State,
    newest: u32,
    qh: &QueueHandle<State>,
    data: U,
) -> Option<I>
where
    State: Dispatch<I, U>,
{
    let (global, version) = state
        .record
        .advertised(I::interface().name)
        .first()
        .copied()?;
    Some(link.registry().bind(global, version.min(newest), qh, data))
}

struct Guard<T>(T, fn(&T));

impl<T> Drop for Guard<T> {
    fn drop(&mut self) {
        (self.1)(&self.0);
    }
}

type Session = Guard<(Source, ExtSession)>;

fn open_session(cap: &Capture, index: usize) -> Result<Session, CopyFailure> {
    let qh = cap.link.handle();
    let manager = cap.bind::<CopyManager, _>(1, ());
    let sources = cap.bind::<SourceManager, _>(1, ());
    let (Some((manager, _)), Some((sources, _))) = (manager, sources) else {
        return Err(unsupported("ext-image-copy-capture"));
    };
    let source = sources.create_source(&cap.outputs[index], &qh, ());
    let session = manager.create_session(&source, Options::empty(), &qh, ());
    Ok(Guard((source, session), |(source, session)| {
        session.destroy();
        source.destroy();
    }))
}

/// Frames on an open session until one completes. A change of constraints
/// reallocates inside `deadline`; the third change in a row fails. A frame that
/// never completes is cancelled at `deadline` by destroying it.
fn run_ext(
    cap: &mut Capture,
    session: &Session,
    deadline: Deadline,
) -> Result<ImageBuffer, CopyFailure> {
    let mut seen = 0;
    for _ in 0..MAX_ATTEMPTS {
        if !cap.wait(deadline, |s| s.ext.done_count > seen || s.ext.stopped)? {
            return Err(timed_out(deadline));
        }
        if cap.state.ext.stopped {
            return Err(gone("before it could be captured"));
        }
        seen = cap.state.ext.done_count;
        let batch = cap.state.ext.current.clone().unwrap_or_default();
        let format =
            Format::choose(&batch.formats).ok_or(CopyFailure::Unsupported(NO_FORMAT.into()))?;
        let (width, height) = batch
            .size
            .ok_or_else(|| CopyFailure::failed("The compositor announced no size"))?;
        let buffer = cap.buffer(Layout::tight(width, height)?, format)?;
        let generation = cap.state.ext.begin();
        let frame = Guard(
            session.0.1.create_frame(&cap.link.handle(), generation),
            ExtFrame::destroy,
        );
        frame.0.attach_buffer(&buffer.buffer);
        frame.0.damage_buffer(0, 0, width as i32, height as i32);
        frame.0.capture();
        cap.flush()?;
        if !cap.wait(deadline, |s| s.ext.verdict() != Verdict::Waiting)? {
            return Err(timed_out(deadline));
        }
        match cap.state.ext.verdict() {
            Verdict::Ready(transform) => return finish(&buffer, transform, false),
            Verdict::Retry => {}
            Verdict::Stopped => return Err(gone("during capture")),
            Verdict::Waiting | Verdict::Failed => {
                return Err(CopyFailure::failed(
                    "The compositor could not copy the display",
                ));
            }
        }
    }
    Err(CopyFailure::failed(
        "The display kept changing its capture size",
    ))
}

/// The screencopy route. The compositor chooses size and stride, so the stride is
/// checked and never padded. The protocol has no transform event: the output's
/// `wl_output` transform is read before the copy and again after it, and a change
/// between them fails the capture instead of returning a wrongly rotated image.
fn run_wlr(
    cap: &mut Capture,
    index: usize,
    deadline: Deadline,
) -> Result<ImageBuffer, CopyFailure> {
    let qh = cap.link.handle();
    let (manager, version) = cap
        .bind::<WlrManager, _>(3, ())
        .ok_or_else(|| unsupported("wlr-screencopy"))?;
    cap.settle(deadline)?;
    let transform = cap.state.outputs[index].transform;
    cap.state.wlr = WlrMachine::default();
    let frame = Guard(
        manager.capture_output(0, &cap.outputs[index], &qh, ()),
        WlrFrame::destroy,
    );
    cap.flush()?;
    if !cap.wait(deadline, |s| s.wlr.offers_ready(version))? {
        return Err(timed_out(deadline));
    }
    if cap.state.wlr.end.is_none() {
        let (offer, format) = cap
            .state
            .wlr
            .offer
            .ok_or(CopyFailure::Unsupported(NO_FORMAT.into()))?;
        let buffer = cap.buffer(
            Layout::new(offer.width, offer.height, offer.stride)?,
            format,
        )?;
        frame.0.copy(&buffer.buffer);
        cap.flush()?;
        if !cap.wait(deadline, |s| s.wlr.end.is_some())? {
            return Err(timed_out(deadline));
        }
        if let Some(Ok(y_invert)) = cap.state.wlr.end {
            cap.settle(deadline)?;
            if cap.state.outputs[index].transform != transform {
                return Err(CopyFailure::failed(
                    "The display was rotated during capture",
                ));
            }
            return finish(&buffer, transform, y_invert);
        }
    }
    cap.settle(deadline)?;
    let global = cap.state.outputs[index].global;
    Err(if cap.advertises("wl_output", Some(global)) {
        CopyFailure::failed("The compositor could not copy the display")
    } else {
        gone("during capture")
    })
}

fn finish(
    buffer: &ShmBuffer,
    transform: Transform,
    y_invert: bool,
) -> Result<ImageBuffer, CopyFailure> {
    let bytes = buffer.read_after_ready()?;
    let image = upright(&bytes, &buffer.layout, buffer.format, transform, y_invert)?;
    Ok(encode_png(
        &image.rgb,
        image.width as u32,
        image.height as u32,
        1.0,
    )?)
}

/// Captures the output named `output`, or the first one when `None`, as a PNG. `deadline`
/// bounds the call. When screencopy is also advertised the ext route gets half
/// of it, so a disabled or idle output cannot spend the second route's time.
pub(crate) fn capture_output(
    socket: &Path,
    output: Option<&str>,
    deadline: Deadline,
) -> Result<ImageBuffer, CopyFailure> {
    let mut cap = Capture::open(socket, deadline)?;
    let index = cap.pick(output)?;
    let first_deadline = if cap.advertises("zwlr_screencopy_manager_v1", None) {
        deadline.capped(deadline.remaining() / 2)
    } else {
        deadline
    };
    let first = match open_session(&cap, index)
        .and_then(|session| run_ext(&mut cap, &session, first_deadline))
    {
        Err(CopyFailure::Stopped(why)) => return Err(CopyFailure::Stopped(why)),
        Err(failure) => failure,
        done => return done,
    };
    match run_wlr(&mut cap, index, deadline) {
        Err(CopyFailure::Unsupported(_)) if !matches!(first, CopyFailure::Unsupported(_)) => {
            Err(first)
        }
        other => other,
    }
}

#[cfg(test)]
#[path = "wayland_copy_tests.rs"]
mod tests;
