use crate::{ProcessId, SnapshotSurface, refs::ref_capture_proof::CaptureProof};

/// The outcome of allocating a ref for one node.
pub(crate) enum RefAllocation {
    Allocated(String),
    SkippedInvalidRole,
    SkippedInvalidEntry,
}

#[derive(Clone, Copy)]
pub(crate) struct RefAllocScope<'a> {
    pub(crate) root_ref_id: Option<&'a str>,
    pub(crate) path_prefix: &'a [usize],
}

#[derive(Clone, Copy, Default)]
pub(crate) struct RefAllocOptions {
    pub(crate) include_bounds: bool,
    pub(crate) interactive_only: bool,
    pub(crate) compact: bool,
    pub(crate) force_renderer_accessibility: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct RefAllocSource<'a> {
    pub(crate) pid: ProcessId,
    pub(crate) app: Option<&'a str>,
    pub(crate) window_id: Option<&'a str>,
    pub(crate) window_title: Option<&'a str>,
    pub(crate) window_bounds_hash: Option<u64>,
    pub(crate) process_instance: Option<&'a str>,
    pub(crate) surface: SnapshotSurface,
}

#[derive(Clone, Copy)]
pub(crate) struct RefAllocConfig<'a> {
    pub(crate) options: RefAllocOptions,
    pub(crate) source: RefAllocSource<'a>,
    pub(crate) scope: RefAllocScope<'a>,
    pub(crate) capture: Option<&'a CaptureProof<'a>>,
}
