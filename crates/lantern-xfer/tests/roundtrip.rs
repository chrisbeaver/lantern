//! Real lrzsz on both ends, joined through the bridge by an in-memory pipe.

#![allow(clippy::unwrap_used, clippy::expect_used)] // test code may panic

use std::path::{Path, PathBuf};
use std::time::Duration;

use lantern_xfer::{bridge, End, Job, Limits, Programs, Protocol};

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

/// Every byte value, including CR NUL pairs, IAC and the ZMODEM escape characters.
fn awkward_data(len: usize) -> Vec<u8> {
    let mut v: Vec<u8> = (0..len).map(|i| (i * 7 + i / 255) as u8).collect();
    v.extend_from_slice(b"\r\0\r\n\xff\xff\x18\x11\x13\r");
    v
}

fn write_file(dir: &Path, name: &str, data: &[u8]) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, data).unwrap();
    p
}

#[tokio::test]
async fn zmodem_batch_download_is_byte_exact() {
    if !have_lrzsz() {
        eprintln!("lrzsz not installed; skipping");
        return;
    }
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let a = awkward_data(70_000);
    let b = awkward_data(300);
    let files = vec![
        write_file(src.path(), "ONE.BIN", &a),
        write_file(src.path(), "TWO.BIN", &b),
    ];
    let (bbs, remote) = tokio::io::duplex(16 * 1024);
    let (mut br, mut bw) = tokio::io::split(bbs);
    let (mut rr, mut rw) = tokio::io::split(remote);
    let programs = Programs::default();

    // The "terminal program" end: plain rz in the destination directory.
    let mut rz = tokio::process::Command::new(&programs.rz);
    rz.args(["--binary", "--quiet"]).current_dir(dst.path());
    let l = limits();
    let (sent, got) = tokio::join!(
        lantern_xfer::send(
            Job {
                programs: &programs,
                protocol: Protocol::Zmodem,
                limits: &l
            },
            &files,
            &mut br,
            &mut bw,
            std::future::pending(),
        ),
        bridge::run(rz, "rz", &mut rr, &mut rw, &l, std::future::pending()),
    );
    assert_eq!(sent.unwrap().end, End::Exited(Some(0)));
    assert_eq!(got.unwrap().end, End::Exited(Some(0)));
    assert_eq!(std::fs::read(dst.path().join("ONE.BIN")).unwrap(), a);
    assert_eq!(std::fs::read(dst.path().join("TWO.BIN")).unwrap(), b);
}

#[tokio::test]
async fn upload_protocols_receive_exact_files() {
    if !have_lrzsz() {
        eprintln!("lrzsz not installed; skipping");
        return;
    }
    for protocol in Protocol::ALL {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        // XMODEM pads to the block size, so use an exact multiple for it.
        let data = awkward_data(if protocol.batch() {
            5000
        } else {
            1024 * 4 - 10
        });
        let file = write_file(src.path(), "UP.BIN", &data);
        let (bbs, remote) = tokio::io::duplex(16 * 1024);
        let (mut br, mut bw) = tokio::io::split(bbs);
        let (mut rr, mut rw) = tokio::io::split(remote);
        let programs = Programs::default();
        let mut sz = lantern_xfer::send_command(&programs, protocol, &[file]);
        sz.current_dir(src.path());
        let l = limits();
        let (got, sent) = tokio::join!(
            lantern_xfer::receive(
                Job {
                    programs: &programs,
                    protocol,
                    limits: &l
                },
                dst.path(),
                Some("UP.BIN"),
                &mut br,
                &mut bw,
                std::future::pending(),
            ),
            bridge::run(sz, "sz", &mut rr, &mut rw, &l, std::future::pending()),
        );
        let (report, files) = got.unwrap();
        assert_eq!(report.end, End::Exited(Some(0)), "{protocol:?}");
        assert_eq!(sent.unwrap().end, End::Exited(Some(0)), "{protocol:?}");
        assert_eq!(files, vec![dst.path().join("UP.BIN")], "{protocol:?}");
        let mut got = std::fs::read(&files[0]).unwrap();
        if !protocol.batch() {
            // XMODEM pads the last block with ^Z.
            while got.len() > data.len() && got.last() == Some(&0x1a) {
                got.pop();
            }
        }
        assert_eq!(got, data, "{protocol:?}");
    }
}

#[tokio::test]
async fn hangup_kills_the_program_quickly() {
    if !have_lrzsz() {
        eprintln!("lrzsz not installed; skipping");
        return;
    }
    let dst = tempfile::tempdir().unwrap();
    let (bbs, remote) = tokio::io::duplex(1024);
    let (mut br, mut bw) = tokio::io::split(bbs);
    let programs = Programs::default();
    let l = limits();
    let started = std::time::Instant::now();
    let hangup = async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        drop(remote);
    };
    let (got, ()) = tokio::join!(
        lantern_xfer::receive(
            Job {
                programs: &programs,
                protocol: Protocol::Zmodem,
                limits: &l
            },
            dst.path(),
            None,
            &mut br,
            &mut bw,
            std::future::pending(),
        ),
        hangup,
    );
    let (report, _) = got.unwrap();
    assert_eq!(report.end, End::Disconnected);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn cancel_and_input_cap_stop_the_program() {
    let cmd = tokio::process::Command::new("cat");
    let (bbs, remote) = tokio::io::duplex(1024);
    let (mut br, mut bw) = tokio::io::split(bbs);
    let (_rr, mut rw) = tokio::io::split(remote);
    let l = Limits {
        max_input: Some(10),
        ..limits()
    };
    let feed = async {
        use tokio::io::AsyncWriteExt;
        rw.write_all(b"0123456789abcdef").await.unwrap();
        // Keep the write side open until the bridge has finished.
        tokio::time::sleep(Duration::from_secs(2)).await;
    };
    let (r, ()) = tokio::join!(
        bridge::run(cmd, "cat", &mut br, &mut bw, &l, std::future::pending()),
        feed
    );
    assert_eq!(r.unwrap().end, End::TooMuchInput);

    let cmd = tokio::process::Command::new("sleep");
    let mut cmd = cmd;
    cmd.arg("30");
    let (bbs, _remote) = tokio::io::duplex(1024);
    let (mut br, mut bw) = tokio::io::split(bbs);
    let cancel = tokio::time::sleep(Duration::from_millis(200));
    let r = bridge::run(cmd, "sleep", &mut br, &mut bw, &limits(), cancel)
        .await
        .unwrap();
    assert_eq!(r.end, End::Cancelled);
    assert!(r.elapsed < Duration::from_secs(3));
}

/// A stand-in for DOSEMU: makes a pseudo-terminal, links it at the given path (like
/// `$_com1 = "pts <path>"`), greets, echoes input in upper case until it sees Q.
const FAKE_EMULATOR: &str = r#"
import os, sys, time
master, slave = os.openpty()
os.symlink(os.ttyname(slave), sys.argv[1])
time.sleep(0.3)
os.write(master, b"READY\r\n")
while True:
    data = os.read(master, 1024)
    if not data:
        break
    os.write(master, data.upper())
    if b"Q" in data.upper():
        break
time.sleep(0.2)
"#;

fn fake_emulator(port: &std::path::Path) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new("python3");
    cmd.arg("-I").arg("-c").arg(FAKE_EMULATOR).arg(port);
    cmd
}

#[tokio::test]
async fn serial_port_bridge_carries_both_ways() {
    let dir = tempfile::tempdir().unwrap();
    let port = dir.path().join("com1");
    let (bbs, remote) = tokio::io::duplex(1024);
    let (mut br, mut bw) = tokio::io::split(bbs);
    let (mut rr, mut rw) = tokio::io::split(remote);
    let caller = async {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut seen = Vec::new();
        let mut buf = [0u8; 256];
        while !String::from_utf8_lossy(&seen).contains("READY") {
            let n = rr.read(&mut buf).await.unwrap();
            seen.extend_from_slice(&buf[..n]);
        }
        rw.write_all(b"hello\xff q").await.unwrap();
        loop {
            let n = rr.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            seen.extend_from_slice(&buf[..n]);
            if seen.ends_with(b"HELLO\xff Q") {
                break;
            }
        }
        seen
    };
    let l = limits();
    let (r, seen) = tokio::join!(
        bridge::run_serial(
            fake_emulator(&port),
            "fake",
            &port,
            Duration::from_secs(5),
            &mut br,
            &mut bw,
            &l,
            std::future::pending(),
        ),
        caller
    );
    assert_eq!(r.unwrap().end, End::Exited(Some(0)));
    assert!(seen.ends_with(b"HELLO\xff Q"), "{seen:?}");
}

/// Keys pressed while the emulator boots (before the door's first output) are the
/// caller's type-ahead for the board, not answers for the door.
#[tokio::test]
async fn serial_type_ahead_before_first_output_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let port = dir.path().join("com1");
    let (bbs, remote) = tokio::io::duplex(1024);
    let (mut br, mut bw) = tokio::io::split(bbs);
    let (mut rr, mut rw) = tokio::io::split(remote);
    let caller = async {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        // An Enter typed after the menu hotkey, sent before the door has said anything.
        rw.write_all(b"x\r").await.unwrap();
        let mut seen = Vec::new();
        let mut buf = [0u8; 256];
        while !String::from_utf8_lossy(&seen).contains("READY") {
            let n = rr.read(&mut buf).await.unwrap();
            seen.extend_from_slice(&buf[..n]);
        }
        rw.write_all(b"q").await.unwrap();
        loop {
            let n = rr.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            seen.extend_from_slice(&buf[..n]);
            if seen.ends_with(b"Q") {
                break;
            }
        }
        let ready = seen.windows(7).position(|w| w == b"READY\r\n").unwrap() + 7;
        seen.split_off(ready)
    };
    let l = limits();
    let (r, after_ready) = tokio::join!(
        bridge::run_serial(
            fake_emulator(&port),
            "fake",
            &port,
            Duration::from_secs(5),
            &mut br,
            &mut bw,
            &l,
            std::future::pending(),
        ),
        caller
    );
    assert_eq!(r.unwrap().end, End::Exited(Some(0)));
    assert_eq!(after_ready, b"Q", "type-ahead reached the door");
}

#[tokio::test]
async fn serial_port_that_never_appears_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = tokio::process::Command::new("sleep");
    cmd.arg("30");
    let (bbs, _remote) = tokio::io::duplex(1024);
    let (mut br, mut bw) = tokio::io::split(bbs);
    let started = std::time::Instant::now();
    let r = bridge::run_serial(
        cmd,
        "sleep",
        &dir.path().join("com1"),
        Duration::from_millis(500),
        &mut br,
        &mut bw,
        &limits(),
        std::future::pending(),
    )
    .await;
    assert!(r.is_err());
    assert!(started.elapsed() < Duration::from_secs(4));
}

#[tokio::test]
async fn serial_hangup_kills_the_emulator() {
    let dir = tempfile::tempdir().unwrap();
    let port = dir.path().join("com1");
    let (bbs, remote) = tokio::io::duplex(1024);
    let (mut br, mut bw) = tokio::io::split(bbs);
    let hangup = async move {
        // Wait for the greeting, then drop the line.
        let (mut rr, _rw) = tokio::io::split(remote);
        let mut buf = [0u8; 64];
        use tokio::io::AsyncReadExt;
        let _ = rr.read(&mut buf).await;
    };
    let l = limits();
    let started = std::time::Instant::now();
    let (r, ()) = tokio::join!(
        bridge::run_serial(
            fake_emulator(&port),
            "fake",
            &port,
            Duration::from_secs(5),
            &mut br,
            &mut bw,
            &l,
            std::future::pending(),
        ),
        hangup
    );
    assert_eq!(r.unwrap().end, End::Disconnected);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn output_map_rewrites_child_output() {
    fn upper(b: &[u8]) -> Vec<u8> {
        b.to_ascii_uppercase()
    }
    let mut cmd = tokio::process::Command::new("printf");
    cmd.arg("door \\304 text");
    let (bbs, remote) = tokio::io::duplex(1024);
    let (mut br, mut bw) = tokio::io::split(bbs);
    let (mut rr, _rw) = tokio::io::split(remote);
    let l = Limits {
        output_map: Some(upper),
        ..limits()
    };
    let r = bridge::run(cmd, "printf", &mut br, &mut bw, &l, std::future::pending())
        .await
        .unwrap();
    assert_eq!(r.end, End::Exited(Some(0)));
    drop(bw);
    let mut got = Vec::new();
    use tokio::io::AsyncReadExt;
    let mut buf = [0u8; 64];
    let n = rr.read(&mut buf).await.unwrap();
    got.extend_from_slice(&buf[..n]);
    assert_eq!(got, b"DOOR \xc4 TEXT");
}
