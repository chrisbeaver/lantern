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
