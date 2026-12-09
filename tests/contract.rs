// SPDX-License-Identifier: AGPL-3.0-or-later
#![cfg(unix)]
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};
use torrents_core::{Error, Identity, Store};
const H: &str = "0123456789abcdef0123456789abcdef01234567";
const V2: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "torrents-contract-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn magnet(h: &str) -> Identity {
    Identity::parse_magnet(&format!("magnet:?xt=urn:btih:{h}")).unwrap()
}
#[test]
fn v1_normalization_and_base32() {
    assert_eq!(magnet(H), magnet(&H.to_uppercase()));
    assert_eq!(magnet(&"00".repeat(20)), magnet(&"A".repeat(32)));
    assert_eq!(magnet(&"ff".repeat(20)), magnet(&"7".repeat(32)));
    assert_eq!(
        magnet(H),
        Identity::parse_magnet(&format!("magnet:?xt=urn%3Abtih%3A{H}")).unwrap()
    );
}
#[test]
fn hybrid_and_v2() {
    let v = Identity::parse_magnet(&format!("magnet:?xt=urn:btmh:1220{V2}")).unwrap();
    let hybrid =
        Identity::parse_magnet(&format!("magnet:?xt=urn:btih:{H}&xt=urn:btmh:1220{V2}")).unwrap();
    let json = serde_json::to_value(hybrid).unwrap();
    assert_eq!(json["v1"], H);
    assert_eq!(json["v2"], V2);
    assert_eq!(serde_json::to_value(v).unwrap()["v2"], V2);
}
#[test]
fn rejects_malformed() {
    for s in [
        "https://example.com",
        "magnet:?",
        "magnet://host?xt=x",
        "magnet:?xt=urn:btih:short",
        "magnet:?xt=urn:btmh:1120",
        "magnet:?xt=urn:btih:00000000000000000000000000000000",
        "magnet:?xt=urn:btih:abc#fragment",
    ] {
        assert!(Identity::parse_magnet(s).is_err(), "{s}");
    }
    assert!(Identity::parse_magnet(&"x".repeat(16385)).is_err());
    assert!(
        Identity::parse_magnet(&format!(
            "magnet:?xt=urn:btih:{H}&xt=urn:btih:{}",
            "ab".repeat(20)
        ))
        .is_err()
    );
}
#[test]
fn secrets_discarded() {
    let m = Identity::parse_magnet(&format!(
        "magnet:?xt=urn:btih:{H}&tr=https%3A%2F%2Fexample.invalid%2Fsecret-passkey&dn=private-name"
    ))
    .unwrap();
    let encoded = serde_json::to_string(&m).unwrap();
    assert!(!encoded.contains("secret"));
    assert!(!encoded.contains("private-name"));
    assert_eq!(m, magnet(H));
}
#[test]
fn durable_state_and_revision() {
    let f = Fixture::new();
    let mut a = Store::open(&f.0).unwrap();
    let t = a.add(magnet(H)).unwrap();
    assert_eq!(t.effective, "blocked");
    assert_eq!(t.diagnostic, "ENGINE_NOT_ATTACHED");
    assert_eq!(t.revision, 1);
    let p = a.set_paused(t.id, 1, true).unwrap();
    assert_eq!(p.effective, "paused");
    assert_eq!(p.revision, 2);
    assert_eq!(a.set_paused(t.id, 2, true).unwrap(), p);
    assert!(matches!(a.set_paused(t.id, 1, false), Err(Error::Conflict)));
    drop(a);
    let mut b = Store::open(&f.0).unwrap();
    assert_eq!(b.get(t.id).unwrap(), p);
    assert_eq!(
        b.set_paused(t.id, 2, false).unwrap().diagnostic,
        "ENGINE_NOT_ATTACHED"
    );
    let conn = rusqlite::Connection::open(f.0.join("state.sqlite3")).unwrap();
    let events: i64 = conn
        .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(events, 3);
}
#[test]
fn duplicate_and_hybrid_collision() {
    let f = Fixture::new();
    let mut s = Store::open(&f.0).unwrap();
    let h =
        Identity::parse_magnet(&format!("magnet:?xt=urn:btih:{H}&xt=urn:btmh:1220{V2}")).unwrap();
    s.add(h).unwrap();
    assert!(matches!(s.add(magnet(H)), Err(Error::Conflict)));
    assert!(matches!(
        s.add(Identity::parse_magnet(&format!("magnet:?xt=urn:btmh:1220{V2}")).unwrap()),
        Err(Error::Conflict)
    ));
    assert_eq!(s.list(0, 100).unwrap().len(), 1);
}
#[test]
fn pagination_and_missing() {
    let f = Fixture::new();
    let mut s = Store::open(&f.0).unwrap();
    let t = s.add(magnet(H)).unwrap();
    let u = s.add(magnet(&"aa".repeat(20))).unwrap();
    assert_eq!(s.list(0, 1).unwrap(), vec![t]);
    assert_eq!(s.list(u.id - 1, 1).unwrap(), vec![u]);
    assert!(s.list(0, 1001).is_err());
    assert!(matches!(s.get(999), Err(Error::NotFound)));
}
#[test]
fn bad_permissions_and_symlinks() {
    let f = Fixture::new();
    fs::set_permissions(&f.0, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Store::open(&f.0).is_err());
    fs::set_permissions(&f.0, fs::Permissions::from_mode(0o700)).unwrap();
    let target = f.0.join("target");
    fs::write(&target, "untouched").unwrap();
    symlink(&target, f.0.join("state.sqlite3")).unwrap();
    assert!(Store::open(&f.0).is_err());
    assert_eq!(fs::read_to_string(target).unwrap(), "untouched");
}
#[test]
fn rejects_foreign_database() {
    let f = Fixture::new();
    let path = f.0.join("state.sqlite3");
    let c = rusqlite::Connection::open(&path).unwrap();
    c.execute("CREATE TABLE foreign_data(value TEXT)", [])
        .unwrap();
    drop(c);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(matches!(Store::open(&f.0), Err(Error::Unsupported)));
    let c = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        c.query_row("PRAGMA application_id", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}
#[test]
fn stale_concurrent_writer() {
    let f = Fixture::new();
    let mut a = Store::open(&f.0).unwrap();
    let t = a.add(magnet(H)).unwrap();
    let mut b = Store::open(&f.0).unwrap();
    a.set_paused(t.id, 1, true).unwrap();
    assert!(matches!(b.set_paused(t.id, 1, false), Err(Error::Conflict)));
}
