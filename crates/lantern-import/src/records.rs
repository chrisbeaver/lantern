//! Searchlight record files: a 12-byte prefix, a file-type header, fixed-size records.
//! See `docs/sl-formats.md`.

use std::path::{Path, PathBuf};

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};

use crate::{ImportError, ImportResult};

/// Format marker at the start of every record file.
const MARKER: u16 = 0x000A;

/// A whole record file in memory (Searchlight files are small).
pub(crate) struct RecordFile {
    path: PathBuf,
    data: Vec<u8>,
    size: usize,
    first: usize,
}

impl RecordFile {
    pub(crate) fn open(path: &Path) -> ImportResult<RecordFile> {
        let data = std::fs::read(path).map_err(|source| ImportError::Io {
            path: path.to_owned(),
            source,
        })?;
        RecordFile::from_bytes(path, data)
    }

    pub(crate) fn from_bytes(path: &Path, data: Vec<u8>) -> ImportResult<RecordFile> {
        let bad = |why: &str| ImportError::Format {
            path: path.to_owned(),
            why: why.to_owned(),
        };
        if data.len() < 12 {
            return Err(bad("shorter than the 12-byte file prefix"));
        }
        if u16_at(&data, 0) != MARKER {
            return Err(bad("not a Searchlight record file (no 0x000A marker)"));
        }
        let size = usize::from(u16_at(&data, 2));
        let first = u32_at(&data, 4) as usize;
        if size < 17 || first < 12 || first > data.len() {
            return Err(bad("record size or first-record offset out of range"));
        }
        Ok(RecordFile {
            path: path.to_owned(),
            data,
            size,
            first,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn record_size(&self) -> usize {
        self.size
    }

    /// Number of whole records in the file.
    pub(crate) fn len(&self) -> usize {
        (self.data.len() - self.first) / self.size
    }

    /// Record `n`, numbered from 1 as Searchlight's pointers count them.
    pub(crate) fn record(&self, n: usize) -> Option<&[u8]> {
        if n == 0 || n > self.len() {
            return None;
        }
        let start = self.first + (n - 1) * self.size;
        self.data.get(start..start + self.size)
    }

    /// Records `1..=len()`.
    pub(crate) fn records(&self) -> impl Iterator<Item = &[u8]> {
        (1..=self.len()).filter_map(|n| self.record(n))
    }
}

pub(crate) fn u16_at(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .unwrap_or(0)
}

pub(crate) fn i16_at(b: &[u8], at: usize) -> i16 {
    u16_at(b, at) as i16
}

pub(crate) fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .unwrap_or(0)
}

pub(crate) fn i32_at(b: &[u8], at: usize) -> i32 {
    u32_at(b, at) as i32
}

/// Turbo Pascal `string[max]` at `at`: a length byte, then up to `max` CP437 bytes.
pub(crate) fn pstring(b: &[u8], at: usize, max: usize) -> String {
    let len = usize::from(b.get(at).copied().unwrap_or(0)).min(max);
    b.get(at + 1..at + 1 + len)
        .map(cp437_to_string)
        .unwrap_or_default()
        .trim_end()
        .to_owned()
}

/// Searchlight date (`year - 1900, month, day`) and optional time (`hour, minute`).
/// `None` for an empty or impossible date.
pub(crate) fn date_time(b: &[u8], date_at: usize, time_at: Option<usize>) -> Option<NaiveDateTime> {
    let y = i32::from(*b.get(date_at)?) + 1900;
    let m = u32::from(*b.get(date_at + 1)?);
    let d = u32::from(*b.get(date_at + 2)?);
    let date = NaiveDate::from_ymd_opt(y, m, d)?;
    let time = match time_at {
        Some(at) => NaiveTime::from_hms_opt(u32::from(*b.get(at)?), u32::from(*b.get(at + 1)?), 0)?,
        None => NaiveTime::MIN,
    };
    Some(date.and_time(time))
}

pub(crate) fn cp437_to_string(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| cp437_char(b)).collect()
}

/// CP437 to Unicode (control range kept as-is).
pub(crate) fn cp437_char(b: u8) -> char {
    const HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";
    if b < 0x80 {
        char::from(b)
    } else {
        HIGH.chars().nth(usize::from(b - 0x80)).unwrap_or('?')
    }
}

/// Find `name` in `dir` regardless of case (DOS names on a Linux filesystem).
pub(crate) fn find_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    if exact.exists() {
        return Some(exact);
    }
    std::fs::read_dir(dir).ok()?.flatten().find_map(|e| {
        e.file_name()
            .to_str()
            .filter(|n| n.eq_ignore_ascii_case(name))
            .map(|_| e.path())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pascal_strings_and_dates() {
        let mut b = vec![0u8; 40];
        b[0] = 5;
        b[1..6].copy_from_slice(b"SYSOP");
        assert_eq!(pstring(&b, 0, 25), "SYSOP");
        b[0] = 200; // longer than its field: clipped
        assert_eq!(pstring(&b, 0, 3), "SYS");
        b[10..13].copy_from_slice(&[91, 8, 13]);
        b[13..15].copy_from_slice(&[11, 25]);
        let t = date_time(&b, 10, Some(13)).unwrap();
        assert_eq!(t.to_string(), "1991-08-13 11:25:00");
        assert!(date_time(&[0, 0, 0], 0, None).is_none());
    }

    #[test]
    fn cp437_box_drawing() {
        assert_eq!(cp437_to_string(&[0xC9, 0xCD, 0xBB, b'A', 0xE1]), "╔═╗Aß");
    }

    #[test]
    fn rejects_files_that_are_not_record_files() {
        let p = Path::new("X.SL2");
        assert!(RecordFile::from_bytes(p, vec![1, 2, 3]).is_err());
        assert!(RecordFile::from_bytes(p, vec![0; 20]).is_err());
        let mut ok = vec![0x0A, 0, 32, 0, 12, 0, 0, 0, 0, 0, 0, 0];
        ok.extend([0u8; 64]);
        let f = RecordFile::from_bytes(p, ok).unwrap();
        assert_eq!(f.len(), 2);
        assert!(f.record(0).is_none() && f.record(3).is_none());
        assert_eq!(f.record(2).unwrap().len(), 32);
    }
}
