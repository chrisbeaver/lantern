//! Phase 4: native Linux doors end to end.

#![allow(clippy::unwrap_used, clippy::expect_used)] // test code may panic

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{Caller, Server};

/// A door that greets the caller by name from DOOR.SYS, reads one key and echoes it.
const ECHO_DOOR: &str = r#"#!/bin/sh
name=$(sed -n 10p "$1" | tr -d '\r')
printf 'Hello %s on node %s\r\n' "$name" "$LANTERN_NODE"
printf 'Press a key: '
key=$(head -c 1)
printf '\r\nYou pressed %s\r\n' "$key"
"#;

/// A door that never ends on its own; it records its PID so the test can check it died.
const STUCK_DOOR: &str = r#"#!/bin/sh
echo $$ > "$PIDFILE_DIR/stuck.pid"
printf 'Stuck door running\r\n'
sleep 600 &
wait
"#;

/// A Solar Realm style door: reads DOORFILE.SR, reports its charset setting, and on
/// SIGHUP (dropped carrier) "saves" by writing a marker before exiting.
const SR_DOOR: &str = r#"#!/bin/sh
trap 'echo saved > "$MARK_DIR/saved"; exit 0' HUP
name=$(sed -n 1p "$1" | tr -d '\r')
port=$(sed -n 6p "$1" | tr -d '\r')
printf 'Welcome %s, port %s, charset %s\r\n' "$name" "$port" "$SRE_CHARSET"
sleep 600 &
wait
"#;

fn write_door(data: &Path, id: &str, script: &str, toml: &str) {
    let bin = data.join("door-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script_path = bin.join(format!("{id}.sh"));
    std::fs::write(&script_path, script).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::create_dir_all(data.join("doors")).unwrap();
    let toml = toml.replace("SCRIPT", &script_path.display().to_string());
    std::fs::write(data.join("doors").join(format!("{id}.toml")), toml).unwrap();
}

/// Stands in for DOSEMU: reads the rc file (`-f`) for the COM1 path and the node
/// directory (`-K`), brings COM1 up as a pseudo-terminal there, and acts like a FOSSIL
/// door: reports its batch file and DOOR.SYS, echoes one key, exits.
const FAKE_DOSEMU: &str = r#"#!/usr/bin/env python3
import os, re, sys, time
args = sys.argv[1:]
rc = open(args[args.index("-f") + 1]).read()
node_dir = args[args.index("-K") + 1]
door_dir = args[args.index("-d") + 1]
port = re.search(r'pts ([^"]+)"', rc).group(1)
master, slave = os.openpty()
os.symlink(os.ttyname(slave), port)
time.sleep(0.3)
batch = open(os.path.join(node_dir, "RUN.BAT"), "rb").read().decode().split("\r\n")
door_sys = open(os.path.join(node_dir, "DOOR.SYS"), "rb").read().decode().split("\r\n")
node_file = open(os.path.join(door_dir, "NODE1.DAT"), "rb").read().decode().split("\r\n")
def say(s): os.write(master, (s + "\r\n").encode())
say("DOS door on " + door_sys[0] + " for " + door_sys[9])
say("batch: " + " | ".join(l for l in batch if l))
say("node file: " + node_file[0])
os.write(master, b"Key? ")
key = os.read(master, 1)
say("Got " + key.decode())
time.sleep(0.2)
"#;

fn server() -> Server {
    let s = Server::start_with(DOS_CONFIG, |data| {
        let bin = data.join("door-bin");
        std::fs::create_dir_all(&bin).unwrap();
        let fake = bin.join("dosemu");
        std::fs::write(&fake, FAKE_DOSEMU).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let dos_dir = data.join("dosdoor");
        std::fs::create_dir_all(&dos_dir).unwrap();
        std::fs::create_dir_all(data.join("doors")).unwrap();
        std::fs::write(
            data.join("doors").join("dosgame.toml"),
            format!(
                r#"name = "DOS Game"
key = "G"
kind = "dos"
working_dir = "{}"
command = ["CALL START.BAT {{node}}"]
drop_files = ["door.sys"]

[[node_file]]
path = "NODE{{node}}.DAT"
text = "BBSDROP {{drop_dir}}"
"#,
                dos_dir.display()
            ),
        )
        .unwrap();
        write_door(
            data,
            "echo",
            ECHO_DOOR,
            r#"name = "Echo"
key = "E"
description = "Says hello and echoes a key"
command = ["SCRIPT", "{dropfile}"]
drop_files = ["door.sys"]
"#,
        );
        // The PID goes in the data dir, which the door's clean environment can't see,
        // so the command line passes it in.
        write_door(
            data,
            "stuck",
            STUCK_DOOR,
            &format!(
                r#"name = "Stuck"
key = "S"
description = "Never returns"
command = ["/usr/bin/env", "PIDFILE_DIR={}", "SCRIPT"]
multi_node = false
"#,
                data.display()
            ),
        );
        write_door(
            data,
            "realm",
            SR_DOOR,
            &format!(
                r#"name = "Realm"
key = "R"
command = ["SCRIPT", "{{dropfile}}"]
drop_files = ["doorfile.sr"]
multi_node = false
env = {{ SRE_CHARSET = "{{charset}}", MARK_DIR = "{}" }}
"#,
                data.display()
            ),
        );
    });
    s.adduser("ALICE", "alice-pass", false);
    s.adduser("BOB", "bob-pass", false);
    s
}

const DOS_CONFIG: &str = "[dos]\ndosemu = \"door-bin/dosemu\"\nport_wait_secs = 5\n";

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

#[tokio::test]
async fn native_door_runs_and_returns() {
    let server = server();
    let mut c = Caller::connect_telnet(server.telnet).await;
    login(&mut c, "alice", "alice-pass").await;
    c.send("d\r").await;
    // New users are novices: the framed menu is drawn.
    c.expect("Door Games").await;
    c.expect("Echo").await;
    c.expect("Says hello").await;
    c.expect("Which door?").await;
    c.send("e").await;
    c.expect("Hello ALICE on node 1").await;
    c.expect("Press a key:").await;
    c.send("x").await;
    c.expect("You pressed x").await;
    c.expect("Press any key to go on").await;
    c.send(" ").await;
    // The menu is drawn again on the way back, and on request at the prompt.
    c.expect("Door Games").await;
    c.expect("Which door?").await;
    for key in ["?", "\r", "\x1bOP"] {
        c.send(key).await;
        c.expect("Door Games").await;
        c.expect("Which door?").await;
    }
    // The drop file was cleaned up.
    let node_dir = server.dir.path().join("run/node1");
    assert_eq!(std::fs::read_dir(&node_dir).unwrap().count(), 0);
    c.send("q").await;
    c.expect("Command:").await;
}

#[tokio::test]
async fn doorfile_sr_door_gets_charset_and_sighup_on_hangup() {
    let server = server();
    let mut c = Caller::connect_telnet(server.telnet).await;
    login(&mut c, "alice", "alice-pass").await;
    c.send("d\r").await;
    c.expect("Which door?").await;
    c.send("r").await;
    // A telnet caller without a UTF-8 terminal type gets CP437; port 1, never local.
    c.expect("Welcome ALICE, port 1, charset cp437").await;

    drop(c);
    let marker = server.dir.path().join("saved");
    let started = Instant::now();
    while !marker.exists() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "door never got SIGHUP"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn single_node_door_is_busy_elsewhere_and_hangup_kills_it() {
    let server = server();
    let mut a = Caller::connect_telnet(server.telnet).await;
    login(&mut a, "alice", "alice-pass").await;
    a.send("d\r").await;
    a.expect("Which door?").await;
    a.send("s").await;
    a.expect("Stuck door running").await;
    let pidfile = server.dir.path().join("stuck.pid");
    let pid: u32 = std::fs::read_to_string(&pidfile)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(Path::new(&format!("/proc/{pid}")).exists());

    let mut b = Caller::connect_telnet(server.telnet).await;
    login(&mut b, "bob", "bob-pass").await;
    b.send("d\r").await;
    b.expect("Which door?").await;
    b.send("s").await;
    b.expect("being played on another node").await;

    // Alice drops carrier: the door and its children die and node 1 is freed quickly.
    drop(a);
    let started = Instant::now();
    while Path::new(&format!("/proc/{pid}")).exists() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "door still running"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    loop {
        let mut c = Caller::connect_telnet(server.telnet).await;
        c.expect("node").await;
        if c.text().contains("node 1") {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "node 1 still busy"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    // With the lock released, Bob can get in.
    b.send("s").await;
    b.expect("Stuck door running").await;
    assert!(started.elapsed() < Duration::from_secs(8));
}

#[tokio::test]
async fn dos_door_runs_over_com1() {
    let server = server();
    let mut c = Caller::connect_telnet(server.telnet).await;
    login(&mut c, "alice", "alice-pass").await;
    c.send("d\r").await;
    c.expect("DOS Game").await;
    c.expect("Which door?").await;
    c.send("g").await;
    c.expect("DOS door on COM1: for ALICE").await;
    c.expect("batch: @echo off | fossil.com >NUL | H: | cd \\ | CALL START.BAT 1")
        .await;
    c.expect("node file: BBSDROP G:\\").await;
    c.expect("Key?").await;
    c.send("z").await;
    c.expect("Got z").await;
    c.expect("Press any key to go on").await;
    c.send(" ").await;
    c.expect("Which door?").await;
}
