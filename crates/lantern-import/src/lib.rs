//! Read an original Searchlight BBS (versions 4.5 and 5.1) for import into Lantern.
//! The formats are described in `docs/sl-formats.md`.
//!
//! [`read_board`] reads users, subboards and messages into plain values; writing them to
//! Lantern's database is the caller's job.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use chrono::NaiveDateTime;

mod records;
pub mod text;

use records::{date_time, find_ci, i16_at, i32_at, pstring, RecordFile};

/// Record status byte of a deleted record. Live records are anything else: 0 in user
/// and message files, but `SUBBOARD.SL2` also has live records with 19 or 192 there.
const DELETED: u8 = 255;

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("can't read {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path}: {why}")]
    Format { path: PathBuf, why: String },
    #[error("{0} not found in {1} (is this a Searchlight BBS directory?)")]
    Missing(&'static str, PathBuf),
}

pub type ImportResult<T> = Result<T, ImportError>;

/// Everything read from one Searchlight board.
#[derive(Debug, Default)]
pub struct Board {
    pub users: Vec<User>,
    pub subboards: Vec<Subboard>,
    /// Things skipped along the way (a subboard whose files are missing, a broken text
    /// chain), for the sysop to see.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpLevel {
    Expert,
    Intermediate,
    Novice,
}

#[derive(Debug, Clone)]
pub struct User {
    /// Record number in `USER.SL2` (messages refer to users by it).
    pub record: u32,
    pub name: String,
    pub alias: String,
    /// Searchlight's 3-byte password hash (function unknown; kept for later).
    pub password_hash: [u8; 3],
    pub first_call: Option<NaiveDateTime>,
    pub last_call: Option<NaiveDateTime>,
    pub calls: u32,
    pub location: String,
    pub system_type: String,
    pub phone: String,
    /// 0 = continuous scroll.
    pub screen_length: u8,
    pub help: HelpLevel,
    pub message_access: u8,
    pub file_access: u8,
    /// Daily time limit, minutes.
    pub time_limit: u16,
}

#[derive(Debug, Clone)]
pub struct Subboard {
    /// Short name, e.g. `GENERAL` (also the base name of its files).
    pub name: String,
    pub description: String,
    pub access: u8,
    /// The private mail subboard.
    pub is_mail: bool,
    /// Live messages, in their original order.
    pub messages: Vec<Message>,
}

#[derive(Debug, Clone)]
pub struct Message {
    /// Sequential number within the subboard.
    pub number: u32,
    pub from: String,
    /// The sender's `USER.SL2` record, if local.
    pub from_user: Option<u32>,
    pub to: String,
    pub to_user: Option<u32>,
    pub subject: String,
    pub posted: Option<NaiveDateTime>,
    pub times_read: u32,
    /// Decoded text, lines joined by `\n`; embedded colour codes kept.
    pub body: String,
}

/// Read the Searchlight board in `dir` (the directory holding `USER.SL2`).
pub fn read_board(dir: &Path) -> ImportResult<Board> {
    let mut board = Board {
        users: read_users(dir)?,
        ..Board::default()
    };
    let subs_path =
        find_ci(dir, "SUBBOARD.SL2").ok_or(ImportError::Missing("SUBBOARD.SL2", dir.into()))?;
    let subs = RecordFile::open(&subs_path)?;
    for rec in subs.records().filter(|r| r[0] != DELETED) {
        let name = pstring(rec, 17, 8);
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let dos_path = pstring(rec, 26, 40);
        let description = pstring(rec, 67, 40);
        let access = level(i16_at(rec, 108));
        let Some(hdr) = locate(dir, &dos_path, &format!("{name}.HDR")) else {
            board.warnings.push(format!(
                "{name}: no {name}.HDR under {dir:?} (path was {dos_path})"
            ));
            continue;
        };
        let messages = read_messages(&hdr, &name, &mut board.warnings)?;
        board.subboards.push(Subboard {
            is_mail: name.eq_ignore_ascii_case("MAIL"),
            name,
            description,
            access,
            messages,
        });
    }
    Ok(board)
}

fn read_users(dir: &Path) -> ImportResult<Vec<User>> {
    let path = find_ci(dir, "USER.SL2").ok_or(ImportError::Missing("USER.SL2", dir.into()))?;
    let file = RecordFile::open(&path)?;
    if file.record_size() < 218 {
        return Err(ImportError::Format {
            path,
            why: format!(
                "user records are {} bytes; expected 256",
                file.record_size()
            ),
        });
    }
    let mut users = Vec::new();
    for (i, r) in file.records().enumerate() {
        let name = pstring(r, 17, 25);
        if r[0] == DELETED || name.is_empty() {
            continue;
        }
        users.push(User {
            record: i as u32 + 1,
            name,
            alias: pstring(r, 43, 25),
            password_hash: [r[69], r[70], r[71]],
            first_call: date_time(r, 74, None),
            last_call: date_time(r, 77, Some(80)),
            calls: i32_at(r, 82).max(0) as u32,
            location: pstring(r, 86, 20),
            system_type: pstring(r, 107, 15),
            phone: pstring(r, 123, 12),
            screen_length: r[199],
            help: match r[200] {
                0 => HelpLevel::Expert,
                1 => HelpLevel::Intermediate,
                _ => HelpLevel::Novice,
            },
            message_access: level(i16_at(r, 206)),
            file_access: level(i16_at(r, 208)),
            time_limit: i16_at(r, 211).max(0) as u16,
        });
    }
    Ok(users)
}

fn read_messages(hdr: &Path, sub: &str, warnings: &mut Vec<String>) -> ImportResult<Vec<Message>> {
    let headers = RecordFile::open(hdr)?;
    let msg_path = hdr.with_extension("MSG");
    let msg_path = hdr
        .parent()
        .and_then(|d| find_ci(d, &format!("{sub}.MSG")))
        .unwrap_or(msg_path);
    let texts = RecordFile::open(&msg_path)?;
    let mut out = Vec::new();
    for r in headers.records() {
        if r[0] == DELETED {
            continue;
        }
        let number = i32_at(r, 1);
        if number <= 0 {
            continue;
        }
        let (raw, broken) = text_chain(&texts, i32_at(r, 17));
        if broken {
            warnings.push(format!(
                "{sub} #{number}: text chain in {} is broken; kept what was readable",
                texts.path().display()
            ));
        }
        let user = |at| u32::try_from(i32_at(r, at)).ok().filter(|&n| n > 0);
        out.push(Message {
            number: number as u32,
            from: pstring(r, 21, 25),
            from_user: user(47),
            to: pstring(r, 51, 25),
            to_user: user(77),
            subject: pstring(r, 81, 40),
            posted: date_time(r, 124, Some(122)),
            times_read: i32_at(r, 127).max(0) as u32,
            body: text::decode(&raw),
        });
    }
    out.sort_by_key(|m| m.number);
    Ok(out)
}

/// Concatenate a message's text blocks starting at block `first`. Returns the bytes and
/// whether the chain was broken (a bad pointer, a freed block or a loop).
fn text_chain(texts: &RecordFile, first: i32) -> (Vec<u8>, bool) {
    let mut raw = Vec::new();
    let mut seen = HashSet::new();
    let mut n = first;
    while n != 0 {
        let Some(block) = usize::try_from(n).ok().and_then(|n| texts.record(n)) else {
            return (raw, true);
        };
        if block[0] == 255 || !seen.insert(n) {
            return (raw, true);
        }
        let len = usize::from(block[1]).min(texts.record_size().saturating_sub(6));
        raw.extend_from_slice(&block[2..2 + len]);
        n = i32_at(block, texts.record_size() - 4);
    }
    (raw, false)
}

/// Find a subboard's file. `dos_path` is where it lived on the original system (e.g.
/// `C:\SLBBS\SUBS\`); try its trailing components under `dir`, then `dir/SUBS`, then
/// `dir` itself, all case-insensitively.
fn locate(dir: &Path, dos_path: &str, file: &str) -> Option<PathBuf> {
    let without_drive = dos_path.split_once(':').map_or(dos_path, |(_, p)| p);
    let parts: Vec<&str> = without_drive
        .split(['\\', '/'])
        .filter(|p| !p.is_empty())
        .collect();
    let mut candidates: Vec<Vec<&str>> = (0..parts.len()).map(|i| parts[i..].to_vec()).collect();
    candidates.push(vec!["SUBS"]);
    candidates.push(vec![]);
    candidates.into_iter().find_map(|tail| {
        let mut d = dir.to_path_buf();
        for part in tail {
            d = find_ci(&d, part)?;
        }
        find_ci(&d, file)
    })
}

/// Searchlight access levels are 0-255 in an `i16`.
fn level(v: i16) -> u8 {
    v.clamp(0, 255) as u8
}

#[cfg(test)]
mod tests;
