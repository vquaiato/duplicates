//! Scan engine contract — implemented by the scan lane.
//!
//! Duplicate detection strategy:
//! 1. Walk all given paths recursively, collecting regular files.
//! 2. Group files by size (size 1+ only; unique sizes can't be duplicates).
//! 3. For each size group with >1 file: hash first 64 KiB (partial), drop uniques.
//! 4. Full blake3 hash for the remaining candidates.
//! 5. Emit [`ScanEvent`]s on the channel; final result is `ScanEvent::Finished`.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;

use rayon::prelude::*;
use walkdir::WalkDir;

/// Number of leading bytes covered by the partial (prefix) hash.
const PREFIX_LEN: u64 = 64 * 1024;

/// A set of files that share identical content.
#[derive(Debug, Clone)]
pub struct DuplicateGroup {
    /// Full blake3 hash (hex) shared by all files in the group.
    pub hash: String,
    /// Size in bytes of each file in the group.
    pub size: u64,
    /// Absolute paths of the duplicate files (>= 2).
    pub files: Vec<PathBuf>,
}

/// Progress/result events sent from the scanning thread.
#[derive(Debug, Clone)]
pub enum ScanEvent {
    /// Emitted once, after discovery: `total` regular files were found.
    Started(u64),
    /// Emitted after each file is hashed: `hashed` of `total` done, path of the file just hashed.
    Progress { hashed: u64, total: u64, current: PathBuf },
    /// Emitted once at the end, sorted by size descending (wasted space first).
    Finished(Vec<DuplicateGroup>),
}

/// One candidate file that survived prefix pruning and is awaiting its full hash.
struct Candidate {
    path: PathBuf,
    size: u64,
    /// Incremental blake3 hasher already fed the first `PREFIX_LEN` bytes.
    hasher: blake3::Hasher,
}

/// Spawn the scan in a background thread; events flow through `tx`.
/// The caller (TUI) drains the channel with `try_recv` in its event loop.
pub fn scan(paths: Vec<PathBuf>, tx: Sender<ScanEvent>) {
    std::thread::spawn(move || {
        let groups = run_scan(&paths, &tx);
        let _ = tx.send(ScanEvent::Finished(groups));
    });
}

/// Walk `paths` recursively and collect deduplicated regular files with their sizes.
/// Symlinks are never followed (avoids loops); IO errors on individual entries are
/// skipped silently so a single bad file can never abort the scan.
fn discover(paths: &[PathBuf]) -> Vec<(PathBuf, u64)> {
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    for root in paths {
        for entry in WalkDir::new(root).follow_links(false) {
            // Skip unreadable/broken entries silently.
            let Ok(entry) = entry else { continue };
            // `is_file()` is false for symlinks (links are not followed) and dirs.
            if !entry.file_type().is_file() {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let path = entry.into_path();
            // Dedupe overlapping user-supplied roots (e.g. a dir and a file inside it).
            if seen.insert(path.clone()) {
                files.push((path, meta.len()));
            }
        }
    }
    files
}

/// Feed the first [`PREFIX_LEN`] bytes of `path` into a fresh blake3 hasher.
/// Returns `None` if the file cannot be read (skipped by the caller).
fn hash_prefix(path: &Path, size: u64) -> Option<blake3::Hasher> {
    let file = File::open(path).ok()?;
    let prefix_len = size.min(PREFIX_LEN);
    let mut hasher = blake3::Hasher::new();
    let taken = std::io::copy(&mut file.take(prefix_len), &mut hasher).ok()? as u64;
    if taken != prefix_len {
        return None;
    }
    Some(hasher)
}

/// Continue `candidate`'s hasher with the bytes after the prefix and produce the
/// full lowercase-hex blake3 digest. Returns `None` if the file cannot be read.
fn finish_hash(candidate: &mut Candidate) -> Option<String> {
    let mut file = File::open(&candidate.path).ok()?;
    std::io::copy(&mut file, &mut candidate.hasher).ok()?;
    Some(candidate.hasher.finalize().to_hex().to_string())
}

fn run_scan(paths: &[PathBuf], tx: &Sender<ScanEvent>) -> Vec<DuplicateGroup> {
    let files = discover(paths);
    let _ = tx.send(ScanEvent::Started(files.len() as u64));

    // Group by size; empty files are excluded (nothing to compare) and
    // single-file size groups can't be duplicates, so they are never hashed.
    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    for (path, size) in files {
        if size == 0 {
            continue;
        }
        by_size.entry(size).or_default().push(path);
    }
    let mut sizes: Vec<u64> = by_size
        .iter()
        .filter(|(_, group)| group.len() > 1)
        .map(|(size, _)| *size)
        .collect();
    sizes.sort_unstable_by(|a, b| b.cmp(a)); // largest groups first: deterministic order

    // `total` = candidates actually hashed; adjusted down if a file proves unreadable.
    // `hashed` counts each candidate exactly once across both phases, so it is
    // monotonic and ends up equal to `total`.
    let total = AtomicU64::new(sizes.iter().map(|s| by_size[s].len() as u64).sum::<u64>());
    let hashed = AtomicU64::new(0);
    let emit_progress = |hashed: u64, current: PathBuf| {
        let _ = tx.send(ScanEvent::Progress {
            hashed,
            total: total.load(Ordering::Relaxed),
            current,
        });
    };

    // Phase 1: prefix hash every candidate, prune files whose prefix is unique
    // within their size group (they cannot have duplicates). Such files are
    // already fully decided, so they get their Progress event here.
    let mut survivors: Vec<Candidate> = Vec::new();
    for size in &sizes {
        let mut group = by_size.remove(size).unwrap_or_default();
        group.sort(); // deterministic processing order
        let mut hashed_files: Vec<(PathBuf, blake3::Hasher)> = Vec::new();
        for path in group {
            match hash_prefix(&path, *size) {
                Some(hasher) => hashed_files.push((path, hasher)),
                None => {
                    total.fetch_sub(1, Ordering::Relaxed);
                }
            }
        }
        let prefixes: Vec<String> = hashed_files
            .iter()
            .map(|(_, hasher)| hasher.clone().finalize().to_hex().to_string())
            .collect();
        let mut counts: HashMap<String, usize> = HashMap::new();
        for hex in &prefixes {
            *counts.entry(hex.clone()).or_insert(0) += 1;
        }
        for ((path, hasher), hex) in hashed_files.into_iter().zip(prefixes) {
            if counts[hex.as_str()] == 1 {
                emit_progress(hashed.fetch_add(1, Ordering::Relaxed) + 1, path);
            } else {
                survivors.push(Candidate {
                    path,
                    size: *size,
                    hasher,
                });
            }
        }
    }

    if survivors.is_empty() {
        return Vec::new();
    }

    // Phase 2: full-hash the remaining candidates in parallel. Each survivor
    // emits its Progress event once, when its full hash completes.
    let results: Vec<Option<(String, PathBuf, u64)>> = survivors
        .into_par_iter()
        .map(|mut candidate| match finish_hash(&mut candidate) {
            Some(hash) => {
                emit_progress(hashed.fetch_add(1, Ordering::Relaxed) + 1, candidate.path.clone());
                Some((hash, candidate.path, candidate.size))
            }
            None => {
                total.fetch_sub(1, Ordering::Relaxed);
                None
            }
        })
        .collect();

    let mut groups: HashMap<String, (u64, Vec<PathBuf>)> = HashMap::new();
    for (hash, path, size) in results.into_iter().flatten() {
        groups.entry(hash).or_insert((size, Vec::new())).1.push(path);
    }
    let mut out: Vec<DuplicateGroup> = groups
        .into_iter()
        .filter(|(_, (_, files))| files.len() > 1)
        .map(|(hash, (size, mut files))| {
            files.sort(); // lexicographic
            DuplicateGroup { hash, size, files }
        })
        .collect();
    out.sort_by(|a, b| b.size.cmp(&a.size)); // size descending
    out
}

#[cfg(test)]
mod tests;
