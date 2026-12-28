/// Who the process belongs to, as far as evidence goes. Only `Proven` lets a
/// close signal it: a session service is `Protected` and a process with no
/// evidence either way is `Unproven`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ownership {
    Proven,
    Protected,
    Unproven,
}
