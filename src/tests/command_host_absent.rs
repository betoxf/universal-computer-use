#![cfg(target_os = "macos")]

use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const MARKER: &str = "AGENT_DESKTOP_INTERNAL_COMMAND_HOST";
const HOST_SOCKET: &str = "AGENT_DESKTOP_INTERNAL_HOST_SOCKET";

fn private_dir(label: &str) -> PathBuf {
    let path = PathBuf::from(format!("/tmp/adh-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&path)
        .expect("create private dir");
    path
}

fn run(args: &[&str], tmpdir: &Path) -> Output {
    let output = Command::new(env!("CARGO_BIN_EXE_agent-desktop"))
        .args(args)
        .env("TMPDIR", tmpdir)
        .env("AGENT_DESKTOP_HOME", tmpdir.join("home"))
        .env_remove(MARKER)
        .env_remove(HOST_SOCKET)
        .stdin(Stdio::null())
        .output()
        .expect("binary runs");
    assert!(output.status.success(), "{args:?}: {output:?}");
    output
}

#[test]
fn commands_never_reach_or_remove_a_command_host_socket() {
    let tmpdir = private_dir("socket");
    let uid = std::fs::metadata(&tmpdir).expect("stat tmpdir").uid();
    let host_dir = tmpdir.join(format!("agent-desktop-host-{uid}"));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&host_dir)
        .expect("create host dir");
    let socket = host_dir.join("0123456789abcdef.sock");
    let listener = UnixListener::bind(&socket).expect("bind decoy socket");
    listener.set_nonblocking(true).expect("nonblocking");

    run(&["version"], &tmpdir);
    run(&["list-apps"], &tmpdir);
    run(&["batch", r#"[{"command":"version"}]"#], &tmpdir);

    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock),
        "a command connected to the host socket"
    );
    assert!(socket.exists(), "a command removed the socket file");
    let entries: Vec<_> = std::fs::read_dir(&host_dir)
        .expect("read host dir")
        .map(|entry| entry.expect("read host entry").path())
        .collect();
    assert_eq!(entries, vec![socket], "a command created host files");
    let _ = std::fs::remove_dir_all(&tmpdir);
}
