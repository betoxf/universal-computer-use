use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;
use crate::input::clipboard::set_clear::{clear_from, get_from, set_from};
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};

struct Tools(PathBuf);

impl Tools {
    fn new() -> Self {
        let dir =
            crate::system::test_support::scratch_dir::ScratchDir::new("ad-wl-tools").into_path();
        fs::create_dir_all(&dir).expect("a tools directory");
        Self(dir)
    }

    fn with(self, name: &str, body: &str) -> Self {
        let path = self.0.join(name);
        crate::input::clipboard::test_support::write_executable(
            &path,
            &format!("#!/bin/sh\n{body}\n"),
        );
        self
    }

    fn broken(self, name: &str) -> Self {
        let path = self.0.join(name);
        fs::write(&path, "#!/nonexistent/interpreter\n").expect("a tool");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("executable");
        self
    }

    fn tools(&self) -> ClipboardTools {
        ClipboardTools {
            search_path: Some(self.0.clone().into_os_string()),
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.file(name)).expect("a recorded file")
    }
}

impl Drop for Tools {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn deadline(ms: u64) -> Deadline {
    Deadline::after(ms).expect("a deadline")
}

fn lease(ms: u64) -> InteractionLease {
    InteractionLease::guarded(deadline(ms), ()).expect("a lease")
}

fn paste_lists(types: &str) -> String {
    format!("case \"$1\" in --list-types) printf '{types}';; esac")
}

fn silent_copy() -> &'static str {
    "cat > /dev/null"
}

fn tools_with(paste: &str, copy: &str) -> Tools {
    Tools::new().with(PASTE, paste).with(COPY, copy)
}

fn holding_what_was_copied(tools: Tools, after_copy: &str) -> Tools {
    let clip = tools.file("clip");
    let copy = format!("cat > '{}'\n{after_copy}", clip.display());
    let paste = format!(
        "printf '%s\\n' \"$@\" >> '{log}'\ncase \"$1\" in --list-types) printf '{TEXT_LIST}';; *) cat '{clip}';; esac",
        log = tools.file("paste_args").display(),
        clip = clip.display(),
    );
    tools.with(COPY, &copy).with(PASTE, &paste)
}

fn read_text(tools: &Tools) -> Result<Option<ClipboardContent>, AdapterError> {
    tools.tools().read(ClipboardFormat::Text, deadline(5_000))
}

fn set_text(tools: &Tools, ms: u64) -> Result<(), AdapterError> {
    tools
        .tools()
        .set(&ClipboardContent::Text("x".into()), &lease(ms))
}

const TEXT_LIST: &str = "UTF8_STRING\\nSTRING\\nTEXT\\ntext/plain;charset=utf-8\\ntext/plain\\n";

#[test]
fn a_format_the_owner_does_not_offer_is_absent() {
    let tools = tools_with(&paste_lists("text/plain\\n"), silent_copy());
    let outcome = tools.tools().read(ClipboardFormat::Image, deadline(5_000));
    assert!(outcome.expect("no error").is_none());
    let refused = tools_with(
        "case \"$1\" in --list-types) echo image/png;; *) echo 'Clipboard content is not available as requested type \"image/png\"' >&2; exit 1;; esac",
        silent_copy(),
    );
    let outcome = refused
        .tools()
        .read(ClipboardFormat::Image, deadline(5_000));
    assert!(outcome.expect("no error").is_none());
}

#[test]
fn a_seat_with_no_keyboard_is_a_distinct_error() {
    let tools = tools_with(
        "echo 'This seat has no keyboard' >&2; exit 1",
        silent_copy(),
    );
    let error = read_text(&tools).expect_err("an error");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(
        error.details.expect("details")["reason"],
        "no_keyboard_seat"
    );
}

#[test]
fn a_compositor_that_never_answers_is_a_timeout() {
    let tools = tools_with("exec sleep 30", silent_copy());
    let error = tools
        .tools()
        .read(ClipboardFormat::Text, deadline(600))
        .expect_err("an error");
    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn output_over_the_cap_is_an_action_failure() {
    let tools = tools_with(
        "case \"$1\" in --list-types) echo image/png;; *) head -c 70000000 /dev/zero;; esac",
        silent_copy(),
    );
    let error = tools
        .tools()
        .read(ClipboardFormat::Image, deadline(20_000))
        .expect_err("an error");
    assert_eq!(error.code, ErrorCode::ActionFailed);
}

#[test]
fn a_missing_wl_paste_names_the_package() {
    let tools = Tools::new().with(COPY, silent_copy());
    let error = read_text(&tools).expect_err("an error");
    assert_eq!(error.code, ErrorCode::PlatformNotSupported);
    assert!(
        error
            .suggestion
            .expect("a suggestion")
            .contains("wl-clipboard")
    );
}

#[test]
fn a_relative_search_path_entry_never_supplies_a_tool() {
    let tools = Tools::new().with(PASTE, "true");
    assert!(locate(PASTE, tools.tools().search_path.as_deref()).is_some());
    assert!(locate(PASTE, Some(OsStr::new("relative/dir:."))).is_none());
    assert!(locate(PASTE, None).is_none());
}

#[test]
fn a_text_set_sends_the_payload_on_stdin_and_reads_the_same_bytes_back() {
    let tools = Tools::new();
    let record = format!("printf '%s\\n' \"$@\" > '{}'", tools.file("args").display());
    let tools = holding_what_was_copied(tools, &record);
    tools
        .tools()
        .set(
            &ClipboardContent::Text("s3cret-token\n".into()),
            &lease(5_000),
        )
        .expect("a set");
    assert_eq!(tools.read("clip"), b"s3cret-token\n");
    let args = String::from_utf8(tools.read("args")).expect("text arguments");
    assert_eq!(args, "--type\ntext/plain;charset=utf-8\n");
    let pasted = String::from_utf8(tools.read("paste_args")).expect("text arguments");
    assert_eq!(pasted, "--no-newline\n--type\ntext/plain;charset=utf-8\n");
}

#[test]
fn a_set_whose_type_is_served_with_other_bytes_is_unverified() {
    let tools = tools_with(
        "case \"$1\" in --list-types) printf 'text/plain;charset=utf-8\\n';; *) printf other;; esac",
        silent_copy(),
    );
    let error = set_text(&tools, 5_000).expect_err("other bytes are not the set content");
    assert_eq!(error.code, ErrorCode::AppUnresponsive);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
}

#[test]
fn a_clear_that_leaves_content_behind_is_unverified() {
    let tools = tools_with(&paste_lists(TEXT_LIST), silent_copy());
    let error = tools.tools().clear(&lease(5_000)).expect_err("an error");
    assert_eq!(error.code, ErrorCode::AppUnresponsive);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
}

#[test]
fn a_clear_that_empties_the_clipboard_succeeds() {
    let tools = tools_with("echo 'Nothing is copied' >&2; exit 1", silent_copy());
    tools
        .tools()
        .clear(&lease(5_000))
        .expect("a verified clear");
}

#[test]
fn a_clear_and_an_unavailable_type_are_distinct_states() {
    let empty = tools_with("echo 'Nothing is copied' >&2; exit 1", silent_copy());
    empty
        .tools()
        .clear(&lease(5_000))
        .expect("a verified clear");
    assert!(read_text(&empty).expect("no error").is_none());
    let unavailable = tools_with(
        "case \"$1\" in --list-types) echo text/plain;; *) echo 'No suitable type of content copied' >&2; exit 1;; esac",
        silent_copy(),
    );
    assert!(read_text(&unavailable).expect("no error").is_none());
    let error = unavailable
        .tools()
        .clear(&lease(5_000))
        .expect_err("an unavailable type is not a clear");
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
}

#[test]
fn a_daemonizing_copy_tool_that_keeps_its_streams_does_not_delay_the_set() {
    let tools = holding_what_was_copied(Tools::new(), "sleep 5 &\nexit 0");
    let started = std::time::Instant::now();
    set_text(&tools, 5_000).expect("a set");
    assert!(started.elapsed() < Duration::from_millis(150));
}

#[test]
fn a_set_the_clipboard_does_not_show_is_unverified() {
    let tools = tools_with(
        "case \"$1\" in --list-types) echo text/uri-list;; *) echo 'Clipboard content is not available as requested type' >&2; exit 1;; esac",
        silent_copy(),
    );
    let error = set_text(&tools, 5_000).expect_err("an error");
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
}

#[test]
fn a_set_that_times_out_is_uncertain_and_never_not_delivered() {
    let tools = tools_with(&paste_lists(TEXT_LIST), "exec sleep 30");
    let error = set_text(&tools, 600).expect_err("an error");
    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(error.disposition, DeliverySemantics::uncertain());
}

#[test]
fn a_set_ended_by_a_signal_or_an_unknown_failure_is_uncertain() {
    let signalled = tools_with(&paste_lists(TEXT_LIST), "kill -9 $$");
    let error = set_text(&signalled, 5_000).expect_err("an error");
    assert_eq!(error.disposition, DeliverySemantics::uncertain());
    let unknown = tools_with(&paste_lists(TEXT_LIST), "echo surprise >&2; exit 1");
    let error = set_text(&unknown, 5_000).expect_err("an error");
    assert_eq!(error.disposition, DeliverySemantics::uncertain());
}

#[test]
fn a_set_refused_for_a_known_cause_changed_nothing() {
    let refused = tools_with(
        &paste_lists(TEXT_LIST),
        "echo 'This seat has no keyboard' >&2; exit 1",
    );
    let error = set_text(&refused, 5_000).expect_err("an error");
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    let start = Tools::new()
        .with(PASTE, &paste_lists(TEXT_LIST))
        .broken(COPY);
    let error = set_text(&start, 5_000).expect_err("an error");
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn a_set_needs_both_tools_before_it_writes() {
    let dir = Tools::new();
    let marker = dir.file("ran");
    let body = format!("touch {}", marker.display());
    let tools = dir.with(COPY, &body);
    let error = set_text(&tools, 5_000).expect_err("an error");
    assert_eq!(error.code, ErrorCode::PlatformNotSupported);
    assert!(!Path::new(&marker).exists());
}

#[test]
fn missing_wayland_tools_never_redirect_clipboard_to_x11() {
    let tools = ClipboardTools {
        search_path: Some("/nonexistent/ad-tools".into()),
    };
    let lease = lease(1_000);
    let caps = SessionCapabilities::for_test(DesktopTransport::Wayland("/wl".into()), None);
    let errors = [
        get_from(&caps, &tools, ClipboardFormat::Text, deadline(1_000)).expect_err("missing tool"),
        set_from(
            &caps,
            &tools,
            &ClipboardContent::Text("hello".into()),
            &lease,
        )
        .expect_err("missing tool"),
        clear_from(&caps, &tools, &lease).expect_err("missing tool"),
    ];
    for error in errors {
        assert_eq!(error.code, ErrorCode::PlatformNotSupported);
        assert!(
            error
                .suggestion
                .expect("install guidance")
                .contains("wl-clipboard")
        );
    }
}

#[test]
fn a_set_passes_an_environment_value_that_is_not_utf8_to_the_tool_unchanged() {
    use std::os::unix::ffi::OsStrExt;
    const TEST: &str = "input::clipboard::wayland::tests::a_set_passes_an_environment_value_that_is_not_utf8_to_the_tool_unchanged";
    const VALUE: &[u8] = b"\xff\xferaw";
    let Some(seen) = std::env::var_os("AD_WL_ENV_SEEN") else {
        let tools = Tools::new();
        let output = std::process::Command::new(std::env::current_exe().expect("the test binary"))
            .args(["--exact", TEST, "--include-ignored", "--nocapture"])
            .env("AD_WL_ENV_SEEN", tools.file("seen"))
            .env("AD_WL_ENV_RAW", OsStr::from_bytes(VALUE))
            .output()
            .expect("the isolated set");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "the set panicked or failed: {output:?}"
        );
        assert!(stdout.contains("1 passed; 0 failed"), "{output:?}");
        assert_eq!(tools.read("seen"), VALUE);
        return;
    };
    let tools = holding_what_was_copied(
        Tools::new(),
        &format!(
            "printf '%s' \"$AD_WL_ENV_RAW\" > '{}'",
            Path::new(&seen).display()
        ),
    );
    set_text(&tools, 5_000).expect("a set with a raw environment value");
}
