//! Record a sysop setting up a door by hand, and turn it into a recipe.
//!
//! The setup program runs on the sysop's terminal (under `dosemu -t`, like `door dos`)
//! while every chunk of output and every keypress is timestamped. Afterwards the output
//! is replayed through a terminal emulator to see what was on screen at each keypress:
//! each burst of keys becomes a script step "wait for <the prompt>, then type <keys>".

use std::io::{Read, Write};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::catalog::Entry;
use crate::expect::{Session, Step};
use crate::{CatalogError, Result};

/// Ctrl-]: stop recording without saving.
pub const ABORT_KEY: u8 = 0x1d;

/// Keys typed closer together than this belong to one step (a word, a path).
const GROUP_GAP: f64 = 1.5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The program wrote this.
    Out(Vec<u8>),
    /// The sysop typed this.
    In(Vec<u8>),
}

/// A session: events with seconds since the start.
#[derive(Debug, Clone, Default)]
pub struct Recording {
    pub events: Vec<(f64, Event)>,
}

/// Proxy `session` to the sysop's terminal (`input` -> program, program -> `out`) until
/// the program exits, recording everything. Ctrl-] stops without saving.
pub fn record(
    session: &mut Session,
    input: impl Read + Send + 'static,
    out: &mut dyn Write,
) -> Result<Recording> {
    let start = Instant::now();
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut input = input;
        let mut buf = [0u8; 1024];
        loop {
            match input.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    if tx.send(buf[..n].to_vec()).is_err() {
                        return;
                    }
                }
            }
        }
    });
    let mut rec = Recording::default();
    loop {
        if let Some(chunk) = session.driver.next_chunk(Duration::from_millis(30)) {
            out.write_all(&chunk)?;
            out.flush()?;
            rec.events
                .push((start.elapsed().as_secs_f64(), Event::Out(chunk)));
        }
        while let Ok(keys) = rx.try_recv() {
            if keys.contains(&ABORT_KEY) {
                session.stop();
                return Err(CatalogError::Invalid("recording stopped (Ctrl-])".into()));
            }
            rec.events
                .push((start.elapsed().as_secs_f64(), Event::In(keys.clone())));
            session.driver.send_raw(&keys)?;
        }
        if session.driver.closed() {
            break;
        }
        if let Ok(Some(_)) = session.child.try_wait() {
            // Collect what's left, then stop.
            while let Some(chunk) = session.driver.next_chunk(Duration::from_millis(300)) {
                out.write_all(&chunk)?;
                rec.events
                    .push((start.elapsed().as_secs_f64(), Event::Out(chunk)));
            }
            break;
        }
    }
    out.flush()?;
    Ok(rec)
}

fn is_frame(c: char) -> bool {
    ('\u{2500}'..='\u{259f}').contains(&c)
}

/// The words in a screen line: split at frame characters (a dialog drawn over a menu
/// leaves both on one line), each piece trimmed. Pieces not already in `old` (the same
/// line earlier) come first, then longer ones. Only pieces with 4+ letters or digits.
fn pieces(line: &str, old: Option<&String>) -> Vec<String> {
    let mut p: Vec<String> = line
        .split(is_frame)
        .map(|t| t.trim().to_owned())
        .filter(|t| t.chars().filter(|c| c.is_alphanumeric()).count() >= 4)
        .collect();
    p.sort_by_key(|t| {
        (
            old.is_some_and(|o| o.contains(t.as_str())),
            std::cmp::Reverse(t.len()),
        )
    });
    p
}

/// The best piece of text in a line, if any.
fn meaningful(line: &str, old: Option<&String>) -> Option<String> {
    pieces(line, old).into_iter().next()
}

/// At most 40 characters from the end, starting at a word if one starts near.
fn tail40(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= 40 {
        return text.to_owned();
    }
    let tail: String = chars[chars.len() - 40..].iter().collect();
    match tail.find(' ') {
        Some(i) if i < 12 => tail[i + 1..].to_owned(),
        _ => tail,
    }
}

/// What the program was asking when the sysop pressed a key: the cursor's line up to the
/// cursor if it says something; otherwise, of the lines that changed since the previous
/// answer (a new dialog, a field opened for editing), the one nearest the cursor; failing
/// that, the nearest line with text. Frames are trimmed off; at most 40 characters.
fn prompt(screen: &vt100::Screen, before: &[String]) -> Option<String> {
    let (row, col) = screen.cursor_position();
    let (row, col) = (usize::from(row), usize::from(col));
    let rows: Vec<String> = screen.rows(0, 80).collect();
    if let Some(here) = rows.get(row) {
        let upto: String = here.chars().take(col).collect();
        if let Some(t) = meaningful(&upto, None) {
            return Some(tail40(&t));
        }
    }
    let changed: Vec<usize> = (0..rows.len())
        .filter(|&i| before.get(i) != Some(&rows[i]))
        .collect();
    let nearest = |idx: &mut dyn Iterator<Item = usize>| {
        idx.filter_map(|i| {
            meaningful(&rows[i], before.get(i)).map(|t| (i.abs_diff(row), i > row, t))
        })
        .min_by_key(|(d, below, _)| (*d, *below))
        .map(|(_, _, t)| tail40(&t))
    };
    nearest(&mut changed.into_iter()).or_else(|| nearest(&mut (0..rows.len())))
}

fn keys_text(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

/// Turn a recording into script steps.
pub fn script(rec: &Recording) -> Vec<Step> {
    let mut parser = vt100::Parser::new(
        std::num::NonZeroU16::new(25).unwrap_or(std::num::NonZeroU16::MIN),
        std::num::NonZeroU16::new(80).unwrap_or(std::num::NonZeroU16::MIN),
        0,
    );
    let mut steps: Vec<Step> = Vec::new();
    let mut last_key: Option<f64> = None;
    let mut ended_line = true;
    // The screen when the previous answer started, to see what changed since.
    let mut before: Vec<String> = Vec::new();
    for (t, ev) in &rec.events {
        match ev {
            Event::Out(b) => parser.process(b),
            Event::In(keys) => {
                let continues =
                    !ended_line && last_key.is_some_and(|l| t - l < GROUP_GAP) && !steps.is_empty();
                if continues {
                    if let Some(s) = steps.last_mut() {
                        s.send
                            .get_or_insert_with(String::new)
                            .push_str(&keys_text(keys));
                    }
                } else {
                    let expect = prompt(parser.screen(), &before);
                    before = parser.screen().rows(0, 80).collect();
                    steps.push(Step {
                        wait_secs: expect.is_none().then_some(2.0),
                        expect,
                        send: Some(keys_text(keys)),
                        nudge: None,
                    });
                }
                ended_line = keys.contains(&b'\r') || keys.contains(&b'\n');
                last_key = Some(*t);
            }
        }
    }
    steps
}

/// A TOML string literal.
fn q(s: &str) -> String {
    toml::Value::String(s.to_owned()).to_string()
}

fn script_toml(steps: &[Step]) -> String {
    let mut out = String::from("script = [\n");
    for s in steps {
        let mut parts = Vec::new();
        if let Some(w) = s.wait_secs {
            parts.push(format!("wait_secs = {w}"));
        }
        if let Some(e) = &s.expect {
            parts.push(format!("expect = {}", q(e)));
        }
        if let Some(k) = &s.send {
            parts.push(format!("send = {}", q(k)));
        }
        out.push_str(&format!("  {{ {} }},\n", parts.join(", ")));
    }
    out.push(']');
    out
}

/// What a recipe written from a recording needs.
pub struct RecipeInput<'a> {
    pub id: &'a str,
    pub title: &'a str,
    /// The catalog entry, for the download (without one, the recipe can't fetch the door).
    pub entry: Option<&'a Entry>,
    /// The installed door's config (its `working_dir` is dropped: the installer sets it).
    pub door: &'a toml::Table,
    /// The program that was run, as typed for `door record`.
    pub program: &'a str,
    pub steps: &'a [Step],
    pub per_node: bool,
    pub when: &'a str,
}

/// A complete recipe: download, unpack, the recorded setup, the door config.
pub fn recipe_toml(r: &RecipeInput) -> Result<String> {
    let mut door = r.door.clone();
    door.remove("working_dir");
    let door_text = toml::to_string(&door).map_err(|e| CatalogError::Invalid(e.to_string()))?;
    let mut out = format!(
        "# {title}: recorded by `lantern-server door record` on {when}.\n\
         # Check `status`, and that each `expect` is text the program always shows (not a\n\
         # player count or a date). Then test from scratch:\n\
         #   sudo -u lantern lantern-server door install {id} --force --recipe <this file>\n\n\
         id = {qid}\n\
         title = {qtitle}\n\
         # \"sold\" if anyone still sells it (no generated keys then), else \"abandoned\",\n\
         # \"free\" or \"open-source\".\n\
         status = \"abandoned\"\n\n\
         [[build]]\n\
         id = \"dos\"\n\
         platform = \"dos\"\n",
        title = r.title,
        when = r.when,
        id = r.id,
        qid = q(r.id),
        qtitle = q(r.title),
    );
    if let Some(v) = r.entry.and_then(|e| e.version.as_deref()) {
        out.push_str(&format!("version = {}\n", q(v)));
    }
    match r.entry.and_then(|e| e.files.first()) {
        Some(f) => {
            let urls: Vec<String> = f.urls.iter().map(|u| q(u)).collect();
            out.push_str(&format!(
                "\n[[build.download]]\nname = {}\nsha256 = {}\nurls = [{}]\n\n\
                 [[build.step]]\naction = \"unzip\"\nfile = {}\n# Also unpack archives inside it when the top level has no programs.\nnested = true\n",
                q(&f.name),
                q(&f.sha256),
                urls.join(", "),
                q(&f.name)
            ));
        }
        None => out.push_str(
            "\n# No catalog download for this door: add one so the recipe can fetch it.\n\
             # [[build.download]]\n# name = \"door.zip\"\n# sha256 = \"...\"\n# urls = [\"https://...\"]\n\
             # [[build.step]]\n# action = \"unzip\"\n# file = \"door.zip\"\n# nested = true\n",
        ),
    }
    out.push_str(&format!(
        "\n# Recorded: {n} answer(s) to {program}.\n[[build.step]]\naction = \"dos\"\nrun = {qp}\n",
        n = r.steps.len(),
        program = r.program,
        qp = q(r.program)
    ));
    if r.per_node {
        out.push_str(
            "# Runs once per node: put {node} where the recording typed a node number.\nper_node = true\n",
        );
    }
    out.push_str(&script_toml(r.steps));
    out.push_str("\n\n[build.door]\n");
    out.push_str(&door_text);
    out.push_str(
        "\n# How a caller's first visit should look. Without this the check only requires\n\
         # the door to draw a screen. For example:\n\
         # [build.verify]\n# script = [ { expect = \"Enter your name\" } ]\n",
    );
    // It must parse as a recipe.
    let _: crate::recipe::Recipe = toml::from_str(&out)
        .map_err(|e| CatalogError::Invalid(format!("generated recipe: {e}")))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(events: &[(f64, &[u8], bool)]) -> Recording {
        Recording {
            events: events
                .iter()
                .map(|(t, b, input)| {
                    (
                        *t,
                        if *input {
                            Event::In(b.to_vec())
                        } else {
                            Event::Out(b.to_vec())
                        },
                    )
                })
                .collect(),
        }
    }

    #[test]
    fn keys_become_steps_at_prompts() {
        let r = rec(&[
            (
                0.0,
                b"\x1b[2J\x1b[1;1HMain menu\r\nNode editor: (X=Exit) [X] : ",
                false,
            ),
            (1.0, b"B", true),
            (1.1, b"B\r\nPath: ", false),
            // A path typed quickly is one step, ended by Enter.
            (3.0, b"G", true),
            (3.1, b"G", false),
            (3.2, b":", true),
            (3.3, b":", false),
            (3.4, b"\\", true),
            (3.6, b"\r", true),
            (4.0, b"\r\n\r\nSelect a type [1] : ", false),
            (6.0, b"7", true),
        ]);
        let s = script(&r);
        assert_eq!(s.len(), 3, "{s:?}");
        assert_eq!(s[0].expect.as_deref(), Some("Node editor: (X=Exit) [X] :"));
        assert_eq!(s[0].send.as_deref(), Some("B"));
        assert_eq!(s[1].expect.as_deref(), Some("Path:"));
        assert_eq!(s[1].send.as_deref(), Some("G:\\\r"));
        assert_eq!(s[2].expect.as_deref(), Some("Select a type [1] :"));
        assert_eq!(s[2].send.as_deref(), Some("7"));
    }

    #[test]
    fn framed_menus_use_what_changed() {
        let menu = "\x1b[2J\x1b[1;1H\u{2588} \u{2502}[2] Path to Drop File..... C:\\BBS      \u{2502} \u{2588}\r\n\u{2588} \u{2502}[X] Exit to dos                \u{2502} \u{2588}\r\n\u{2588} \u{2502}                               \u{2502} \u{2588}\x1b[3;30H";
        let dialog = "\x1b[1;5H\u{2551} YOU ARE ABOUT TO EXIT! \u{2551}\x1b[2;5H\u{2551} Really leave? [Y/N]    \u{2551}\x1b[3;30H";
        let r = rec(&[
            (0.0, menu.as_bytes(), false),
            (2.0, b"X", true),
            (2.5, dialog.as_bytes(), false),
            (4.0, b"Y", true),
        ]);
        let s = script(&r);
        assert_eq!(s.len(), 2, "{s:?}");
        // Cursor on an empty framed row: the nearest line with words.
        assert_eq!(s[0].expect.as_deref(), Some("[X] Exit to dos"));
        // After X, the dialog's lines changed; the nearest one to the cursor.
        assert_eq!(s[1].expect.as_deref(), Some("Really leave? [Y/N]"));
    }

    #[test]
    fn long_prompts_are_trimmed_and_blank_screens_wait() {
        let r = rec(&[
            (0.5, b"\r", true),
            (
                1.0,
                b"Please enter the full name of the system operator of this board: ",
                false,
            ),
            (3.0, b"Ada\r", true),
        ]);
        let s = script(&r);
        assert_eq!(s[0].expect, None);
        assert_eq!(s[0].wait_secs, Some(2.0));
        let e = s[1].expect.as_deref().unwrap();
        assert!(
            e.chars().count() <= 40 && e.ends_with("of this board:"),
            "{e}"
        );
    }

    #[test]
    fn writes_a_recipe_that_parses() {
        let entry: crate::catalog::Catalog = toml::from_str(
            r#"
[[door]]
id = "ant-raid"
title = "Ant Raid"
version = "1.10"
platforms = ["dos"]
[[door.file]]
name = "ant110.zip"
urls = ["http://example.org/ant110.zip"]
sha256 = "ad3f"
"#,
        )
        .unwrap();
        let door: toml::Table = toml::from_str(
            "name = \"Ant Raid\"\nkey = \"A\"\nkind = \"dos\"\ncommand = [\"ANTRAID.EXE {drop_dir}DOOR.SYS\"]\nworking_dir = \"/x\"\ndrop_files = [\"door.sys\"]\n",
        )
        .unwrap();
        let steps = vec![Step {
            expect: Some("BBS name?".into()),
            send: Some("Lantern \"Test\"\r\u{1b}".into()),
            wait_secs: None,
            nudge: None,
        }];
        let text = recipe_toml(&RecipeInput {
            id: "ant-raid",
            title: "Ant Raid",
            entry: entry.doors.first(),
            door: &door,
            program: "INSTALL",
            steps: &steps,
            per_node: false,
            when: "2026-12-05",
        })
        .unwrap();
        let r: crate::recipe::Recipe = toml::from_str(&text).unwrap();
        assert_eq!(r.builds[0].downloads[0].name, "ant110.zip");
        assert!(!r.builds[0].door.contains_key("working_dir"));
        match &r.builds[0].steps[1] {
            crate::recipe::Step::Dos { run, script, .. } => {
                assert_eq!(run, "INSTALL");
                assert_eq!(script[0].send.as_deref(), Some("Lantern \"Test\"\r\u{1b}"));
            }
            other => panic!("{other:?}"),
        }
    }
}
