//! Downloads: mirrors tried in order, every file checked against its SHA-256, kept in a
//! cache so reinstalling needs no network. Uses `curl`.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

use crate::{CatalogError, Result};

/// Some archives refuse curl's default User-Agent.
const USER_AGENT: &str = "Mozilla/5.0 (compatible; lantern-door-installer)";

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A file name safe to keep in the cache.
fn safe_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let s: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() || s.starts_with('.') {
        format!("file{s}")
    } else {
        s
    }
}

/// Download one URL to `dest` with curl.
pub fn curl(url: &str, dest: &Path) -> Result<()> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(CatalogError::Download(format!("not an http(s) URL: {url}")));
    }
    let out = Command::new("curl")
        .args(["--fail", "--location", "--silent", "--show-error"])
        .args(["--max-time", "300", "--retry", "2"])
        .args(["--user-agent", USER_AGENT])
        .arg("--output")
        .arg(dest)
        .arg("--")
        .arg(url)
        .output()
        .map_err(|e| CatalogError::Missing("curl".into(), e.to_string()))?;
    if out.status.success() {
        Ok(())
    } else {
        let _ = std::fs::remove_file(dest);
        Err(CatalogError::Download(format!(
            "{url}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

/// Get a file the catalog or a recipe names: from the cache if it's there and intact,
/// otherwise from the first mirror that serves the right bytes.
pub fn fetch_pinned(cache: &Path, name: &str, sha256: &str, urls: &[String]) -> Result<PathBuf> {
    std::fs::create_dir_all(cache)?;
    let dest = cache.join(safe_name(name));
    if dest.exists() && sha256_file(&dest)?.eq_ignore_ascii_case(sha256) {
        return Ok(dest);
    }
    let part = cache.join(format!("{}.part", safe_name(name)));
    let mut errors = Vec::new();
    for url in urls {
        match curl(url, &part) {
            Ok(()) => {
                let got = sha256_file(&part)?;
                if got.eq_ignore_ascii_case(sha256) {
                    std::fs::rename(&part, &dest)?;
                    return Ok(dest);
                }
                errors.push(format!(
                    "{url}: wrong file (sha256 {got}, expected {sha256})"
                ));
                let _ = std::fs::remove_file(&part);
            }
            Err(e) => errors.push(e.to_string()),
        }
    }
    if urls.is_empty() {
        errors.push("no download address".into());
    }
    Err(CatalogError::Download(format!(
        "{name}: no mirror worked:\n  {}",
        errors.join("\n  ")
    )))
}

/// Get a file the sysop named: a local path, or a URL downloaded into the cache. Returns
/// the path and its SHA-256.
pub fn fetch_any(cache: &Path, source: &str) -> Result<(PathBuf, String)> {
    if source.starts_with("http://") || source.starts_with("https://") {
        std::fs::create_dir_all(cache)?;
        let name = source
            .split(['?', '#'])
            .next()
            .unwrap_or(source)
            .rsplit('/')
            .next()
            .unwrap_or("download.zip");
        let dest = cache.join(safe_name(name));
        let part = cache.join(format!("{}.part", safe_name(name)));
        curl(source, &part)?;
        std::fs::rename(&part, &dest)?;
        let sum = sha256_file(&dest)?;
        Ok((dest, sum))
    } else {
        let p = PathBuf::from(source);
        if !p.is_file() {
            return Err(CatalogError::Invalid(format!("{source}: no such file")));
        }
        let sum = sha256_file(&p)?;
        Ok((p, sum))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_and_names() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a");
        std::fs::write(&p, b"abc").unwrap();
        assert_eq!(
            sha256_file(&p).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(safe_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_name("LORD 4.06.zip"), "LORD_4.06.zip");
        assert_eq!(safe_name(".hidden"), "file.hidden");
    }

    #[test]
    fn cached_file_is_reused_and_bad_urls_rejected() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("x.zip"), b"abc").unwrap();
        let sum = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let p = fetch_pinned(dir.path(), "x.zip", sum, &[]).unwrap();
        assert_eq!(p, dir.path().join("x.zip"));
        assert!(fetch_pinned(dir.path(), "y.zip", sum, &["file:///etc/passwd".into()]).is_err());
        let (local, s) = fetch_any(dir.path(), dir.path().join("x.zip").to_str().unwrap()).unwrap();
        assert_eq!((local, s.as_str()), (dir.path().join("x.zip"), sum));
    }
}
