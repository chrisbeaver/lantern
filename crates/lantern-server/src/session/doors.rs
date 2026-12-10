//! The doors menu and running a door.

use std::path::Path;
use std::time::Duration;

use chrono::Local;
use lantern_core::{HelpLevel, NodeActivity};
use lantern_doors::{DoorCharset, DoorConfig, DoorKind, DropInfo, LaunchContext};
use lantern_term::{Charset, Key, TermError};
use lantern_xfer::{bridge, End, Limits};

use super::main_menu::show_menu;
use super::messages::user;
use super::{Caller, Flow, FlowResult};
use crate::menu::{Menu, MenuCommand};

/// After a door, wait for the caller to go quiet this long before reading keys.
const SETTLE_QUIET: Duration = Duration::from_millis(300);
const SETTLE_MAX: Duration = Duration::from_secs(2);

/// The doors the caller may use.
fn visible(c: &Caller) -> FlowResult<Vec<DoorConfig>> {
    let access = user(c)?.access.bbs;
    Ok(c.app
        .doors
        .iter()
        .filter(|d| d.access <= access)
        .cloned()
        .collect())
}

/// The doors as a menu (for the framed two-column display), with Quit.
fn as_menu(c: &Caller, doors: &[DoorConfig], area: &str) -> Menu {
    let mut commands: Vec<MenuCommand> = vec![MenuCommand {
        key: 'Q',
        label: c.s("doors.quit"),
        desc: c.s("doors.quit_desc"),
        action: "menu.back".into(),
        help: String::new(),
        access: 0,
    }];
    commands.extend(doors.iter().map(|d| MenuCommand {
        key: d.key,
        label: d.name.clone(),
        desc: d.description.clone(),
        action: format!("door:{}", d.id),
        help: String::new(),
        access: d.access,
    }));
    Menu {
        title: c.s("doors.title"),
        area: area.to_owned(),
        display_for: vec![HelpLevel::Novice],
        commands,
    }
}

fn draw(c: &mut Caller, menu: &Menu, area: &str) {
    c.header("", area);
    let commands: Vec<&MenuCommand> = menu.commands.iter().collect();
    show_menu(c, menu, &commands);
}

/// The Doors command: framed menu (for novices), then single keys at the prompt. Enter,
/// `?` or F1 draws the menu again, and so does coming back from a door.
pub async fn run(c: &mut Caller, area: &str) -> FlowResult<()> {
    let doors = visible(c)?;
    if doors.is_empty() {
        let msg = c.s("doors.none");
        c.sayln(&msg);
        return Ok(());
    }
    let menu = as_menu(c, &doors, area);
    if menu.auto_display(user(c)?.help_level) {
        draw(c, &menu, area);
    }
    let prompt = c.s("doors.prompt");
    loop {
        c.term.newline();
        c.say(&prompt);
        let door = loop {
            match c.term.read_key().await? {
                Key::Enter | Key::Char('?') | Key::F(1) => break None,
                Key::Esc => return Ok(()),
                Key::Char(ch) => {
                    let ch = ch.to_ascii_uppercase();
                    if ch == 'Q' {
                        c.term.newline();
                        return Ok(());
                    }
                    if let Some(d) = doors.iter().find(|d| d.key == ch) {
                        break Some(d.clone());
                    }
                }
                _ => {}
            }
        };
        let Some(door) = door else {
            draw(c, &menu, area);
            continue;
        };
        let theme = c.app.theme.clone();
        c.term.put(theme.command, &door.name);
        c.term.newline();
        let outcome = launch(c, &door).await?;
        if outcome == Outcome::NotStarted {
            // Leave the reason on screen.
            continue;
        }
        // Redrawing clears the screen, so a time-up notice always waits for a key.
        if door.pause_after || outcome == Outcome::TimedOut {
            c.term.newline();
            let pause = c.s("doors.pause");
            c.say(&pause);
            c.term.read_key().await?;
            c.term.newline();
        }
        draw(c, &menu, area);
    }
}

/// How a door launch went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// It didn't start (busy, unavailable, error); the caller has been told why.
    NotStarted,
    Finished,
    /// Stopped by its time limit; the caller has been told.
    TimedOut,
}

/// Empty (and create) a node's scratch directory.
fn fresh_dir(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    std::fs::create_dir_all(dir)
}

/// Run one door. Hang-ups and server interrupts end the call.
async fn launch(c: &mut Caller, door: &DoorConfig) -> FlowResult<Outcome> {
    let dos = door.kind == DoorKind::Dos;
    let dosemu = c.app.config.resolve(&c.app.config.dos.dosemu);
    if dos && !dosemu.exists() {
        tracing::warn!(door = %door.id, dosemu = %dosemu.display(), "DOSEMU not installed");
        let msg = c.f("doors.dos_unavailable", &[("name", &door.name)]);
        c.sayln(&msg);
        return Ok(Outcome::NotStarted);
    }
    let node = c.lease.number().0;
    let run_dir = c.app.config.resolve(&c.app.config.paths.run_dir);
    let _lock = if door.multi_node {
        None
    } else {
        match lantern_doors::try_lock(&run_dir.join("locks"), door) {
            Ok(Some(lock)) => Some(lock),
            Ok(None) => {
                let msg = c.f("doors.busy", &[("name", &door.name)]);
                c.sayln(&msg);
                return Ok(Outcome::NotStarted);
            }
            Err(e) => return failed(c, door, &e.to_string()),
        }
    };

    let u = user(c)?;
    let node_dir = c.app.config.node_dir(node);
    let time_left = c.time_left();
    let info = c.term.info();
    // DOS doors see the node directory as drive G: and the caller on COM1.
    let drop_dir = if dos {
        format!("{}\\", lantern_doors::DOS_NODE_DRIVE)
    } else {
        node_dir.display().to_string()
    };
    let drop = DropInfo {
        bbs_name: c.app.config.bbs.name.clone(),
        sysop_name: c.app.config.bbs.sysop.clone(),
        node,
        user_name: u.name.clone(),
        user_number: u32::try_from(u.id.0).unwrap_or(0),
        location: u.location.clone(),
        phone: u.phone.clone(),
        access: u.access.bbs,
        total_calls: u.total_calls,
        last_call: u.last_call.map(|t| t.with_timezone(&Local)),
        call_started: c
            .logged_in_at
            .map(|(_, t)| t.with_timezone(&Local))
            .unwrap_or_else(Local::now),
        seconds_left: time_left.as_secs(),
        ansi: c.term.ansi(),
        screen_rows: u8::try_from(info.height).unwrap_or(24),
        expert: u.help_level == HelpLevel::Expert,
        node_dir: drop_dir.clone(),
        com_port: u8::from(dos),
        baud: 38400,
    };
    let drop_files = match fresh_dir(&node_dir)
        .map_err(lantern_doors::DoorError::from)
        .and_then(|()| lantern_doors::write_drop_files(door, &node_dir, &drop))
    {
        Ok(p) => p,
        Err(e) => return failed(c, door, &e.to_string()),
    };
    let ctx = LaunchContext {
        node,
        node_dir: node_dir.clone(),
        drop_dir,
        drop_files,
        user: u.name.clone(),
        seconds_left: time_left.as_secs(),
        ansi: c.term.ansi(),
        utf8: info.charset == Charset::Utf8,
        width: info.width,
        height: info.height,
    };
    let dos_launch = if dos {
        let runtime = lantern_doors::DosRuntime {
            dosemu,
            port_wait: Duration::from_secs(c.app.config.dos.port_wait_secs),
        };
        match lantern_doors::dos_command(door, &ctx, &runtime) {
            Ok(l) => Some((l, runtime.port_wait)),
            Err(e) => return failed(c, door, &e.to_string()),
        }
    } else {
        None
    };
    let door_limit = door
        .max_minutes
        .map(|m| Duration::from_secs(m * 60))
        .unwrap_or(Duration::MAX);
    let limits = Limits {
        wall: time_left.min(door_limit),
        idle: Duration::from_secs(c.app.config.limits.idle_timeout_secs),
        max_input: None,
        // CP437 doors on UTF-8 terminals: translate box and block characters.
        output_map: (door.charset == DoorCharset::Cp437
            && info.charset == lantern_term::Charset::Utf8)
            .then_some(lantern_term::cp437::stream_to_utf8 as lantern_xfer::bridge::OutputMap),
    };

    c.term.clear_screen();
    c.set_activity(NodeActivity::InDoor);
    let cancel = c.interrupted();
    let result = {
        let (r, w) = c.term.begin_raw().await?;
        match dos_launch {
            Some((launch, port_wait)) => {
                bridge::run_serial(
                    launch.command,
                    &door.id,
                    &launch.port,
                    port_wait,
                    r,
                    w,
                    &limits,
                    cancel,
                )
                .await
            }
            None => {
                let cmd = lantern_doors::native_command(door, &ctx);
                bridge::run(cmd, &door.id, r, w, &limits, cancel).await
            }
        }
    };
    c.set_activity(NodeActivity::MainMenu);
    if let Err(e) = fresh_dir(&node_dir) {
        tracing::warn!(dir = %node_dir.display(), error = %e, "couldn't clean node directory");
    }
    let report = match result {
        Ok(r) => r,
        Err(e) => {
            c.term.end_raw(SETTLE_QUIET, SETTLE_MAX).await;
            return failed(c, door, &e.to_string());
        }
    };
    tracing::info!(
        door = %door.id,
        node,
        user = %u.name,
        end = ?report.end,
        secs = report.elapsed.as_secs(),
        "door session"
    );
    if let Some(e) = c.raw_end_error(report.end) {
        return Err(e);
    }
    c.term.end_raw(SETTLE_QUIET, SETTLE_MAX).await;
    match report.end {
        End::Idle => return Err(Flow::Term(TermError::Idle)),
        End::TimedOut => {
            c.term.newline();
            let msg = c.f("doors.time_up", &[("name", &door.name)]);
            c.sayln(&msg);
            return Ok(Outcome::TimedOut);
        }
        _ => {}
    }
    Ok(Outcome::Finished)
}

fn failed(c: &mut Caller, door: &DoorConfig, error: &str) -> FlowResult<Outcome> {
    tracing::error!(door = %door.id, error, "door failed to start");
    let msg = c.f("doors.failed", &[("name", &door.name)]);
    c.sayln(&msg);
    Ok(Outcome::NotStarted)
}
