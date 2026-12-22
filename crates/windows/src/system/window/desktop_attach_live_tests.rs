use super::*;
use crate::system::window::window_enum::enumerate_top_level;
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::System::StationsAndDesktops::{
    CloseDesktop, CreateDesktopW, DESKTOP_CREATEWINDOW, SetThreadDesktop,
};
use windows_sys::Win32::UI::WindowsAndMessaging::EnumWindows;

unsafe extern "system" fn ignore(_window: windows_sys::Win32::Foundation::HWND, _: isize) -> i32 {
    1
}

fn on_unreadable_desktop(name: &str, body: impl FnOnce() + Send + 'static) {
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    std::thread::spawn(move || {
        let desktop = unsafe {
            CreateDesktopW(
                name.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                DESKTOP_CREATEWINDOW,
                std::ptr::null(),
            )
        };
        assert!(!desktop.is_null(), "CreateDesktopW: {}", unsafe {
            GetLastError()
        });
        assert_ne!(unsafe { SetThreadDesktop(desktop) }, 0, "SetThreadDesktop");
        body();
        unsafe { CloseDesktop(desktop) };
    })
    .join()
    .expect("the sandbox thread finishes");
}

fn default_desktop_is_openable() -> bool {
    use windows_sys::Win32::System::StationsAndDesktops::{
        DESKTOP_ENUMERATE, DESKTOP_READOBJECTS, DESKTOP_SWITCHDESKTOP, OpenDesktopW,
    };
    let name: Vec<u16> = "Default".encode_utf16().chain(Some(0)).collect();
    let desktop = unsafe {
        OpenDesktopW(
            name.as_ptr(),
            0,
            0,
            DESKTOP_READOBJECTS | DESKTOP_ENUMERATE | DESKTOP_SWITCHDESKTOP,
        )
    };
    let openable = !desktop.is_null();
    if openable {
        unsafe { CloseDesktop(desktop) };
    }
    openable
}

#[test]
fn a_thread_on_a_desktop_it_cannot_read_attaches_to_default_or_reports_why_it_could_not() {
    let openable = default_desktop_is_openable();
    on_unreadable_desktop("c07-unreadable-recovery", move || {
        let raw = unsafe { EnumWindows(Some(ignore), 0) };
        assert_eq!(
            raw, 0,
            "the precondition: EnumWindows fails on this desktop"
        );
        println!("raw failure last error: {}", unsafe { GetLastError() });

        let front = crate::system::window::window_front::read_front(
            agent_desktop_core::Deadline::detached_after(1_000).expect("deadline"),
        );
        if openable {
            front.expect("the front read recovers on the Default desktop");
        } else {
            let error = front.expect_err("no Default desktop to read the front from");
            println!(
                "front diagnostic: {}",
                error.platform_detail.unwrap_or_default()
            );
        }

        let outcome = enumerate_top_level(|_| true);
        if openable {
            outcome.expect("the enumeration recovers on the Default desktop");
            assert_eq!(current_context().desktop.as_deref(), Some("Default"));
        } else {
            let error = outcome.expect_err("no Default desktop to attach to");
            let details = error.details.expect("details");
            assert!(details["desktop_attach_error"].is_u64(), "{details}");
            assert!(details["window_station"].is_string(), "{details}");
            println!("diagnostic: {}", error.platform_detail.unwrap_or_default());
        }
    });
}

#[test]
fn the_context_of_a_failed_enumeration_reports_station_and_session_when_the_desktop_is_unreadable()
{
    on_unreadable_desktop("c07-unreadable-context", || {
        let failure = EnumFailure {
            first_error: 5,
            attach_error: Some(5),
            retry_error: None,
        };
        let error = enumeration_failure(failure, &current_context());
        let detail = error.platform_detail.expect("platform detail");
        assert!(detail.contains("station: "), "{detail}");
        assert!(detail.contains("session: "), "{detail}");
        let details = error.details.expect("details");
        assert!(details["window_station"].is_string(), "{details}");
        assert!(error.suggestion.is_some());
        println!("diagnostic: {detail}");
    });
}
