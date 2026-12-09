// SPDX-License-Identifier: AGPL-3.0-or-later
#![cfg(unix)]
use std::{
    fs,
    io::Write,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};
const H: &str = "0123456789abcdef0123456789abcdef01234567";
static N: AtomicUsize = AtomicUsize::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "torrents-cli-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
        Self(p)
    }
    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_torrents"));
        c.arg("--state-dir").arg(&self.0).args(args);
        c
    }
    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }
    fn add(&self, uri: &str) -> Output {
        let mut c = self
            .cmd(&["add-magnet"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin.take().unwrap().write_all(uri.as_bytes()).unwrap();
        c.wait_with_output().unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn json(o: &Output) -> serde_json::Value {
    assert!(o.status.success(), "{:?}", o);
    serde_json::from_slice(&o.stdout).unwrap()
}
#[test]
fn cli_roundtrip() {
    let f = Fixture::new();
    let a = json(&f.add(&format!("magnet:?xt=urn:btih:{H}\n")));
    assert_eq!(a["id"], 1);
    assert_eq!(a["diagnostic"], "ENGINE_NOT_ATTACHED");
    assert_eq!(json(&f.run(&["pause", "1", "1"]))["effective"], "paused");
    assert_eq!(f.run(&["resume", "1", "1"]).status.code(), Some(4));
    assert_eq!(json(&f.run(&["resume", "1", "2"]))["revision"], 3);
    assert_eq!(json(&f.run(&["doctor", "1"]))["effective"], "blocked");
    assert_eq!(json(&f.run(&["list"]))[0]["revision"], 3);
}
#[test]
fn invalid_input_does_not_create_db() {
    let f = Fixture::new();
    assert_eq!(f.add("magnet:?tr=private-secret").status.code(), Some(2));
    assert!(!f.0.join("state.sqlite3").exists());
    assert_eq!(f.run(&["list", "0", "1001"]).status.code(), Some(2));
    assert!(!f.0.join("state.sqlite3").exists());
}
#[test]
fn duplicate_and_not_found_codes() {
    let f = Fixture::new();
    let m = format!("magnet:?xt=urn:btih:{H}");
    assert!(f.add(&m).status.success());
    assert_eq!(f.add(&m).status.code(), Some(4));
    assert_eq!(f.run(&["status", "999"]).status.code(), Some(3));
}
#[test]
fn no_sensitive_tracker_in_output_or_db() {
    let f = Fixture::new();
    let o=f.add(&format!("magnet:?xt=urn:btih:{H}&tr=https://example.invalid/private-secret-passkey&dn=private-secret-name"));
    assert!(o.status.success());
    assert!(!String::from_utf8_lossy(&o.stdout).contains("private-secret"));
    assert!(!String::from_utf8_lossy(&o.stderr).contains("private-secret"));
    for e in fs::read_dir(&f.0).unwrap() {
        let b = fs::read(e.unwrap().path()).unwrap();
        assert!(
            !b.windows(b"private-secret".len())
                .any(|x| x == b"private-secret")
        );
    }
}
#[test]
fn simultaneous_duplicate_writers() {
    let f = Fixture::new();
    assert!(f.run(&["list"]).status.success());
    let uri = format!("magnet:?xt=urn:btih:{H}");
    let mut codes = std::thread::scope(|s| {
        let a = s.spawn(|| f.add(&uri).status.code().unwrap());
        let b = s.spawn(|| f.add(&uri).status.code().unwrap());
        vec![a.join().unwrap(), b.join().unwrap()]
    });
    codes.sort();
    assert_eq!(codes, vec![0, 4]);
    assert_eq!(json(&f.run(&["list"])).as_array().unwrap().len(), 1);
}
