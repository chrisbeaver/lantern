//! Drive widgets through a real Terminal over an in-memory pipe.

#![allow(clippy::unwrap_used, clippy::expect_used)] // test code may panic

use std::time::Duration;

use lantern_term::widgets::{self, BarItem, BarOpts, CommandAction, LineOpts, YesNoLabels};
use lantern_term::{Charset, Interrupt, Session, TermError, TermInfo, Terminal, Theme};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::sync::watch;

struct Harness {
    term: Terminal,
    remote: DuplexStream,
    interrupt: watch::Sender<Option<Interrupt>>,
}

fn harness(charset: Charset) -> Harness {
    let (local, remote) = tokio::io::duplex(1 << 16);
    let (r, w) = tokio::io::split(local);
    // The receiver keeps the last value after the sender is dropped.
    let (_, info_rx) = watch::channel(TermInfo {
        charset,
        ..TermInfo::default()
    });
    let (itx, irx) = watch::channel(None);
    let session = Session::new(Box::new(r), Box::new(w), info_rx, "test");
    Harness {
        term: Terminal::new(session, irx),
        remote,
        interrupt: itx,
    }
}

async fn drain(remote: &mut DuplexStream) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    while let Ok(Ok(n)) =
        tokio::time::timeout(Duration::from_millis(50), remote.read(&mut buf)).await
    {
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
    }
    out
}

fn items() -> Vec<BarItem> {
    vec![
        BarItem::new("Help", 'H', "(Re)Display Menu"),
        BarItem::new("Goodbye", 'G', "Log Off System"),
        BarItem::new("Time", 'T', "Time Information"),
    ]
}

#[tokio::test]
async fn command_line_letter_moves_enter_runs() {
    let mut h = harness(Charset::Cp437);
    let theme = Theme::default();
    h.remote.write_all(b"t\r").await.unwrap();
    let r = widgets::command_line(
        &mut h.term,
        &theme,
        "{command}[{area}MAIN{command}] {normal}Command: ",
        &items(),
        0,
    )
    .await
    .unwrap();
    assert_eq!(r, CommandAction::Run(2));
    h.term.flush().await.unwrap();
    let out = drain(&mut h.remote).await;
    let text = String::from_utf8_lossy(&out);
    assert!(text.contains("Time Information"));
    // CP437 arrows around the bar
    assert!(out.windows(3).any(|w| w == [0x19, 0xB3, 0x18]));
}

#[tokio::test]
async fn command_line_arrows_and_help() {
    let mut h = harness(Charset::Utf8);
    let theme = Theme::default();
    h.remote.write_all(b"\x1b[C?").await.unwrap();
    let r = widgets::command_line(&mut h.term, &theme, "Command: ", &items(), 0)
        .await
        .unwrap();
    assert_eq!(r, CommandAction::Help(1));
}

#[tokio::test]
async fn lightbar_letter_selects_immediately() {
    let mut h = harness(Charset::Cp437);
    let theme = Theme::default();
    h.remote.write_all(b"g").await.unwrap();
    let opts = BarOpts {
        prompt: "",
        prompt_attr: theme.normal,
        show_desc: true,
    };
    let r = widgets::lightbar(&mut h.term, &theme, &items(), 0, &opts)
        .await
        .unwrap();
    assert_eq!(r, Some(1));
}

#[tokio::test]
async fn yes_no_default_and_letters() {
    let mut h = harness(Charset::Cp437);
    let theme = Theme::default();
    let labels = YesNoLabels {
        yes: "Yes".into(),
        no: "No".into(),
    };
    h.remote.write_all(b"\ry").await.unwrap();
    assert!(!widgets::yes_no(
        &mut h.term,
        &theme,
        "Are You Sure? ",
        theme.prompt,
        &labels,
        false,
        true
    )
    .await
    .unwrap());
    assert!(widgets::yes_no(
        &mut h.term,
        &theme,
        "Are You Sure? ",
        theme.prompt,
        &labels,
        false,
        true
    )
    .await
    .unwrap());
}

#[tokio::test]
async fn read_line_edits_and_masks() {
    let mut h = harness(Charset::Cp437);
    let theme = Theme::default();
    h.remote.write_all(b"secrex\x08t\r").await.unwrap();
    let s = widgets::read_line(&mut h.term, &LineOpts::password(&theme, 20))
        .await
        .unwrap();
    assert_eq!(s, "secret");
    h.term.flush().await.unwrap();
    let out = drain(&mut h.remote).await;
    assert!(!String::from_utf8_lossy(&out).contains("secret"));
}

#[tokio::test]
async fn idle_timeout_and_interrupt() {
    let mut h = harness(Charset::Cp437);
    h.term.set_idle_timeout(Some(Duration::from_millis(100)));
    assert!(matches!(h.term.read_key().await, Err(TermError::Idle)));

    let mut h = harness(Charset::Cp437);
    h.interrupt.send(Some(Interrupt::TimeUp)).unwrap();
    assert!(matches!(
        h.term.read_key().await,
        Err(TermError::Interrupted(Interrupt::TimeUp))
    ));
}

#[tokio::test]
async fn disconnect_is_reported() {
    let mut h = harness(Charset::Cp437);
    drop(h.remote);
    assert!(matches!(
        h.term.read_key().await,
        Err(TermError::Disconnected)
    ));
}

#[tokio::test]
async fn ans_files_convert_for_utf8() {
    let mut h = harness(Charset::Utf8);
    h.term.write_ans(b"\x1b[1;33m\xdb\xb0\x1b[0m\r\n\x1aSAUCE");
    h.term.flush().await.unwrap();
    let out = drain(&mut h.remote).await;
    assert_eq!(String::from_utf8(out).unwrap(), "\x1b[1;33m█░\x1b[0m\r\n");
}

#[tokio::test]
async fn read_line_with_initial_text() {
    let mut h = harness(Charset::Cp437);
    let theme = Theme::default();
    h.remote.write_all(b"\x08xt\r").await.unwrap();
    let s = widgets::read_line(
        &mut h.term,
        &LineOpts::text(&theme, 30).with_initial("Re: tes"),
    )
    .await
    .unwrap();
    assert_eq!(s, "Re: text");
}

#[tokio::test]
async fn attention_only_when_armed() {
    let mut h = harness(Charset::Cp437);
    let n = std::sync::Arc::new(tokio::sync::Notify::new());
    h.term.set_attention(n.clone());
    // Unarmed: the signal waits; a key still comes through.
    n.notify_one();
    h.remote.write_all(b"x").await.unwrap();
    assert_eq!(
        h.term.read_key().await.unwrap(),
        lantern_term::Key::Char('x')
    );
    // Armed: the stored signal is delivered.
    h.term.arm_attention(true);
    assert!(matches!(h.term.read_key().await, Err(TermError::Attention)));
}
