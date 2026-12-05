//! Reading file-area directories. Descriptions come from a classic `FILES.BBS` in the
//! directory: one `FILENAME.EXT  description` per line.

use std::collections::HashMap;
use std::path::Path;

use chrono::{DateTime, Utc};
use lantern_store::DiskFile;

const DESCRIPTION_FILE: &str = "FILES.BBS";

fn read_descriptions(dir: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return map;
    };
    let Some(path) = entries.flatten().map(|e| e.path()).find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case(DESCRIPTION_FILE))
    }) else {
        return map;
    };
    let Ok(bytes) = std::fs::read(&path) else {
        return map;
    };
    // FILES.BBS files are usually CP437.
    let text =
        String::from_utf8(bytes.clone()).unwrap_or_else(|_| lantern_term::cp437::decode(&bytes));
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() || line.starts_with([' ', '\t', ';', '-']) {
            continue;
        }
        if let Some((name, desc)) = line.split_once(char::is_whitespace) {
            map.insert(name.to_ascii_uppercase(), desc.trim().to_owned());
        }
    }
    map
}

/// Files in a directory (not recursive), skipping hidden files and FILES.BBS. A missing
/// directory is an empty area, not an error.
pub fn scan(dir: &Path) -> Vec<DiskFile> {
    let descriptions = read_descriptions(dir);
    let Ok(entries) = std::fs::read_dir(dir) else {
        tracing::warn!(dir = %dir.display(), "file area directory missing");
        return Vec::new();
    };
    let mut files: Vec<DiskFile> = entries
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            let name = e.file_name().into_string().ok()?;
            if name.starts_with('.') || name.eq_ignore_ascii_case(DESCRIPTION_FILE) {
                return None;
            }
            let modified: DateTime<Utc> = meta
                .modified()
                .map(DateTime::from)
                .unwrap_or_else(|_| Utc::now());
            let description = descriptions
                .get(&name.to_ascii_uppercase())
                .cloned()
                .unwrap_or_default();
            Some(DiskFile {
                filename: name,
                size: meta.len(),
                description,
                modified,
            })
        })
        .collect();
    files.sort_by(|a, b| {
        a.filename
            .to_ascii_lowercase()
            .cmp(&b.filename.to_ascii_lowercase())
    });
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_files_and_descriptions() {
        let dir = std::env::temp_dir().join(format!("lantern-scan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("GAME.ZIP"), vec![0u8; 2048]).unwrap();
        std::fs::write(dir.join("readme.txt"), b"hi").unwrap();
        std::fs::write(dir.join(".hidden"), b"x").unwrap();
        std::fs::write(
            dir.join("files.bbs"),
            b"GAME.ZIP   A fun game\nREADME.TXT Read this first\n; comment\n",
        )
        .unwrap();
        let files = scan(&dir);
        let names: Vec<_> = files.iter().map(|f| f.filename.as_str()).collect();
        assert_eq!(names, vec!["GAME.ZIP", "readme.txt"]);
        assert_eq!(files[0].description, "A fun game");
        assert_eq!(files[1].description, "Read this first");
        assert_eq!(files[0].size, 2048);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(scan(&dir).is_empty());
    }
}
