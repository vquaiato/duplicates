//! JSON report export — writes the scan result as grouped duplicate paths.

use crate::scan::DuplicateGroup;
use anyhow::Context;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Write `groups` to `out` as pretty JSON. Returns the path written.
///
/// Shape:
/// ```json
/// {
///   "generated_at_unix_secs": 1766160000,
///   "total_groups": 2,
///   "wasted_bytes": 10240,
///   "groups": [
///     { "hash": "…", "size_bytes": 10240, "files": ["/a.pdf", "/b.pdf"] }
///   ]
/// }
/// ```
/// `wasted_bytes` = Σ size × (copies − 1).
pub fn write_json(groups: &[DuplicateGroup], out: &Path) -> anyhow::Result<PathBuf> {
    let wasted: u64 = groups.iter().map(|g| g.size * (g.files.len() as u64 - 1)).sum();
    let doc = serde_json::json!({
        "generated_at_unix_secs": SystemTime::now().duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs()).unwrap_or(0),
        "total_groups": groups.len(),
        "wasted_bytes": wasted,
        "groups": groups.iter().map(|g| serde_json::json!({
            "hash": g.hash,
            "size_bytes": g.size,
            "files": g.files,
        })).collect::<Vec<_>>(),
    });
    std::fs::write(out, serde_json::to_string_pretty(&doc)?)
        .with_context(|| format!("writing JSON report to {}", out.display()))?;
    Ok(out.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::DuplicateGroup;

    #[test]
    fn json_groups_paths_and_wasted_bytes() {
        let groups = vec![
            DuplicateGroup {
                hash: "abc".into(),
                size: 100,
                files: vec!["/tmp/a.pdf".into(), "/tmp/b.pdf".into(), "/tmp/c.pdf".into()],
            },
            DuplicateGroup {
                hash: "def".into(),
                size: 10,
                files: vec!["/tmp/x.jpg".into(), "/tmp/y.jpg".into()],
            },
        ];
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("dup.json");
        write_json(&groups, &out).unwrap();

        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
        assert_eq!(v["total_groups"], 2);
        assert_eq!(v["wasted_bytes"], 210); // 100*2 + 10*1
        assert_eq!(v["groups"][0]["files"][0], "/tmp/a.pdf");
        assert_eq!(v["groups"][1]["size_bytes"], 10);
        assert_eq!(v["groups"][1]["hash"], "def");
    }
}
