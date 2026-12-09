# Offline transfer foundation
Status: experimental implementation candidate, not merged or released.

The first increment implements a native Rust library and local CLI. It accepts a bounded magnet URI from stdin; parses v1 hexadecimal/base32 and v2 SHA-256 multihash identities; stores only normalized hashes in an owner-private SQLite database; rejects duplicate or overlapping hybrid identities; persists queue/pause intent, monotonic revisions and transactional event records. Claimed hybrid association is not proof of content identity; metadata must be verified by a qualified engine. No tracker URL, passkey, title or raw magnet is retained. Hashes themselves can disclose content and should be treated as private.

## Build and operate (development only)
```sh
cargo +1.99.1 build --locked
state="$(mktemp -d)"
chmod 700 "$state"
printf '%s\n' 'magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567' |
  target/debug/torrents --state-dir "$state" add-magnet
target/debug/torrents --state-dir "$state" list
target/debug/torrents --state-dir "$state" pause 1 1
target/debug/torrents --state-dir "$state" resume 1 2
target/debug/torrents --state-dir "$state" doctor 1
```
The sample hash is a synthetic fixture, not a download. Exit codes: 0 success, 1 I/O/database or unsupported state, 2 input validation, 3 missing transfer, 4 conflict. JSON output is local and may contain content identifiers. List uses bounded keyset pagination. Writes require an exact current revision; replaying the current desired state does not create a new event. SQLite application ID and schema version reject foreign/unrecognized databases; WAL and FULL synchronous mode are used. Existing directory must be mode 0700, database and sidecars private regular single-link files with the directory owner. This is a trusted local-user boundary, not an adversarial same-UID filesystem sandbox. Windows support is explicitly unavailable in this increment. No destructive deletion command.

Queued transfers report blocked/ENGINE_NOT_ATTACHED; paused transfers report paused/USER_PAUSED. There is no peer traffic, file transfer, tracker fetch, daemon, server, API, VPN protection, complete recovery engine or GUI. No automatic content upload. No live libtorrent dependency has been introduced. No power-loss durability, production security, speed or release claims.

## Qualification
Direct dependencies are exact-version rusqlite (bundled SQLite), serde, serde_json and url; lockfile commits resolved transitive versions and checksums. Cargo formatting, tests and Clippy are required. Dependency vulnerability and complete transitive license/provenance qualification are pending; no third-party source has been copied into the repository. Initial local checks on Linux, Rust 1.99.1: 10 contract and 5 executable CLI tests. Tests cover normalization, malformed input, sensitive field discard, duplicates, restart persistence, revision conflict, pagination, database identity, permissions, symlink rejection, simultaneous duplicate writers and exit codes. These are not BitTorrent swarm tests.

## Next gates
Qualify pinned Rasterbar libtorrent source, BSD notices, C ABI lifetime/ownership, private tracker policy, controlled loopback swarms, metadata integrity and egress controls. Use a purpose-built adapter and deterministic test fixtures before enabling any network-facing feature. Independent installations must use operator-owned infrastructure, storage, credentials and configuration.
