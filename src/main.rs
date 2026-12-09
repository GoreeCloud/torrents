// SPDX-License-Identifier: AGPL-3.0-or-later
#![forbid(unsafe_code)]
use std::{
    io::{self, Read},
    path::Path,
};
use torrents_core::{Error, Identity, Result, Store};
const USAGE: &str = "torrents --state-dir DIR add-magnet | list [AFTER LIMIT] | status ID | pause ID REV | resume ID REV | doctor ID\nadd-magnet reads a single URI from stdin; DIR must already be private (0700). Offline intent store; no downloading.";
fn number(s: &str) -> Result<i64> {
    s.parse()
        .map_err(|_| Error::Invalid("invalid numeric argument"))
}
fn run() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.as_slice() == ["--help"] {
        println!("{USAGE}");
        return Ok(());
    }
    if a.as_slice() == ["--version"] {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if a.len() < 3 || a[0] != "--state-dir" {
        return Err(Error::Invalid(USAGE));
    }
    let args: Vec<&str> = a[2..].iter().map(String::as_str).collect();
    // Validate command shape and magnet before touching the database.
    let value = match args.as_slice() {
        ["add-magnet"] => {
            let mut buf = String::new();
            io::stdin().take(16386).read_to_string(&mut buf)?;
            let uri = buf.strip_suffix('\n').unwrap_or(&buf);
            Some(Identity::parse_magnet(uri)?)
        }
        ["list"] => None,
        ["list", after, limit] => {
            if number(after)? < 0 || !(1..=1000).contains(&number(limit)?) {
                return Err(Error::Invalid("invalid page bounds"));
            }
            None
        }
        ["status" | "doctor", id] => {
            if number(id)? < 1 {
                return Err(Error::Invalid("invalid ID"));
            }
            None
        }
        ["pause" | "resume", id, rev] => {
            if number(id)? < 1 || number(rev)? < 1 {
                return Err(Error::Invalid("invalid ID or revision"));
            }
            None
        }
        _ => return Err(Error::Invalid(USAGE)),
    };
    let mut store = Store::open(Path::new(&a[1]))?;
    let output = match args.as_slice() {
        ["add-magnet"] => serde_json::to_value(store.add(value.expect("validated"))?),
        ["list"] => serde_json::to_value(store.list(0, 100)?),
        ["list", after, limit] => {
            serde_json::to_value(store.list(number(after)?, number(limit)? as u32)?)
        }
        ["status" | "doctor", id] => serde_json::to_value(store.get(number(id)?)?),
        [cmd @ ("pause" | "resume"), id, rev] => {
            serde_json::to_value(store.set_paused(number(id)?, number(rev)?, *cmd == "pause")?)
        }
        _ => unreachable!(),
    }
    .map_err(|_| Error::Invalid("serialization failed"))?;
    println!("{}", output);
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        let code = match e {
            Error::Invalid(_) => 2,
            Error::NotFound => 3,
            Error::Conflict => 4,
            _ => 1,
        };
        eprintln!("{e}");
        std::process::exit(code);
    }
}
