//! Event handlers of the capture queue. They only translate protocol events into
//! calls on the pure machines in `wayland_copy_model`; no decision lives here.
use wayland_client::protocol::wl_callback::{Event as CallbackEvent, WlCallback};
use wayland_client::protocol::wl_registry::{Event as RegistryEvent, WlRegistry};
use wayland_client::protocol::{wl_buffer::WlBuffer, wl_output, wl_output::WlOutput};
use wayland_client::protocol::{wl_shm::WlShm, wl_shm_pool::WlShmPool};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::ext::image_capture_source::v1::client as source;
use wayland_protocols::ext::image_copy_capture::v1::client as copy;
use wayland_protocols_wlr::screencopy::v1::client as wlr;

use copy::ext_image_copy_capture_frame_v1::{
    self as ext_frame, ExtImageCopyCaptureFrameV1 as ExtFrame,
};
use copy::ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1 as CopyManager;
use copy::ext_image_copy_capture_session_v1::{
    self as ext_session, ExtImageCopyCaptureSessionV1 as ExtSession,
};
use source::ext_image_capture_source_v1::ExtImageCaptureSourceV1 as Source;
use source::ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1 as SourceManager;
use wlr::zwlr_screencopy_frame_v1::{self as wlr_frame, ZwlrScreencopyFrameV1 as WlrFrame};
use wlr::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1 as WlrManager;

use crate::system::display::wayland_registry::{HoldsRegistry, RegistryRecord};

use super::wayland_copy_model::{ExtMachine, Fail, Offer, Transform, WlrMachine};

type Conn = Connection;
type Qh = QueueHandle<State>;

pub(super) struct Seen {
    pub(super) global: u32,
    pub(super) name: Option<String>,
    pub(super) transform: Transform,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) record: RegistryRecord,
    pub(super) outputs: Vec<Seen>,
    pub(super) ext: ExtMachine,
    pub(super) wlr: WlrMachine,
}

fn code<T: Into<u32> + Copy>(value: WEnum<T>) -> u32 {
    match value {
        WEnum::Value(known) => known.into(),
        WEnum::Unknown(raw) => raw,
    }
}

fn wire_transform(value: WEnum<wl_output::Transform>) -> Transform {
    Transform::from_wire(code(value)).unwrap_or(Transform::Normal)
}

delegate_noop!(State: ignore WlShm);
delegate_noop!(State: WlShmPool);
delegate_noop!(State: ignore WlBuffer);
delegate_noop!(State: CopyManager);
delegate_noop!(State: SourceManager);
delegate_noop!(State: Source);
delegate_noop!(State: WlrManager);

macro_rules! handler {
    ($proxy:ty, $data:ty, |$s:ident, $event:ident: $kind:ty, $d:ident| $body:expr) => {
        impl Dispatch<$proxy, $data> for State {
            fn event($s: &mut Self, _: &$proxy, $event: $kind, $d: &$data, _: &Conn, _: &Qh) {
                $body
            }
        }
    };
}

handler!(WlRegistry, (), |s, event: RegistryEvent, _d| s
    .record
    .apply(event));

handler!(WlCallback, (), |s, event: CallbackEvent, _d| s
    .record
    .finish_sync(event));

impl HoldsRegistry for State {
    fn record(&mut self) -> &mut RegistryRecord {
        &mut self.record
    }
}

handler!(WlOutput, usize, |s, event: wl_output::Event, at| {
    if let Some(seen) = s.outputs.get_mut(*at) {
        match event {
            wl_output::Event::Name { name } => seen.name = Some(name),
            wl_output::Event::Geometry { transform, .. } => {
                seen.transform = wire_transform(transform)
            }
            _ => {}
        }
    }
});

handler!(
    ExtSession,
    (),
    |s, event: ext_session::Event, _d| match event {
        ext_session::Event::BufferSize { width, height } =>
            s.ext.pending.size = Some((width, height)),
        ext_session::Event::ShmFormat { format } => s.ext.pending.formats.push(code(format)),
        ext_session::Event::Done => s.ext.done(),
        ext_session::Event::Stopped => s.ext.stopped = true,
        _ => {}
    }
);

handler!(
    ExtFrame,
    u32,
    |s, event: ext_frame::Event, frame| match event {
        ext_frame::Event::Transform { transform } =>
            s.ext.transform(*frame, wire_transform(transform)),
        ext_frame::Event::Ready => s.ext.end(*frame, Ok(())),
        ext_frame::Event::Failed { reason } => s.ext.end(
            *frame,
            Err(match reason {
                WEnum::Value(ext_frame::FailureReason::BufferConstraints) =>
                    Fail::BufferConstraints,
                WEnum::Value(ext_frame::FailureReason::Stopped) => Fail::Stopped,
                _ => Fail::Unknown,
            })
        ),
        _ => {}
    }
);

handler!(WlrFrame, (), |s, event: wlr_frame::Event, _d| match event {
    wlr_frame::Event::Buffer {
        format,
        width,
        height,
        stride,
    } => {
        s.wlr.offer(Offer {
            format: code(format),
            width,
            height,
            stride,
        });
    }
    wlr_frame::Event::BufferDone => s.wlr.closed = true,
    wlr_frame::Event::Flags { flags } =>
        s.wlr.flags = flags.into_result().map_or(0, |known| known.bits()),
    wlr_frame::Event::Ready { .. } => s.wlr.ready(),
    wlr_frame::Event::Failed => s.wlr.failed(),
    _ => {}
});
