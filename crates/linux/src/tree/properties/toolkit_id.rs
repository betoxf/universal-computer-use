use super::toolkit_trust::CoordinateCalibration;

/// The toolkit an application reports on its root, when it answered, and the
/// coordinate space its top-level frames were observed to report in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ToolkitId {
    pub(crate) name: Option<String>,
    pub(crate) version: Option<String>,
    pub(crate) calibration: CoordinateCalibration,
}
