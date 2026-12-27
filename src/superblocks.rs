//! The superblocks of a Btrfs mirror before it is mounted (V-466). An fsync
//! that reached only one device leaves both superblocks with the same
//! generation and a different log. The kernel then takes the lowest devid,
//! and what the log of the other one holds is gone without any error (V-464).
//! The mount overwrites the trace, so the udev rule of `axiom setup` asks
//! here before it.

use crate::error::Result;
use crate::fsutil;
use crate::paths::Paths;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

/// Where the first superblock is, and as much of it as is read here.
const OFFSET: u64 = 65_536;
const LENGTH: usize = 0xd1;

struct Superblock {
    devid: u64,
    generation: u64,
    log_root: u64,
}

fn number(bytes: &[u8], at: usize) -> u64 {
    bytes
        .get(at..at + 8)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u64::from_le_bytes)
}

fn text(fsid: &[u8]) -> String {
    let mut out = String::new();
    for (i, byte) in fsid.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// The superblock of the file system `uuid` on `device`, if it has one.
fn read(device: &Path, uuid: &str) -> Option<Superblock> {
    let mut file = File::open(device).ok()?;
    file.seek(SeekFrom::Start(OFFSET)).ok()?;
    let mut bytes = [0; LENGTH];
    file.read_exact(&mut bytes).ok()?;
    if &bytes[0x40..0x48] != b"_BHRfS_M" || text(&bytes[0x20..0x30]) != uuid {
        return None;
    }
    Some(Superblock {
        devid: number(&bytes, 0xc9),
        generation: number(&bytes, 0x48),
        log_root: number(&bytes, 0x60),
    })
}

/// What the devices of `uuid` disagree about, if they do.
fn compare(paths: &Paths, uuid: &str) -> Option<String> {
    let block = paths.root().join("sys/class/block");
    // A disk and its `dm-multipath` mapping are the same device.
    let devices: BTreeMap<u64, Superblock> = std::fs::read_dir(block)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| read(&paths.root().join("dev").join(entry.file_name()), uuid))
        .map(|sb| (sb.devid, sb))
        .collect();
    let newest = devices.values().map(|sb| sb.generation).max()?;
    let latest: Vec<&Superblock> = devices
        .values()
        .filter(|sb| sb.generation == newest)
        .collect();
    let first = latest.first()?.log_root;
    if latest.iter().all(|sb| sb.log_root == first) {
        return None;
    }
    let ids: Vec<String> = latest.iter().map(|sb| sb.devid.to_string()).collect();
    Some(format!(
        "devid {} had the same generation {newest} and a different log",
        ids.join(" and ")
    ))
}

fn valid(uuid: &str) -> bool {
    !uuid.is_empty() && uuid.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

fn file(paths: &Paths, uuid: &str) -> PathBuf {
    paths.run_dir().join(format!("superblocks-{uuid}"))
}

/// `axiom storage superblocks UUID`: keeps what was found until the next
/// boot. A mounted file system is left alone: its superblocks change.
///
/// # Errors
/// The finding cannot be written.
pub fn record(paths: &Paths, uuid: &str) -> Result<()> {
    if !valid(uuid) || paths.root().join("sys/fs/btrfs").join(uuid).exists() {
        return Ok(());
    }
    let Some(finding) = compare(paths, uuid) else {
        return Ok(());
    };
    std::fs::create_dir_all(paths.run_dir())?;
    fsutil::write_atomic(&file(paths, uuid), finding.as_bytes(), 0o644)
}

/// What was found before the file system `uuid` was mounted.
#[must_use]
pub fn found(paths: &Paths, uuid: &str) -> Option<String> {
    std::fs::read_to_string(file(paths, uuid)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    const UUID: &str = "01020304-0506-0708-090a-0b0c0d0e0f10";

    fn disk(bench: &Bench, name: &str, devid: u64, generation: u64, log_root: u64) {
        let mut bytes = vec![0_u8; 65_536 + LENGTH];
        let sb = &mut bytes[65_536..];
        for (i, byte) in (1..=16).enumerate() {
            sb[0x20 + i] = byte;
        }
        sb[0x40..0x48].copy_from_slice(b"_BHRfS_M");
        sb[0x48..0x50].copy_from_slice(&generation.to_le_bytes());
        sb[0x60..0x68].copy_from_slice(&log_root.to_le_bytes());
        sb[0xc9..0xd1].copy_from_slice(&devid.to_le_bytes());
        std::fs::create_dir_all(bench.paths.root().join("sys/class/block").join(name)).unwrap();
        std::fs::create_dir_all(bench.paths.root().join("dev")).unwrap();
        std::fs::write(bench.paths.root().join("dev").join(name), bytes).unwrap();
    }

    fn after(a: (u64, u64), b: (u64, u64)) -> Option<String> {
        let bench = Bench::new();
        disk(&bench, "sda", 1, a.0, a.1);
        disk(&bench, "sdb", 2, b.0, b.1);
        // The mapping of sda: the same device a second time.
        disk(&bench, "dm-0", 1, a.0, a.1);
        record(&bench.paths, UUID).unwrap();
        found(&bench.paths, UUID)
    }

    #[test]
    fn only_the_same_generation_with_another_log_is_reported() {
        // The superblocks of a lost fsync (V-464, kernel 6.18).
        let finding = after((7, 30_720_000), (7, 30_769_152)).unwrap();
        assert_eq!(
            finding,
            "devid 1 and 2 had the same generation 7 and a different log"
        );
        assert_eq!(after((7, 30_720_000), (7, 30_720_000)), None);
        // The newer generation wins by itself.
        assert_eq!(after((7, 30_720_000), (8, 0)), None);
    }

    #[test]
    fn a_mounted_file_system_and_a_strange_uuid_are_left_alone() {
        let bench = Bench::new();
        disk(&bench, "sda", 1, 7, 1);
        disk(&bench, "sdb", 2, 7, 2);
        record(&bench.paths, "../x").unwrap();
        bench.write(&format!("sys/fs/btrfs/{UUID}/label"), "");
        record(&bench.paths, UUID).unwrap();
        assert_eq!(found(&bench.paths, UUID), None);
    }
}
