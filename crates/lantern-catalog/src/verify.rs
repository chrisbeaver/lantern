//! Check an installed door works: start it exactly as the server does for a caller (same
//! launcher, same bridge), play a short script, then hang up and make sure the door and
//! its emulator are gone within 5 seconds.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::Local;
use lantern_doors::{DoorConfig, DoorKind, DropInfo, LaunchContext};
use lantern_xfer::bridge;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::expect::{self, Driver};
use crate::{CatalogError, Paths, Result};

/// What a check found.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub door: String,
    pub passed: bool,
    pub detail: String,
    /// Everything the door sent.
    pub transcript: Vec<u8>,
    /// Seconds from hang-up until the door's processes were gone.
    pub hangup_secs: f64,
}

/// The generic check for doors without a recipe script: the door must draw at least a
/// screenful of output.
fn generic_script() -> Vec<expect::Step> {
    Vec::new()
}

const GENERIC_MIN_BYTES: usize = 200;

/// Start `door` on a scratch node and run `script` against it as the caller.
pub async fn verify(
    paths: &Paths,
    door: &DoorConfig,
    script: Option<&[expect::Step]>,
    per_step: Duration,
    port_wait: Duration,
) -> Result<Outcome> {
    let node: u16 = 1;
    let node_dir = paths.work_dir.join(format!("verify-{}", door.id));
    let _ = std::fs::remove_dir_all(&node_dir);
    std::fs::create_dir_all(&node_dir)?;
    let dos = door.kind == DoorKind::Dos;
    let drop_dir = if dos {
        format!("{}\\", lantern_doors::DOS_NODE_DRIVE)
    } else {
        format!("{}/", node_dir.display())
    };
    let info = DropInfo {
        bbs_name: paths.bbs_name.clone(),
        sysop_name: paths.sysop.clone(),
        node,
        user_name: "Door Check".into(),
        user_number: 1,
        location: "Lantern".into(),
        phone: String::new(),
        access: 255,
        total_calls: 1,
        last_call: None,
        call_started: Local::now(),
        seconds_left: 3600,
        ansi: true,
        screen_rows: 24,
        expert: false,
        node_dir: drop_dir.clone(),
        com_port: u8::from(dos),
        baud: 38400,
    };
    let drop_files = lantern_doors::write_drop_files(door, &node_dir, &info)?;
    let ctx = LaunchContext {
        node,
        node_dir: node_dir.clone(),
        drop_dir,
        drop_files,
        user: info.user_name.clone(),
        seconds_left: info.seconds_left,
        ansi: true,
        width: 80,
        height: 24,
        // The check plays a classic CP437 ANSI terminal.
        utf8: false,
    };
    let limits = bridge::Limits {
        wall: Duration::from_secs(600),
        idle: Duration::from_secs(300),
        max_input: None,
        output_map: None,
    };

    // The caller's end of the line is an in-memory pipe the driver plays on.
    let (caller, door_side) = tokio::io::duplex(1 << 16);
    let (mut door_r, mut door_w) = tokio::io::split(door_side);
    let (mut caller_r, mut caller_w) = tokio::io::split(caller);
    let (out_tx, out_rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let (in_tx, mut in_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    let (hangup_tx, hangup_rx) = tokio::sync::oneshot::channel::<()>();

    let reader = tokio::spawn(async move {
        let mut buf = vec![0u8; 8192];
        loop {
            match caller_r.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    if out_tx.send(buf[..n].to_vec()).is_err() {
                        return;
                    }
                }
            }
        }
    });
    let writer = tokio::spawn(async move {
        while let Some(b) = in_rx.recv().await {
            if caller_w.write_all(&b).await.is_err() {
                return;
            }
        }
        // Dropping the writer (and the reader above) closes the line: carrier lost.
        let _ = caller_w.shutdown().await;
    });

    let id = door.id.clone();
    let run_door = {
        let door = door.clone();
        let paths = paths.clone();
        async move {
            let cancel = async {
                let _ = hangup_rx.await;
            };
            if dos {
                let runtime = lantern_doors::DosRuntime {
                    dosemu: paths.dosemu.clone(),
                    port_wait,
                };
                let launch = lantern_doors::dos_command(&door, &ctx, &runtime)?;
                bridge::run_serial(
                    launch.command,
                    &door.id,
                    &launch.port,
                    port_wait,
                    &mut door_r,
                    &mut door_w,
                    &limits,
                    cancel,
                )
                .await
                .map_err(CatalogError::Io)
            } else {
                let cmd = lantern_doors::native_command(&door, &ctx);
                bridge::run(cmd, &door.id, &mut door_r, &mut door_w, &limits, cancel)
                    .await
                    .map_err(CatalogError::Io)
            }
        }
    };
    let door_task = tokio::spawn(run_door);

    let script: Vec<expect::Step> = script.map(<[_]>::to_vec).unwrap_or_else(generic_script);
    let generic = script.is_empty();
    let play = tokio::task::spawn_blocking(move || {
        let mut d = Driver::new(out_rx, move |b| {
            in_tx
                .blocking_send(b.to_vec())
                .map_err(|_| std::io::Error::other("line closed"))
        });
        let r = if generic {
            // Up to a minute (DOS doors boot an emulator first) for a screenful.
            let end = Instant::now() + port_wait + Duration::from_secs(60);
            while d.transcript.len() < GENERIC_MIN_BYTES && Instant::now() < end && !d.closed() {
                d.drain(Duration::from_millis(500));
            }
            if d.transcript.len() >= GENERIC_MIN_BYTES {
                Ok(())
            } else {
                Err(CatalogError::Step(format!(
                    "the door sent only {} bytes",
                    d.transcript.len()
                )))
            }
        } else {
            d.run(&script, per_step)
        };
        d.drain(Duration::from_millis(500));
        (r, d.transcript)
    });
    let (played, transcript) = play
        .await
        .map_err(|e| CatalogError::Step(format!("check crashed: {e}")))?;

    // Hang up: what a caller dropping carrier does.
    let hung_up = Instant::now();
    let _ = hangup_tx.send(());
    let report = tokio::time::timeout(Duration::from_secs(15), door_task).await;
    reader.abort();
    writer.abort();
    // The bridge returns when its child exits; an emulator under it may take a moment
    // longer. The node is free once nothing uses its directory.
    let mut leftover = processes_under(&node_dir);
    while !leftover.is_empty() && hung_up.elapsed() < Duration::from_secs(10) {
        tokio::time::sleep(Duration::from_millis(100)).await;
        leftover = processes_under(&node_dir);
    }
    let hangup_secs = hung_up.elapsed().as_secs_f64();
    let _ = std::fs::remove_dir_all(&node_dir);

    let (passed, detail) = match (played, report) {
        (_, Err(_)) => (
            false,
            "the door was still running 15 s after hang-up".to_owned(),
        ),
        (_, Ok(Err(e))) => (false, format!("the door could not start: {e}")),
        (_, Ok(Ok(Err(e)))) => (false, format!("the door could not start: {e}")),
        (Err(e), Ok(Ok(Ok(_)))) => (false, e.to_string()),
        (Ok(()), Ok(Ok(Ok(r)))) => {
            if !leftover.is_empty() {
                (
                    false,
                    format!("processes left after hang-up: {}", leftover.join(", ")),
                )
            } else if hangup_secs > 5.0 {
                (
                    false,
                    format!("took {hangup_secs:.1} s to stop after hang-up (limit 5 s)"),
                )
            } else {
                (
                    true,
                    format!(
                        "answered as expected; sent {} bytes; stopped {hangup_secs:.1} s after hang-up ({:?})",
                        r.bytes_out, r.end
                    ),
                )
            }
        }
    };
    Ok(Outcome {
        door: id,
        passed,
        detail,
        transcript,
        hangup_secs,
    })
}

/// Processes still using the scratch node directory (e.g. a DOSEMU that survived).
fn processes_under(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let needle = dir.display().to_string();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return out;
    };
    for e in entries.flatten() {
        let name = e.file_name();
        let Some(pid) = name
            .to_str()
            .filter(|s| s.chars().all(|c| c.is_ascii_digit()))
        else {
            continue;
        };
        let cmdline: PathBuf = e.path().join("cmdline");
        if let Ok(c) = std::fs::read(&cmdline) {
            let c = String::from_utf8_lossy(&c).replace('\0', " ");
            if c.contains(&needle) {
                out.push(format!(
                    "{pid} ({})",
                    c.split_whitespace().next().unwrap_or("?")
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(root: &Path) -> Paths {
        Paths {
            doors_dir: root.join("doors"),
            games_dir: root.join("games"),
            cache_dir: root.join("cache"),
            work_dir: root.join("work"),
            assets: root.join("assets"),
            dosemu: root.join("none"),
            nodes: 1,
            bbs_name: "Test".into(),
            sysop: "Sysop".into(),
        }
    }

    fn door(script: &str) -> DoorConfig {
        let text = format!(
            "name = \"Echo\"\nkey = \"E\"\ncommand = [\"/bin/sh\", \"-c\", {}]\ndrop_files = [\"door.sys\"]\n",
            toml::Value::String(script.into())
        );
        DoorConfig::parse("echo", Path::new("echo.toml"), &text).unwrap()
    }

    #[tokio::test]
    async fn a_working_native_door_passes() {
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path());
        let d = door(
            "printf 'Welcome, warrior. Name? '; read n; printf 'Hi %s\\r\\n' \"$n\"; sleep 30",
        );
        let script = vec![
            expect::Step {
                expect: Some("name?".into()),
                // A shell's `read` wants a newline; real doors take the caller's CR.
                send: Some("Ada\n".into()),
                wait_secs: None,
                nudge: None,
            },
            expect::Step {
                expect: Some("hi ada".into()),
                ..Default::default()
            },
        ];
        let o = verify(
            &p,
            &d,
            Some(&script),
            Duration::from_secs(10),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert!(o.passed, "{}", o.detail);
        assert!(o.hangup_secs < 5.0);
    }

    #[tokio::test]
    async fn a_door_that_says_the_wrong_thing_fails() {
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path());
        let d = door("echo 'Internal error #38019'; sleep 30");
        let script = vec![expect::Step {
            expect: Some("enter the realm".into()),
            ..Default::default()
        }];
        let o = verify(
            &p,
            &d,
            Some(&script),
            Duration::from_secs(3),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert!(!o.passed);
        assert!(o.detail.contains("internal error"), "{}", o.detail);
    }
}
