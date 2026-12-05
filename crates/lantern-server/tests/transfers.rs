//! Phase 4: ZMODEM download and upload end to end, with real lrzsz on the caller's side
//! over an 8-bit clean telnet connection.

#![allow(clippy::unwrap_used, clippy::expect_used)] // test code may panic

mod common;

use std::time::Duration;

use common::{Caller, Server};
use lantern_xfer::{bridge, End, Limits, Programs};

const AREAS: &str = r#"
[[file_area]]
name = "UPLOADS"
description = "New Uploads"
path = "files"

[[file_area]]
name = "SYSOP"
description = "Sysop files"
path = "sysfiles"
uploads = false

[transfers]
max_upload_k = 64
"#;

fn have_lrzsz() -> bool {
    let p = Programs::default();
    p.sz.exists() && p.rz.exists()
}

fn limits() -> Limits {
    Limits {
        wall: Duration::from_secs(30),
        idle: Duration::from_secs(10),
        max_input: None,
        output_map: None,
    }
}

/// Bytes that a non-binary telnet path would mangle.
fn awkward(len: usize) -> Vec<u8> {
    let mut v: Vec<u8> = (0..len).map(|i| (i * 13 + i / 256) as u8).collect();
    v.extend_from_slice(b"\r\0\r\n\xff\xff\xff\r");
    v
}

async fn login(c: &mut Caller, name: &str, password: &str) {
    c.expect("to sign up").await;
    c.send(&format!("{name}\r")).await;
    c.expect("Password:").await;
    c.send(&format!("{password}\r")).await;
    c.expect("to go on").await;
    c.send("\r").await;
    loop {
        match c
            .expect_any(&[
                "Command:",
                "Read your new mail now?",
                "Look for new messages now?",
            ])
            .await
        {
            0 => return,
            _ => c.send("n").await,
        }
    }
}

/// Run a caller-side program (rz or sz) over the caller's connection.
async fn run_remote(c: &mut Caller, cmd: tokio::process::Command, label: &str) -> End {
    let (mut r, mut w) = tokio::io::split(c.raw());
    bridge::run(
        cmd,
        label,
        &mut r,
        &mut w,
        &limits(),
        std::future::pending(),
    )
    .await
    .unwrap()
    .end
}

#[tokio::test]
async fn zmodem_download_and_upload() {
    if !have_lrzsz() {
        eprintln!("lrzsz not installed; skipping");
        return;
    }
    let server = Server::start(AREAS);
    server.adduser("ALICE", "alice-pass", false);
    let files = server.dir.path().join("files");
    std::fs::create_dir_all(&files).unwrap();
    std::fs::create_dir_all(server.dir.path().join("sysfiles")).unwrap();
    let game = awkward(50_000);
    std::fs::write(files.join("GAME.ZIP"), &game).unwrap();
    std::fs::write(files.join("FILES.BBS"), b"GAME.ZIP A space trading game\n").unwrap();

    let mut c = Caller::connect_telnet(server.telnet).await;
    login(&mut c, "alice", "alice-pass").await;
    c.send("f\r").await;
    c.expect("Current library: New Uploads").await;

    // Download by name, picking Zmodem.
    c.send("d\r").await;
    c.expect("Name up to 40 files").await;
    c.send("game*\r").await;
    c.expect("A space trading game").await;
    c.send("\r").await;
    c.expect("Method:").await;
    c.send("z").await;
    c.expect("give up.").await;
    let got = tempfile::tempdir().unwrap();
    let mut rz = tokio::process::Command::new(Programs::default().rz);
    rz.args(["--binary", "--quiet"]).current_dir(got.path());
    assert_eq!(run_remote(&mut c, rz, "rz").await, End::Exited(Some(0)));
    assert_eq!(std::fs::read(got.path().join("GAME.ZIP")).unwrap(), game);
    c.expect("Download finished").await;

    // The download was counted.
    c.send("f\r").await;
    c.expect("First file name").await;
    c.send("\r").await;
    c.expect("GAME.ZIP").await;
    c.expect(" 1 ").await;
    c.expect("More...").await;
    c.send("s").await;

    // Upload two files (Zmodem remembered); describe one now, one afterwards.
    let src = tempfile::tempdir().unwrap();
    let new_a = awkward(20_000);
    let new_b = awkward(700);
    std::fs::write(src.path().join("NEWA.BIN"), &new_a).unwrap();
    std::fs::write(src.path().join("NEWB.BIN"), &new_b).unwrap();
    std::fs::write(src.path().join("GAME.ZIP"), b"dup").unwrap();
    c.send("u\r").await;
    c.expect("File name:").await;
    c.send("GAME.ZIP\r").await;
    c.expect("already on the board (in UPLOADS)").await;
    c.send("NEWA.BIN\r").await;
    c.expect("Description:").await;
    c.send("First new file\r").await;
    c.expect("File name:").await;
    c.send("\r").await;
    c.expect("give up.").await;
    let mut sz = lantern_xfer::send_command(
        &Programs::default(),
        lantern_xfer::Protocol::Zmodem,
        &[src.path().join("NEWA.BIN"), src.path().join("NEWB.BIN")],
    );
    sz.current_dir(src.path());
    assert_eq!(run_remote(&mut c, sz, "sz").await, End::Exited(Some(0)));
    c.expect("Received NEWA.BIN").await;
    c.expect("Received NEWB.BIN").await;
    c.expect("Describe NEWB.BIN").await;
    c.send("Second new file\r").await;
    c.expect("2 file(s) added").await;
    assert_eq!(std::fs::read(files.join("NEWA.BIN")).unwrap(), new_a);
    assert_eq!(std::fs::read(files.join("NEWB.BIN")).unwrap(), new_b);

    // The new files are listed with their descriptions.
    c.send("z\r").await;
    c.expect("Text to look for").await;
    c.send("new file\r").await;
    c.expect("every library").await;
    c.send("n").await;
    c.expect("First new file").await;
    c.expect("Second new file").await;
    c.expect("More...").await;
    c.send("s").await;

    // Areas closed to uploads say so.
    c.send("j\r").await;
    c.expect("Library name").await;
    c.send("sysop\r").await;
    c.send("u\r").await;
    c.expect("doesn't take uploads").await;
}

#[tokio::test]
async fn hanging_up_mid_upload_frees_the_node() {
    if !have_lrzsz() {
        eprintln!("lrzsz not installed; skipping");
        return;
    }
    let server = Server::start(AREAS);
    server.adduser("ALICE", "alice-pass", false);
    std::fs::create_dir_all(server.dir.path().join("files")).unwrap();
    let mut c = Caller::connect_telnet(server.telnet).await;
    login(&mut c, "alice", "alice-pass").await;
    c.send("f\r").await;
    c.send("x\r").await;
    c.expect("Method:").await;
    c.send("z").await;
    c.send("u\r").await;
    c.expect("File name:").await;
    c.send("\r").await;
    c.expect("give up.").await;
    // rz is now waiting on the board's side; drop the line.
    drop(c);
    let started = std::time::Instant::now();
    // The node comes free: a new caller gets node 1 again.
    loop {
        let mut c = Caller::connect_telnet(server.telnet).await;
        c.expect("node").await;
        let text = c.text();
        if text.contains("node 1") {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "node 1 still busy: {text}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}
