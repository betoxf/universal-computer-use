use super::{RENDERER_IMAGE_STEM, is_renderer_image_stem};

const NPM_PLATFORMS: &str = include_str!("../../../../npm/lib/platform.js");

fn shipped_stems() -> Vec<(String, String)> {
    NPM_PLATFORMS
        .lines()
        .filter_map(|line| line.trim().strip_prefix("binaryName: '"))
        .filter_map(|rest| rest.split('\'').next())
        .map(|name| name.strip_suffix(".exe").unwrap_or(name).to_owned())
        .map(|stem| {
            let os = stem
                .strip_prefix("agent-desktop-")
                .and_then(|rest| rest.split('-').next())
                .unwrap_or_default()
                .to_owned();
            (stem, os)
        })
        .collect()
}

#[test]
fn the_canonical_stem_is_accepted_on_every_platform() {
    for os in ["darwin", "win32", "linux"] {
        assert!(is_renderer_image_stem(RENDERER_IMAGE_STEM, os), "{os}");
    }
}

#[test]
fn every_stem_the_npm_package_ships_is_accepted_on_its_own_platform_only() {
    let shipped = shipped_stems();
    assert_eq!(shipped.len(), 6, "{shipped:?}");
    for (stem, os) in &shipped {
        for asking in ["darwin", "win32", "linux"] {
            assert_eq!(
                is_renderer_image_stem(stem, asking),
                asking == os,
                "{stem} asked as {asking}"
            );
        }
    }
}

#[test]
fn near_misses_are_rejected_for_every_platform() {
    let near_misses = [
        "",
        "agent",
        "agent-desktop-",
        "agent-desktop-win32",
        "agent-desktop-win32-",
        "agent-desktop-win32-x86",
        "agent-desktop-win32-x64-",
        "agent-desktop-win32-x64.exe",
        "agent-desktop-win32-x64.exe.sha256",
        "agent-desktop-win32-x644",
        "agent-desktop-win32-ia32",
        "agent-desktop-win32-arm",
        "agent-desktop-win32-X64",
        "Agent-Desktop",
        "agent-desktop-darwin-arm64-helper",
        "agent-desktop-macos-helper",
        "agent-desktop-ffi",
        "agent-desktopwin32-x64",
        "agent-desktop--win32-x64",
        "xagent-desktop",
        "agent-desktop-win32-x64-agent-desktop",
        "agent-desktop-win32-win32-x64",
        "agent-desktop-freebsd-x64",
        "notepad",
    ];
    for stem in near_misses {
        for os in ["darwin", "win32", "linux"] {
            assert!(!is_renderer_image_stem(stem, os), "{stem:?} as {os}");
        }
    }
}

#[test]
fn an_unknown_platform_accepts_only_the_canonical_stem() {
    assert!(!is_renderer_image_stem("agent-desktop-win32-x64", ""));
    assert!(!is_renderer_image_stem("agent-desktop-win32-x64", "win"));
    assert!(!is_renderer_image_stem("agent-desktop--x64", ""));
}
