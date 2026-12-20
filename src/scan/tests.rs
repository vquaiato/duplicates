//! Tests for the scan engine (scan lane implements these scenarios).
use super::*;
use std::sync::mpsc;

fn write_file(dir: &std::path::Path, name: &str, bytes: &[u8]) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

#[test]
fn finds_exact_duplicates_across_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let a = write_file(tmp.path(), "a.txt", b"hello world");
    let b = write_file(tmp.path(), "b.txt", b"hello world");
    let unique = write_file(tmp.path(), "c.txt", b"different");

    let (tx, rx) = mpsc::channel();
    scan(vec![tmp.path().to_path_buf()], tx);
    let events: Vec<ScanEvent> = rx.iter().collect();

    assert!(matches!(events.first(), Some(ScanEvent::Started(3))));
    let finished = match events.last() {
        Some(ScanEvent::Finished(groups)) => groups.clone(),
        other => panic!("expected Finished, got {:?}", other),
    };
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0].files, vec![a, b]);
    assert!(!finished[0].files.contains(&unique));
    assert_eq!(finished[0].size, 11);
}

#[test]
fn empty_dir_yields_no_groups() {
    let tmp = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel();
    scan(vec![tmp.path().to_path_buf()], tx);
    let events: Vec<ScanEvent> = rx.iter().collect();
    assert!(matches!(events.last(), Some(ScanEvent::Finished(g)) if g.is_empty()));
}

#[test]
fn groups_sorted_by_size_desc() {
    let tmp = tempfile::tempdir().unwrap();
    write_file(tmp.path(), "small1", b"AAAA");
    write_file(tmp.path(), "small2", b"AAAA");
    write_file(tmp.path(), "big1", &vec![b'x'; 10_000]);
    write_file(tmp.path(), "big2", &vec![b'x'; 10_000]);

    let (tx, rx) = mpsc::channel();
    scan(vec![tmp.path().to_path_buf()], tx);
    let events: Vec<ScanEvent> = rx.iter().collect();
    let groups = match events.last() {
        Some(ScanEvent::Finished(g)) => g.clone(),
        other => panic!("expected Finished, got {:?}", other),
    };
    assert_eq!(groups.len(), 2);
    assert!(groups[0].size > groups[1].size);
    assert_eq!(groups[0].size, 10_000);
}

#[test]
fn partial_hash_prunes_same_prefix_differs() {
    // Files with identical first 64 KiB but different tails must NOT match.
    let tmp = tempfile::tempdir().unwrap();
    let mut long_a = vec![b'z'; 200_000];
    let mut long_b = vec![b'z'; 200_000];
    long_a[199_999] = b'A';
    long_b[199_999] = b'B';
    write_file(tmp.path(), "la", &long_a);
    write_file(tmp.path(), "lb", &long_b);

    let (tx, rx) = mpsc::channel();
    scan(vec![tmp.path().to_path_buf()], tx);
    let events: Vec<ScanEvent> = rx.iter().collect();
    let groups = match events.last() {
        Some(ScanEvent::Finished(g)) => g.clone(),
        other => panic!("expected Finished, got {:?}", other),
    };
    assert!(groups.is_empty());
}

#[test]
fn symlinks_are_skipped() {
    #[cfg(unix)]
    {
        let tmp = tempfile::tempdir().unwrap();
        let a = write_file(tmp.path(), "a.txt", b"hello world");
        let b = write_file(tmp.path(), "b.txt", b"hello world");
        std::os::unix::fs::symlink(&a, tmp.path().join("link_to_a")).unwrap();

        let (tx, rx) = mpsc::channel();
        scan(vec![tmp.path().to_path_buf()], tx);
        let events: Vec<ScanEvent> = rx.iter().collect();

        // The symlink is not a regular file: only a.txt and b.txt are discovered.
        assert!(matches!(events.first(), Some(ScanEvent::Started(2))));
        let finished = match events.last() {
            Some(ScanEvent::Finished(groups)) => groups.clone(),
            other => panic!("expected Finished, got {:?}", other),
        };
        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0].files, vec![a, b]);
    }
}

#[test]
fn unique_size_files_are_never_hashed() {
    // 3 files, but only the two 11-byte ones are hash candidates; the 20-byte
    // file is unique by size, so `total` in Progress must be 2, and `hashed`
    // ends at exactly 2 (one Progress event per candidate, monotonic).
    let tmp = tempfile::tempdir().unwrap();
    write_file(tmp.path(), "a.txt", b"hello world");
    write_file(tmp.path(), "b.txt", b"hello world");
    write_file(tmp.path(), "big_unique", &vec![b'q'; 20]);

    let (tx, rx) = mpsc::channel();
    scan(vec![tmp.path().to_path_buf()], tx);
    let events: Vec<ScanEvent> = rx.iter().collect();

    assert!(matches!(events.first(), Some(ScanEvent::Started(3))));
    let mut progress: Vec<(u64, u64)> = events
        .iter()
        .filter_map(|e| match e {
            ScanEvent::Progress { hashed, total, .. } => Some((*hashed, *total)),
            _ => None,
        })
        .collect();
    assert_eq!(progress.len(), 2);
    progress.sort_unstable();
    assert_eq!(progress, vec![(1, 2), (2, 2)]);
}

#[test]
fn same_prefix_different_sizes_not_grouped() {
    // Different sizes are pruned before any hashing happens.
    let tmp = tempfile::tempdir().unwrap();
    write_file(tmp.path(), "short", b"hello");
    write_file(tmp.path(), "long", b"hello world");

    let (tx, rx) = mpsc::channel();
    scan(vec![tmp.path().to_path_buf()], tx);
    let events: Vec<ScanEvent> = rx.iter().collect();
    let groups = match events.last() {
        Some(ScanEvent::Finished(g)) => g.clone(),
        other => panic!("expected Finished, got {:?}", other),
    };
    assert!(groups.is_empty());
}

#[test]
fn overlapping_paths_dont_duplicate_results() {
    // Passing both the dir and a file inside it must not report the file
    // as a duplicate of itself.
    let tmp = tempfile::tempdir().unwrap();
    let a = write_file(tmp.path(), "a.txt", b"hello world");
    let b = write_file(tmp.path(), "b.txt", b"hello world");

    let (tx, rx) = mpsc::channel();
    scan(vec![tmp.path().to_path_buf(), a.clone()], tx);
    let events: Vec<ScanEvent> = rx.iter().collect();

    assert!(matches!(events.first(), Some(ScanEvent::Started(2))));
    let finished = match events.last() {
        Some(ScanEvent::Finished(groups)) => groups.clone(),
        other => panic!("expected Finished, got {:?}", other),
    };
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0].files, vec![a, b]);
}

#[test]
fn empty_files_are_not_duplicates() {
    let tmp = tempfile::tempdir().unwrap();
    write_file(tmp.path(), "empty1", b"");
    write_file(tmp.path(), "empty2", b"");

    let (tx, rx) = mpsc::channel();
    scan(vec![tmp.path().to_path_buf()], tx);
    let events: Vec<ScanEvent> = rx.iter().collect();
    assert!(matches!(events.first(), Some(ScanEvent::Started(2))));
    assert!(
        matches!(events.last(), Some(ScanEvent::Finished(g)) if g.is_empty()),
        "zero-byte files must not form duplicate groups"
    );
}

#[test]
fn groups_contain_lowercase_hex_hashes() {
    let tmp = tempfile::tempdir().unwrap();
    write_file(tmp.path(), "a", b"payload");
    write_file(tmp.path(), "b", b"payload");

    let (tx, rx) = mpsc::channel();
    scan(vec![tmp.path().to_path_buf()], tx);
    let events: Vec<ScanEvent> = rx.iter().collect();
    let groups = match events.last() {
        Some(ScanEvent::Finished(g)) => g.clone(),
        other => panic!("expected Finished, got {:?}", other),
    };
    assert_eq!(groups.len(), 1);
    assert!(
        groups[0].hash.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "hash must be lowercase hex, got {}",
        groups[0].hash
    );
}
