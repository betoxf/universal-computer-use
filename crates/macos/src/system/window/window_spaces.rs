//! Which windows sit on a Space other than the active one. The window server
//! gives a hidden helper window no Space at all, and a window on another
//! desktop or in full screen a Space that is not the active one, so only the
//! second kind is worth looking for through `off_space_windows`.

#[cfg(target_os = "macos")]
mod imp {
    use core_foundation::{
        array::CFArray,
        base::{CFType, TCFType},
        number::CFNumber,
    };
    use core_foundation_sys::array::CFArrayRef;
    use std::ffi::{c_char, c_void};
    use std::sync::OnceLock;

    const ALL_SPACES_MASK: i32 = 0x7;
    const RTLD_LAZY: i32 = 0x1;
    const SKYLIGHT: &std::ffi::CStr =
        c"/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight";

    type MainConnection = unsafe extern "C" fn() -> i32;
    type ActiveSpace = unsafe extern "C" fn(i32) -> u64;
    type SpacesForWindows = unsafe extern "C" fn(i32, i32, CFArrayRef) -> CFArrayRef;

    struct Symbols {
        connection: MainConnection,
        active: ActiveSpace,
        spaces: SpacesForWindows,
    }

    unsafe extern "C" {
        fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    fn symbols() -> Option<&'static Symbols> {
        static SYMBOLS: OnceLock<Option<Symbols>> = OnceLock::new();
        SYMBOLS.get_or_init(load).as_ref()
    }

    fn load() -> Option<Symbols> {
        let handle = unsafe { dlopen(SKYLIGHT.as_ptr(), RTLD_LAZY) };
        if handle.is_null() {
            return None;
        }
        let find = |name: &std::ffi::CStr| {
            let symbol = unsafe { dlsym(handle, name.as_ptr()) };
            (!symbol.is_null()).then_some(symbol)
        };
        let connection = find(c"CGSMainConnectionID")?;
        let active = find(c"CGSGetActiveSpace")?;
        let spaces = find(c"CGSCopySpacesForWindows")?;
        Some(Symbols {
            connection: unsafe { std::mem::transmute::<*mut c_void, MainConnection>(connection) },
            active: unsafe { std::mem::transmute::<*mut c_void, ActiveSpace>(active) },
            spaces: unsafe { std::mem::transmute::<*mut c_void, SpacesForWindows>(spaces) },
        })
    }

    pub(crate) fn on_another_space(numbers: &[i64]) -> Vec<i64> {
        let Some(symbols) = symbols() else {
            return Vec::new();
        };
        let connection = unsafe { (symbols.connection)() };
        let active = unsafe { (symbols.active)(connection) };
        numbers
            .iter()
            .copied()
            .filter(|number| {
                spaces_of(symbols, connection, *number)
                    .is_some_and(|spaces| super::is_another_space(active, &spaces))
            })
            .collect()
    }

    fn spaces_of(symbols: &Symbols, connection: i32, number: i64) -> Option<Vec<u64>> {
        let window = CFArray::from_CFTypes(&[CFNumber::from(number)]);
        let raw =
            unsafe { (symbols.spaces)(connection, ALL_SPACES_MASK, window.as_concrete_TypeRef()) };
        if raw.is_null() {
            return None;
        }
        let spaces = unsafe { CFArray::<CFType>::wrap_under_create_rule(raw) };
        Some(
            spaces
                .iter()
                .filter_map(|space| space.downcast::<CFNumber>()?.to_i64())
                .filter_map(|space| u64::try_from(space).ok())
                .collect(),
        )
    }
}

#[cfg(target_os = "macos")]
pub(crate) use imp::on_another_space;

#[cfg(not(target_os = "macos"))]
pub(crate) fn on_another_space(_numbers: &[i64]) -> Vec<i64> {
    Vec::new()
}

#[cfg(target_os = "macos")]
fn is_another_space(active: u64, spaces: &[u64]) -> bool {
    !spaces.is_empty() && !spaces.contains(&active)
}

#[cfg(test)]
#[path = "window_spaces_tests.rs"]
mod tests;
