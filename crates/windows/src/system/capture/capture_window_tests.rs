use agent_desktop_core::ErrorCode;

#[test]
fn printwindow_access_denied_maps_to_perm_denied() {
    unsafe { windows_sys::Win32::Foundation::SetLastError(5) };
    let error = super::win32_last_error("PrintWindow failed");
    assert_eq!(error.code, ErrorCode::PermDenied);
    assert!(
        error
            .platform_detail
            .as_deref()
            .is_some_and(|detail| detail.contains("0x80070005"))
    );
}

#[test]
fn oversized_dimensions_are_rejected_while_ordinary_dimensions_are_accepted() {
    let oversized = crate::system::capture::gdi_surface::reject_oversized_capture(23171, 23171)
        .expect_err("a window whose pixel byte count overflows i32 must be refused");
    assert_eq!(oversized.code, ErrorCode::InvalidArgs);

    crate::system::capture::gdi_surface::reject_oversized_capture(1920, 1080)
        .expect("an ordinary window size must still be accepted");
}

/// `PrintWindow` and `GetDIBits` carry no alpha either, so the window read
/// path must also hand the encoder opaque pixels with the painted colour.
#[test]
fn gdi_painted_window_surface_reads_back_opaque() {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, FillRect};

    let surface =
        super::CaptureSurface::create(4, 4).expect("the test host must allocate a bitmap");
    let brush = unsafe { CreateSolidBrush(0x0056_3412) };
    assert!(!brush.is_null(), "the test host must create a solid brush");
    let area = RECT {
        left: 0,
        top: 0,
        right: 4,
        bottom: 4,
    };
    let filled = unsafe { FillRect(surface.dc_pair.memory_dc, &area, brush) };
    unsafe { DeleteObject(brush) };
    assert_ne!(filled, 0, "FillRect must paint the compatible bitmap");

    let pixels = surface.read_bgra().expect("read back the painted surface");
    assert_eq!(pixels.len(), 4 * 4 * 4);
    for pixel in pixels.chunks_exact(4) {
        assert_eq!(pixel, [0x56, 0x34, 0x12, 0xff]);
    }
}
