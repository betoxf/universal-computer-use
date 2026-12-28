use super::retained_token::RetainedToken;
use crate::system::process::process_identity::{self, ProcessIdentity};
use crate::tree::AXElement;
use agent_desktop_core::{AdapterError, Deadline, IdentifierEvidence};
use core_foundation::{
    base::TCFType,
    data::{CFData, CFDataRef},
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, c_void};
use std::sync::OnceLock;

const TOKEN_PREFIX: &str = "axtok1:";
const RTLD_DEFAULT: *mut c_void = -2_isize as *mut c_void;
const RTLD_LAZY: i32 = 0x1;
const APPLICATION_SERVICES: &CStr =
    c"/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices";

type TokenCreate = unsafe extern "C" fn(accessibility_sys::AXUIElementRef) -> CFDataRef;
type TokenResolve = unsafe extern "C" fn(CFDataRef) -> accessibility_sys::AXUIElementRef;

/// What a saved remote token says about the element it names in this process.
pub(crate) enum TokenLookup {
    NotAToken,
    Unavailable,
    Dead,
    Live(AXElement, Option<ProcessIdentity>),
}

struct Symbols {
    create: TokenCreate,
    resolve: TokenResolve,
}

thread_local! {
    static OBSERVED_PROCESSES: RefCell<Option<HashMap<i32, Option<ProcessIdentity>>>> =
        const { RefCell::new(None) };
}

/// The process-instance lookups of one observation. A walk visits many elements
/// of the same process, and every token capture would otherwise ask libproc for
/// that identity twice; inside this scope the answer is read once per pid and
/// reused for the rest of the walk. Outside it no answer is kept, so a capture
/// made on its own reads the process as it always did.
pub(crate) struct ObservedProcesses {
    previous: Option<HashMap<i32, Option<ProcessIdentity>>>,
}

impl ObservedProcesses {
    pub(crate) fn open() -> Self {
        let previous = OBSERVED_PROCESSES.with(|slot| slot.borrow_mut().replace(HashMap::new()));
        Self { previous }
    }
}

impl Drop for ObservedProcesses {
    fn drop(&mut self) {
        let previous = self.previous.take();
        OBSERVED_PROCESSES.with(|slot| *slot.borrow_mut() = previous);
    }
}

/// The instance of `pid` this observation has already confirmed, or the first
/// read of it. A pid that is gone, or whose launch time no longer matches the
/// instance that was asked for, has no identity to name.
fn observed_process(pid: i32) -> Result<Option<ProcessIdentity>, AdapterError> {
    let cached = OBSERVED_PROCESSES.with(|slot| {
        let cache = slot.borrow();
        cache.as_ref().and_then(|cache| cache.get(&pid).copied())
    });
    if let Some(cached) = cached {
        return Ok(cached);
    }
    let owner = match ProcessIdentity::capture(pid)? {
        Some(owner) if owner.still_matches()? => Some(owner),
        _ => None,
    };
    OBSERVED_PROCESSES.with(|slot| {
        if let Some(cache) = slot.borrow_mut().as_mut() {
            cache.insert(pid, owner);
        }
    });
    Ok(owner)
}

/// Saves the element token with its owning process instance. A hosted control
/// can belong to a different process from the app whose tree contains it, so
/// the identity is read from the element rather than assumed. Callers that reach
/// an element without asking for identifier evidence have no use for a token and
/// skip this entirely.
pub(crate) fn capture(
    element: &AXElement,
    deadline: Deadline,
) -> Result<Option<String>, AdapterError> {
    if element.0.is_null() {
        return Err(AdapterError::stale_ref_because(
            "Cannot take a native object token from a null element",
        ));
    }
    let Some(symbols) = symbols() else {
        return Ok(None);
    };
    let pid = crate::tree::properties::ax_ipc::pid(element, deadline)
        .map_err(|error| crate::tree::surface_read::map_error("AXPid", error))?;
    let Some(owner) = observed_process(pid)? else {
        return Ok(None);
    };
    let data = unsafe { (symbols.create)(element.0) };
    if data.is_null() {
        return Ok(None);
    }
    let data = unsafe { CFData::wrap_under_create_rule(data) };
    let owner =
        agent_desktop_core::ProcessIdentity::new(process_identity::from_pid_t(pid)?, owner.token());
    Ok(Some(RetainedToken::encode(&owner, data.bytes())))
}

/// The element a raw token names in this process, or `None` when the private
/// symbols are missing or no element carries it.
pub(crate) fn element_from_bytes(bytes: &[u8]) -> Option<AXElement> {
    let symbols = symbols()?;
    let data = CFData::from_buffer(bytes);
    let element = unsafe { (symbols.resolve)(data.as_concrete_TypeRef()) };
    (!element.is_null()).then_some(AXElement(element))
}

/// Resolves a saved token to the element it names, or says why it could not.
pub(crate) fn resolve_token(token: &str) -> Result<TokenLookup, AdapterError> {
    if !agent_desktop_core::refs::ref_identity::is_element_token(token) {
        return Ok(TokenLookup::NotAToken);
    }
    let Some(symbols) = symbols() else {
        return Ok(TokenLookup::Unavailable);
    };
    let Some(token) = RetainedToken::decode(token) else {
        return Ok(TokenLookup::Dead);
    };
    let owner = match token.owner {
        Some(owner) => {
            let pid = process_identity::to_pid_t(owner.pid)?;
            match ProcessIdentity::capture(pid)?.filter(|current| current.token() == owner.instance)
            {
                Some(current) => Some(current),
                None => return Ok(TokenLookup::Dead),
            }
        }
        None => None,
    };
    let data = CFData::from_buffer(&token.bytes);
    let element = unsafe { (symbols.resolve)(data.as_concrete_TypeRef()) };
    if element.is_null() {
        return Ok(TokenLookup::Dead);
    }
    Ok(TokenLookup::Live(AXElement(element), owner))
}

/// A ref saved before core tagged element tokens carries the bare token. Its
/// token would go unchecked, so it is refused rather than resolved by its
/// recorded fields alone.
pub(crate) fn refuse_untagged_token(
    entry: &agent_desktop_core::RefEntry,
) -> Result<(), AdapterError> {
    match entry.identity.retained_object.as_deref() {
        Some(value) if value.starts_with(TOKEN_PREFIX) => Err(
            agent_desktop_core::refs::resolve_errors::element_token_stale(entry, "legacy", None),
        ),
        _ => Ok(()),
    }
}

pub(crate) fn evidence(
    token: Option<String>,
    identifiers: IdentifierEvidence,
) -> IdentifierEvidence {
    match token {
        Some(token) => identifiers.with_element_token(&token),
        None => identifiers,
    }
}

/// Whether this macOS build can create and resolve element tokens.
pub(crate) fn tokens_available() -> bool {
    symbols().is_some()
}

fn symbols() -> Option<&'static Symbols> {
    static SYMBOLS: OnceLock<Option<Symbols>> = OnceLock::new();
    SYMBOLS.get_or_init(load_symbols).as_ref()
}

fn load_symbols() -> Option<Symbols> {
    lookup_symbols(RTLD_DEFAULT).or_else(|| {
        let handle = unsafe { dlopen(APPLICATION_SERVICES.as_ptr(), RTLD_LAZY) };
        if handle.is_null() {
            None
        } else {
            lookup_symbols(handle)
        }
    })
}

fn lookup_symbols(handle: *mut c_void) -> Option<Symbols> {
    let create = symbol(handle, c"_AXUIElementRemoteTokenCreate")?;
    let resolve = symbol(handle, c"_AXUIElementCreateWithRemoteToken")?;
    Some(Symbols {
        create: unsafe { std::mem::transmute::<*mut c_void, TokenCreate>(create) },
        resolve: unsafe { std::mem::transmute::<*mut c_void, TokenResolve>(resolve) },
    })
}

fn symbol(handle: *mut c_void, name: &CStr) -> Option<*mut c_void> {
    let symbol = unsafe { dlsym(handle, name.as_ptr()) };
    (!symbol.is_null()).then_some(symbol)
}

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const std::ffi::c_char) -> *mut c_void;
    fn dlopen(path: *const std::ffi::c_char, mode: i32) -> *mut c_void;
}
