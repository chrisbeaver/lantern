//! Look inside an unpacked door: what it is (DOS or Linux) and which program starts it.

use std::io::Read;
use std::path::{Path, PathBuf};

use crate::catalog::Platform;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// Path relative to the door directory, with `/` separators.
    pub path: String,
    pub platform: Platform,
    pub score: i32,
}

#[derive(Debug, Clone, Default)]
pub struct Detection {
    /// Startable programs, most likely first.
    pub programs: Vec<Program>,
    /// Archives inside (often the real door, packed inside the download).
    pub archives: Vec<PathBuf>,
    /// Text files a sysop should read (README, *.DOC, SYSOP*).
    pub docs: Vec<String>,
}

impl Detection {
    /// The platform to run as: native Linux if there's a Linux program, else DOS.
    pub fn platform(&self) -> Option<Platform> {
        let mut p: Vec<Platform> = self
            .programs
            .iter()
            .map(|p| p.platform)
            .filter(|p| p.runnable())
            .collect();
        p.sort();
        p.first().copied()
    }

    pub fn best(&self, platform: Platform) -> Option<&Program> {
        self.programs.iter().find(|p| p.platform == platform)
    }
}

/// Names that set up, edit, register or maintain a door rather than start it.
const NOT_THE_GAME: &[&str] = &[
    "install", "setup", "config", "cfg", "edit", "maint", "reset", "keygen", "key", "reg",
    "update", "upgrade", "convert", "fix", "unins", "pkunzip", "pkzip", "lha", "arj", "extern",
    "bigbang", "makeport", "nonp", "patch", "doattrib", "noattrib", "sysop", "read", "order",
    "clean", "purge", "util",
];

/// A PKWARE self-extracting ZIP: an archive to unpack, not a door. Only PKSFX's own
/// marker counts: door installers (INSTALL.EXE) often carry archive data too, but they
/// are programs to run, not archives Info-ZIP can open.
pub fn is_self_extracting(path: &Path) -> bool {
    let mut buf = vec![0u8; 64 * 1024];
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(n) = f.read(&mut buf) else {
        return false;
    };
    let buf = &buf[..n];
    buf.starts_with(b"MZ") && contains(buf, b"PKSFX")
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// A setup program shipped with a DOS door (INSTALL.EXE, xxxCFG.EXE, SETUP.EXE...), as a
/// DOS path: most doors need it run once before the first caller.
pub fn setup_program(det: &Detection) -> Option<String> {
    det.programs
        .iter()
        .filter(|p| p.platform == Platform::Dos)
        .map(|p| p.path.replace('/', "\\"))
        .find(|p| {
            let l = p.to_ascii_lowercase();
            let stem = l.rsplit('\\').next().unwrap_or(&l);
            (stem.starts_with("install")
                || stem.starts_with("setup")
                || stem.contains("cfg")
                || stem.starts_with("config"))
                && !stem.ends_with(".bat")
        })
}

/// The kind of program a file is, from its first bytes.
pub fn kind_of(head: &[u8], name: &str) -> Option<Platform> {
    let lower = name.to_ascii_lowercase();
    if head.starts_with(b"\x7fELF") {
        return Some(Platform::Linux);
    }
    if head.starts_with(b"#!") {
        return Some(Platform::Linux);
    }
    if lower.ends_with(".bat") || lower.ends_with(".com") {
        return Some(Platform::Dos);
    }
    if head.starts_with(b"MZ") {
        if head.len() >= 0x40 {
            let off = u32::from_le_bytes([head[0x3c], head[0x3d], head[0x3e], head[0x3f]]) as usize;
            if off >= 0x40 && off + 4 <= head.len() {
                match &head[off..off + 2] {
                    b"PE" => return Some(Platform::Win32),
                    b"LX" => return Some(Platform::Os2),
                    b"NE" => return Some(Platform::Win16),
                    _ => {}
                }
            }
        }
        return Some(Platform::Dos);
    }
    None
}

fn score(rel: &str, platform: Platform, hint: &str) -> i32 {
    let file = rel.rsplit('/').next().unwrap_or(rel).to_ascii_lowercase();
    let stem = file.split('.').next().unwrap_or(&file).to_owned();
    let ext = file.rsplit('.').next().unwrap_or("");
    let mut s = 0;
    // Shallower is likelier.
    s -= 5 * rel.matches('/').count() as i32;
    if NOT_THE_GAME.iter().any(|w| stem.contains(w)) {
        s -= 50;
    }
    if !hint.is_empty() && (stem.contains(hint) || hint.contains(&stem)) && stem.len() >= 3 {
        s += 30;
    }
    match platform {
        Platform::Dos => {
            if ext == "bat" {
                s += if stem.starts_with("start")
                    || stem.starts_with("run")
                    || stem.starts_with("go")
                {
                    25
                } else {
                    -10
                };
            }
            if ext == "exe" {
                s += 10;
            }
        }
        Platform::Linux => s += 40,
        _ => s -= 100,
    }
    s
}

/// Inspect `dir` (two levels deep). `hint` is the door's id or title, to favour a program
/// named after it.
pub fn detect(dir: &Path, hint: &str) -> std::io::Result<Detection> {
    let hint: String = hint
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect();
    let mut d = Detection::default();
    walk(dir, dir, 0, &hint, &mut d)?;
    d.programs
        .sort_by(|a, b| b.score.cmp(&a.score).then(a.path.cmp(&b.path)));
    d.docs.sort();
    Ok(d)
}

fn walk(
    root: &Path,
    dir: &Path,
    depth: usize,
    hint: &str,
    d: &mut Detection,
) -> std::io::Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let path = e.path();
        let ft = e.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if depth < 2 {
                walk(root, &path, depth + 1, hint, d)?;
            }
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let lower = name.to_ascii_lowercase();
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if lower.ends_with(".zip") {
            d.archives.push(path.clone());
            continue;
        }
        if lower.starts_with("readme") || lower.ends_with(".doc") || lower.starts_with("sysop") {
            d.docs.push(rel.clone());
        }
        let likely = lower.ends_with(".exe")
            || lower.ends_with(".com")
            || lower.ends_with(".bat")
            || !lower.contains('.')
            || lower.ends_with(".sh");
        if !likely {
            continue;
        }
        if lower.ends_with(".exe") && is_self_extracting(&path) {
            d.archives.push(path.clone());
            continue;
        }
        let mut head = vec![0u8; 4096];
        let n = std::fs::File::open(&path)?.read(&mut head)?;
        head.truncate(n);
        if let Some(platform) = kind_of(&head, &name) {
            if platform == Platform::Linux
                && !lower.ends_with(".sh")
                && !head.starts_with(b"\x7fELF")
                && !head.starts_with(b"#!")
            {
                continue;
            }
            let score = score(&rel, platform, hint);
            d.programs.push(Program {
                path: rel,
                platform,
                score,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mz(pe: bool) -> Vec<u8> {
        let mut v = vec![0u8; 0x100];
        v[0] = b'M';
        v[1] = b'Z';
        v[0x3c] = 0x80;
        if pe {
            v[0x80..0x84].copy_from_slice(b"PE\0\0");
        }
        v
    }

    #[test]
    fn picks_the_game_not_the_tools() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::write(p.join("ANTRAID.EXE"), mz(false)).unwrap();
        std::fs::write(p.join("ANTCFG.EXE"), mz(false)).unwrap();
        std::fs::write(p.join("INSTALL.BAT"), b"@echo off").unwrap();
        std::fs::write(p.join("WINVER.EXE"), mz(true)).unwrap();
        std::fs::write(p.join("README.TXT"), b"hi").unwrap();
        std::fs::write(p.join("INNER.ZIP"), b"PK").unwrap();
        let d = detect(p, "ant-raid").unwrap();
        assert_eq!(d.programs[0].path, "ANTRAID.EXE");
        assert_eq!(d.platform(), Some(Platform::Dos));
        assert_eq!(d.archives.len(), 1);
        assert_eq!(d.docs, vec!["README.TXT".to_string()]);
        assert!(d.programs.iter().any(|x| x.platform == Platform::Win32));
    }

    #[test]
    fn self_extracting_archives_are_archives() {
        let dir = tempfile::tempdir().unwrap();
        let mut sfx = mz(false);
        sfx.extend_from_slice(b"PKSFX (R) FAST! Self Extract Utility");
        sfx.extend_from_slice(b"PK\x03\x04rest-of-zip");
        std::fs::write(dir.path().join("GAME30.EXE"), sfx).unwrap();
        std::fs::write(dir.path().join("DPCLEAN.EXE"), mz(false)).unwrap();
        std::fs::write(dir.path().join("DRAW.EXE"), mz(false)).unwrap();
        let d = detect(dir.path(), "draw-poker").unwrap();
        assert_eq!(d.archives.len(), 1);
        assert!(d.programs.iter().all(|p| p.path != "GAME30.EXE"));
        assert_eq!(d.programs[0].path, "DRAW.EXE");
    }

    #[test]
    fn prefers_linux_and_start_batches() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::write(p.join("GAME.EXE"), mz(false)).unwrap();
        std::fs::write(p.join("START.BAT"), b"GAME").unwrap();
        let d = detect(p, "game").unwrap();
        assert_eq!(d.best(Platform::Dos).unwrap().path, "GAME.EXE");
        std::fs::write(p.join("game"), b"\x7fELF....").unwrap();
        let d = detect(p, "game").unwrap();
        assert_eq!(d.platform(), Some(Platform::Linux));
        assert_eq!(d.best(Platform::Linux).unwrap().path, "game");
    }
}
