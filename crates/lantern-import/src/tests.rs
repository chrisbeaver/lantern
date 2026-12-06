//! Board-reading tests on a synthetic board (no Searchlight data is committed), plus a
//! check against the local reference install when it is present.

use super::*;
use crate::text::tests::encode;

/// A record file: prefix, `header` bytes, then `records` padded to `size`.
fn record_file(size: usize, header: &[u8], records: &[Vec<u8>]) -> Vec<u8> {
    let first = 12 + header.len();
    let mut out = vec![0x0A, 0];
    out.extend((size as u16).to_le_bytes());
    out.extend((first as u32).to_le_bytes());
    out.extend((records.len() as u32).to_le_bytes());
    out.extend(header);
    for r in records {
        let mut r = r.clone();
        r.resize(size, 0);
        out.extend(r);
    }
    out
}

fn put_str(r: &mut [u8], at: usize, s: &str) {
    r[at] = s.len() as u8;
    r[at + 1..at + 1 + s.len()].copy_from_slice(s.as_bytes());
}

fn put_i16(r: &mut [u8], at: usize, v: i16) {
    r[at..at + 2].copy_from_slice(&v.to_le_bytes());
}

fn put_i32(r: &mut [u8], at: usize, v: i32) {
    r[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

fn user(name: &str, msg: i16, deleted: bool) -> Vec<u8> {
    let mut r = vec![0u8; 256];
    r[0] = if deleted { 255 } else { 0 };
    put_str(&mut r, 17, name);
    r[69..72].copy_from_slice(&[0x52, 0x1C, 0xA6]);
    r[74..77].copy_from_slice(&[94, 3, 1]);
    r[77..82].copy_from_slice(&[99, 1, 25, 21, 31]);
    put_i32(&mut r, 82, 17);
    put_str(&mut r, 86, "Anytown, USA");
    r[199] = 24;
    r[200] = 2;
    put_i16(&mut r, 206, msg);
    put_i16(&mut r, 208, msg);
    put_i16(&mut r, 211, 90);
    r
}

fn subboard(name: &str, path: &str, desc: &str, access: i16) -> Vec<u8> {
    let mut r = vec![0u8; 160];
    r[0] = 19; // a live status other than 0, as in the 4.5 demo
    put_str(&mut r, 17, name);
    put_str(&mut r, 26, path);
    put_str(&mut r, 67, desc);
    put_i16(&mut r, 108, access);
    r
}

/// Message files for `msgs` (from, to, subject, text). Text is split over 250-byte
/// blocks to exercise chains.
fn message_files(msgs: &[(&str, &str, &str, &str)]) -> (Vec<u8>, Vec<u8>) {
    let mut headers = Vec::new();
    let mut blocks: Vec<Vec<u8>> = Vec::new();
    for (i, (from, to, subj, text)) in msgs.iter().enumerate() {
        let raw = encode(text, true);
        let first = blocks.len() as i32 + 1;
        let chunks: Vec<&[u8]> = raw.chunks(250).collect();
        for (j, c) in chunks.iter().enumerate() {
            let mut b = vec![0u8; 256];
            b[0] = 1;
            b[1] = c.len() as u8;
            b[2..2 + c.len()].copy_from_slice(c);
            let next = if j + 1 < chunks.len() {
                first + j as i32 + 1
            } else {
                0
            };
            put_i32(&mut b, 252, next);
            blocks.push(b);
        }
        let mut h = vec![0u8; 256];
        put_i32(&mut h, 1, i as i32 + 1);
        put_i32(&mut h, 17, first);
        put_str(&mut h, 21, from);
        put_i32(&mut h, 47, 1);
        put_str(&mut h, 51, to);
        put_str(&mut h, 81, subj);
        h[122..124].copy_from_slice(&[11, 25]);
        h[124..127].copy_from_slice(&[91, 8, 13]);
        put_i32(&mut h, 127, 3);
        headers.push(h);
    }
    // A deleted header is skipped.
    let mut gone = vec![0u8; 256];
    gone[0] = 255;
    headers.push(gone);
    // Header: subboard record (128) then the 32-record index, as Searchlight lays it out.
    let mut hdr_header = vec![0u8; 128];
    hdr_header[82] = 1; // compress
    hdr_header.extend(vec![0u8; 32 * 256]);
    (
        record_file(256, &hdr_header, &headers),
        record_file(256, &[0u8; 128], &blocks),
    )
}

fn write_board(dir: &Path) {
    std::fs::write(
        dir.join("USER.SL2"),
        record_file(
            256,
            &[0u8; 128],
            &[
                user("SYSOP", 255, false),
                user("", 0, true),
                user("Jane Caller", 20, false),
            ],
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("subboard.sl2"), // lower case: names are matched case-insensitively
        record_file(
            160,
            &[0u8; 129],
            &[
                subboard("GENERAL", "C:\\OLDBBS\\SUBS\\", "General Discussion", 10),
                subboard("MAIL", "\\OLDBBS\\SUBS\\", "System Mail", 0),
                subboard("GONE", "C:\\OLDBBS\\SUBS\\", "Files lost", 0),
            ],
        ),
    )
    .unwrap();
    let subs = dir.join("Subs");
    std::fs::create_dir(&subs).unwrap();
    let long = "A long message that needs more than one text block. ".repeat(12);
    let (hdr, msg) = message_files(&[
        (
            "SYSOP",
            "All",
            "Welcome",
            "Welcome to the board!\n\n\\lrRead\\no the rules.",
        ),
        ("Jane Caller", "SYSOP", "Re: Welcome", long.trim_end()),
    ]);
    std::fs::write(subs.join("GENERAL.HDR"), hdr).unwrap();
    std::fs::write(subs.join("GENERAL.MSG"), msg).unwrap();
    let (hdr, msg) = message_files(&[("SYSOP", "Jane Caller", "Hello", "Private note.")]);
    std::fs::write(subs.join("MAIL.HDR"), hdr).unwrap();
    std::fs::write(subs.join("MAIL.MSG"), msg).unwrap();
}

#[test]
fn reads_a_synthetic_board() {
    let dir = tempfile::tempdir().unwrap();
    write_board(dir.path());
    let board = read_board(dir.path()).unwrap();

    let names: Vec<&str> = board.users.iter().map(|u| u.name.as_str()).collect();
    assert_eq!(names, ["SYSOP", "Jane Caller"]);
    let jane = &board.users[1];
    assert_eq!(jane.record, 3);
    assert_eq!(jane.message_access, 20);
    assert_eq!(jane.time_limit, 90);
    assert_eq!(jane.help, HelpLevel::Novice);
    assert_eq!(jane.password_hash, [0x52, 0x1C, 0xA6]);
    assert_eq!(jane.location, "Anytown, USA");
    assert_eq!(jane.last_call.unwrap().to_string(), "1999-01-25 21:31:00");

    let subs: Vec<&str> = board.subboards.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(subs, ["GENERAL", "MAIL"]);
    assert!(
        board.warnings.iter().any(|w| w.starts_with("GONE:")),
        "{:?}",
        board.warnings
    );

    let general = &board.subboards[0];
    assert_eq!(general.description, "General Discussion");
    assert_eq!(general.access, 10);
    assert!(!general.is_mail && board.subboards[1].is_mail);
    assert_eq!(general.messages.len(), 2);
    let first = &general.messages[0];
    assert_eq!(
        (first.number, first.from.as_str(), first.to.as_str()),
        (1, "SYSOP", "All")
    );
    assert_eq!(first.subject, "Welcome");
    assert_eq!(
        first.body,
        "Welcome to the board!\n\n\\lrRead\\no the rules."
    );
    assert_eq!(first.posted.unwrap().to_string(), "1991-08-13 11:25:00");
    assert_eq!(first.times_read, 3);
    assert_eq!(first.from_user, Some(1));
    // Spans several blocks.
    let long = "A long message that needs more than one text block. ".repeat(12);
    assert_eq!(general.messages[1].body, long.trim_end());
}

#[test]
fn broken_text_chain_keeps_what_it_can() {
    let dir = tempfile::tempdir().unwrap();
    write_board(dir.path());
    // Point the first GENERAL message's text at a block past the end of the file.
    let path = dir.path().join("Subs/GENERAL.HDR");
    let mut hdr = std::fs::read(&path).unwrap();
    let first = 12 + 128 + 32 * 256;
    hdr[first + 17..first + 21].copy_from_slice(&999i32.to_le_bytes());
    std::fs::write(&path, hdr).unwrap();
    let board = read_board(dir.path()).unwrap();
    assert_eq!(board.subboards[0].messages[0].body, "");
    assert!(board.warnings.iter().any(|w| w.contains("GENERAL #1")));
}

#[test]
fn not_a_board() {
    let dir = tempfile::tempdir().unwrap();
    assert!(matches!(
        read_board(dir.path()),
        Err(ImportError::Missing("USER.SL2", _))
    ));
}

/// The 4.5 demo board from Phase 0 (`vendor/`, not committed). Skipped when absent.
#[test]
fn reads_the_reference_demo_board_if_present() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/searchlight/4.5/SLDEMO");
    if !dir.exists() {
        return;
    }
    let board = read_board(&dir).unwrap();
    assert!(board.warnings.is_empty(), "{:?}", board.warnings);
    assert!(board.users.iter().any(|u| u.name == "SYSOP"));
    let about = board.subboards.iter().find(|s| s.name == "ABOUT").unwrap();
    assert_eq!(about.description, "Searchlight's Messages & Files");
    assert_eq!(about.messages[0].subject, "Searchlight Message System");
    assert!(about.messages[0]
        .body
        .starts_with("Searchlight's state of the art message system provides fast and flexible"));
    let total: usize = board.subboards.iter().map(|s| s.messages.len()).sum();
    assert!(total > 50, "only {total} messages");
    let mut names: Vec<&str> = board.subboards.iter().map(|s| s.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        ["ABOUT", "BULLETIN", "COMMENT", "MAIL", "MENU", "RIP", "SETUP", "USER"]
    );
}

/// The 5.1 reference board (`vendor/`, seeded in Phase 0: see docs/reference/setup.md).
#[test]
fn reads_the_51_reference_board_if_present() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/searchlight/5.1/SLBBS");
    if !dir.exists() {
        return;
    }
    let board = read_board(&dir).unwrap();
    assert!(board.warnings.is_empty(), "{:?}", board.warnings);
    let subjects = |name: &str| -> Vec<String> {
        board
            .subboards
            .iter()
            .find(|s| s.name == name)
            .map(|s| s.messages.iter().map(|m| m.subject.clone()).collect())
            .unwrap_or_default()
    };
    assert_eq!(
        subjects("GENERAL"),
        ["Welcome to the reference board", "Board rules"]
    );
    assert_eq!(subjects("TECHTALK").len(), 3);
    assert_eq!(subjects("MAIL"), ["Test mail"]);
}
