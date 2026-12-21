#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::system) struct ClientView {
    pub(in crate::system) hidden: bool,
    pub(in crate::system) other_desktop: Option<u32>,
}
