use super::*;

#[test]
fn frontmost_owner_reporting_no_focused_window_lists_windows_unfocused() {
    let owners = owners(&[(10, 100.0), (20, 200.0)], Some(10));
    let records = vec![record(10, 1, "Front"), record(20, 2, "Background")];

    let windows = assemble_global_windows(records, &owners, false, |_| Ok(ax_state(None))).unwrap();

    assert_eq!(windows.len(), 2);
    assert!(windows.iter().all(|window| !window.state.is_focused));
}

#[test]
fn focused_only_is_empty_when_the_frontmost_owner_reports_no_focused_window() {
    let owners = owners(&[(10, 100.0)], Some(10));

    let windows = assemble_global_windows(vec![record(10, 1, "Front")], &owners, true, |_| {
        Ok(ax_state(None))
    })
    .unwrap();

    assert!(windows.is_empty());
}

#[test]
fn hidden_window_stays_only_when_minimized_or_listed_by_its_owner() {
    for visible in [true, false] {
        for minimized in [None, Some(false), Some(true)] {
            for accessible in [true, false] {
                let mut info = record(10, 1, "W")
                    .into_window_info(false, minimized, accessible)
                    .unwrap();
                info.state.visible = Some(visible);
                let mut windows = vec![info];
                narrow_to_real_global_windows(&mut windows);
                let expected = visible || minimized.is_some() || accessible;
                assert_eq!(
                    windows.len() == 1,
                    expected,
                    "visible={visible} minimized={minimized:?} accessible={accessible}"
                );
            }
        }
    }
}

#[test]
fn off_screen_pseudo_window_without_an_ax_window_is_dropped_and_minimized_one_kept() {
    let pseudo = record(20, 2, "Strip")
        .into_window_info(false, None, false)
        .unwrap();
    let minimized = record(20, 3, "Doc")
        .into_window_info(false, Some(true), true)
        .unwrap();
    let mut pseudo_hidden = pseudo;
    pseudo_hidden.state.visible = Some(false);
    let mut minimized_hidden = minimized;
    minimized_hidden.state.visible = Some(false);
    let mut windows = vec![pseudo_hidden, minimized_hidden];
    narrow_to_real_global_windows(&mut windows);
    assert_eq!(
        windows.iter().map(|w| w.title.as_str()).collect::<Vec<_>>(),
        ["Doc"]
    );
}

#[test]
fn a_zero_area_window_is_dropped_unless_minimized_even_when_its_owner_lists_it() {
    let sized = |width: f64, height: f64, minimized: Option<bool>| {
        let mut info = record(10, 1, "W")
            .into_window_info(false, minimized, true)
            .unwrap();
        info.bounds = Some(Rect {
            x: 0.0,
            y: 0.0,
            width,
            height,
        });
        info
    };
    for (width, height, minimized, kept) in [
        (0.0, 0.0, None, false),
        (0.0, 50.0, Some(false), false),
        (50.0, 0.0, None, false),
        (0.0, 0.0, Some(true), true),
        (50.0, 50.0, None, true),
    ] {
        let mut windows = vec![sized(width, height, minimized)];
        narrow_to_real_global_windows(&mut windows);
        assert_eq!(
            windows.len() == 1,
            kept,
            "{width}x{height} minimized={minimized:?}"
        );
    }
}
