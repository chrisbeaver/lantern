//! Drive the editor through a real Terminal over an in-memory pipe.

#![allow(clippy::unwrap_used, clippy::expect_used)] // test code may panic

use lantern_editor::{edit, EditorText, Header, Options, Outcome};
use lantern_term::widgets::{BarItem, YesNoLabels};
use lantern_term::{Charset, Session, TermInfo, Terminal, Theme};
use tokio::io::{AsyncWriteExt, DuplexStream};
use tokio::sync::watch;

fn text() -> EditorText {
    EditorText {
        key_bar: " ESC Done ".into(),
        insert: "Ins".into(),
        overwrite: "Ovr".into(),
        help_pages: vec!["help one".into(), "help two".into()],
        help_next: "F1 for more".into(),
        command_prompt: "Editor: ".into(),
        commands: [
            BarItem::new("Continue", 'C', ""),
            BarItem::new("Abort", 'A', ""),
            BarItem::new("Save", 'S', ""),
        ],
        abort_confirm: "Abort? ".into(),
        yes_no: YesNoLabels {
            yes: "Yes".into(),
            no: "No".into(),
        },
        quote_title: "Pick lines".into(),
        quote_bar: "Space marks".into(),
        end_of_listing: "<end>".into(),
        no_quote: "Nothing to quote".into(),
        not_available: "Not available".into(),
        line_intro: "Type lines; . ends".into(),
        line_prompt: "Done? ".into(),
    }
}

fn harness(ansi: bool) -> (Terminal, DuplexStream) {
    let (local, remote) = tokio::io::duplex(1 << 20);
    let (r, w) = tokio::io::split(local);
    let (_, info) = watch::channel(TermInfo {
        charset: Charset::Cp437,
        ..TermInfo::default()
    });
    let (_, irx) = watch::channel(None);
    let mut term = Terminal::new(Session::new(Box::new(r), Box::new(w), info, "t"), irx);
    term.set_ansi(ansi);
    (term, remote)
}

fn header() -> Header {
    Header {
        area: "GENERAL".into(),
        lines: vec!["     To : All".into(), "Subject : Test".into()],
    }
}

#[tokio::test]
async fn type_wrap_and_save() {
    let (mut term, mut remote) = harness(true);
    let long = "word ".repeat(20);
    remote.write_all(long.as_bytes()).await.unwrap();
    remote.write_all(b"\rsecond line\x1bs").await.unwrap();
    let out = edit(
        &mut term,
        &Theme::default(),
        &header(),
        vec![],
        None,
        &text(),
        &Options { max_lines: 50 },
    )
    .await
    .unwrap();
    let Outcome::Save(body) = out else {
        panic!("expected save")
    };
    let lines: Vec<&str> = body.lines().collect();
    assert!(lines[0].len() <= 79);
    assert_eq!(lines.len(), 3, "{body:?}");
    assert_eq!(lines[2], "second line");
}

#[tokio::test]
async fn quote_marked_lines_then_abort_and_confirm() {
    let (mut term, mut remote) = harness(true);
    let original = vec!["first".to_string(), "second".to_string()];
    // F4, mark line 2 (down, space), Enter; type; ESC, Abort, No; ESC, Save.
    remote
        .write_all(b"\x1bOS\x1b[B \rmy reply\x1ba")
        .await
        .unwrap();
    remote.write_all(b"n\x1bs").await.unwrap();
    let out = edit(
        &mut term,
        &Theme::default(),
        &header(),
        vec![],
        Some(&original),
        &text(),
        &Options { max_lines: 50 },
    )
    .await
    .unwrap();
    assert_eq!(out, Outcome::Save(">second\nmy reply".into()));
}

#[tokio::test]
async fn abort_confirmed_and_empty_save_is_abort() {
    let (mut term, mut remote) = harness(true);
    remote.write_all(b"text\x1bay").await.unwrap();
    let out = edit(
        &mut term,
        &Theme::default(),
        &header(),
        vec![],
        None,
        &text(),
        &Options { max_lines: 5 },
    )
    .await
    .unwrap();
    assert_eq!(out, Outcome::Abort);

    let (mut term, mut remote) = harness(true);
    remote.write_all(b"\x1bs").await.unwrap();
    let out = edit(
        &mut term,
        &Theme::default(),
        &header(),
        vec![],
        None,
        &text(),
        &Options { max_lines: 5 },
    )
    .await
    .unwrap();
    assert_eq!(out, Outcome::Abort);
}

#[tokio::test]
async fn wordstar_keys_edit_text() {
    let (mut term, mut remote) = harness(true);
    // type, ^QS (home), ^T (delete word), ^KS (save)
    remote
        .write_all(b"hello world\x11s\x14\x0bs")
        .await
        .unwrap();
    let out = edit(
        &mut term,
        &Theme::default(),
        &header(),
        vec![],
        None,
        &text(),
        &Options { max_lines: 5 },
    )
    .await
    .unwrap();
    assert_eq!(out, Outcome::Save("world".into()));
}

#[tokio::test]
async fn line_editor_without_ansi() {
    let (mut term, mut remote) = harness(false);
    remote.write_all(b"line one\rline two\r.\rs").await.unwrap();
    let out = edit(
        &mut term,
        &Theme::default(),
        &header(),
        vec![],
        None,
        &text(),
        &Options { max_lines: 10 },
    )
    .await
    .unwrap();
    assert_eq!(out, Outcome::Save("line one\nline two".into()));
}
