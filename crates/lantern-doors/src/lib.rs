//! Doors for Lantern BBS: per-door configuration, drop files, and launching.
//!
//! A door is an outside program the caller plays through the BBS. Native Linux doors
//! talk to the caller on stdin/stdout through [`lantern_xfer::bridge`]; DOS doors (run
//! under DOSEMU2) come later. Each run gets the node's own directory for drop files and
//! scratch, a wall-clock limit from the caller's remaining time, and is killed with its
//! whole process group when the caller hangs up.

pub mod dropfile;

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::path::{Path, PathBuf};

use nix::fcntl::{Flock, FlockArg};
use serde::Deserialize;
use tokio::process::Command;

pub use dropfile::{DropFile, DropInfo};

#[derive(Debug, thiserror::Error)]
pub enum DoorError {
    #[error("can't read {0}: {1}")]
    Read(PathBuf, std::io::Error),
    #[error("invalid door {0}: {1}")]
    Parse(PathBuf, Box<toml::de::Error>),
    #[error("door {0}: {1}")]
    Invalid(String, String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// How a door runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DoorKind {
    /// A Linux program on stdin/stdout.
    #[default]
    Native,
    /// A DOS program under DOSEMU2, talking to the caller through COM1 (FOSSIL).
    Dos,
}

/// One door, from `<doors_dir>/<id>.toml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoorConfig {
    /// File name without `.toml`; used for locks and logs.
    #[serde(skip)]
    pub id: String,
    /// Shown on the doors menu.
    pub name: String,
    /// Menu hotkey.
    pub key: char,
    #[serde(default)]
    pub description: String,
    /// Minimum BBS access level.
    #[serde(default)]
    pub access: u8,
    #[serde(default)]
    pub kind: DoorKind,
    /// Native doors: program and arguments. DOS doors: batch-file lines, run from the
    /// door's directory (drive `H:`), e.g. `["CALL START.BAT {node}"]`.
    /// Placeholders: `{node}`, `{node_dir}`, `{drop_dir}` (where the drop files are, as
    /// the door sees it: `G:\` for DOS doors), `{dropfile}` (first drop file),
    /// `{user}`, `{minutes}`, `{seconds}`, `{charset}` (`cp437` or `utf8`: what the
    /// caller's terminal expects).
    pub command: Vec<String>,
    /// Extra environment variables for the door; values take the same placeholders.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Directory to run in (the door's own files). Native doors default to the node
    /// directory; DOS doors require it (it becomes drive `H:`).
    #[serde(default)]
    pub working_dir: Option<PathBuf>,
    /// Files written into the door's directory before each run (placeholders filled in,
    /// CRLF line ends), for doors that keep per-node settings in their own files.
    #[serde(default, rename = "node_file")]
    pub node_files: Vec<NodeFile>,
    /// Drop files to write before launch: "door.sys", "dorinfo", "chain.txt".
    #[serde(default)]
    pub drop_files: Vec<DropFile>,
    /// Longest one visit may last, in minutes (the caller's time left also applies).
    #[serde(default)]
    pub max_minutes: Option<u64>,
    /// Whether several nodes may be in the door at once.
    #[serde(default = "yes")]
    pub multi_node: bool,
    /// "Press any key" before returning to the doors menu.
    #[serde(default = "yes")]
    pub pause_after: bool,
    /// What the door writes: "cp437" (DOS and classic BBS doors; translated for UTF-8
    /// terminals) or "utf8" (passed through as is).
    #[serde(default)]
    pub charset: DoorCharset,
    /// DOS doors: run with DOS's clock this many years behind today, for games that stop
    /// working after 1999. A multiple of 28 keeps weekdays and leap years in step.
    #[serde(default)]
    pub dos_years_back: u16,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DoorCharset {
    #[default]
    Cp437,
    Utf8,
}

fn yes() -> bool {
    true
}

/// A per-node settings file a door expects in its own directory.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeFile {
    /// File name relative to the door's directory, e.g. `NODE{node}.DAT`.
    pub path: String,
    pub text: String,
}

impl DoorConfig {
    pub fn parse(id: &str, path: &Path, text: &str) -> Result<DoorConfig, DoorError> {
        let mut d: DoorConfig =
            toml::from_str(text).map_err(|e| DoorError::Parse(path.to_owned(), Box::new(e)))?;
        d.id = id.to_owned();
        d.key = d.key.to_ascii_uppercase();
        let bad = |why: &str| Err(DoorError::Invalid(id.to_owned(), why.to_owned()));
        if d.name.trim().is_empty() {
            return bad("name is empty");
        }
        if d.command.first().is_none_or(|p| p.trim().is_empty()) {
            return bad("command is empty");
        }
        if !d.key.is_ascii_alphanumeric() || d.key == 'Q' {
            return bad("key must be a letter or digit other than Q");
        }
        if d.kind == DoorKind::Dos && d.working_dir.is_none() {
            return bad("DOS doors need working_dir (the door's own directory)");
        }
        if d.dos_years_back > 0 && d.kind != DoorKind::Dos {
            return bad("dos_years_back is for DOS doors");
        }
        if dos_date(d.dos_years_back, chrono::Local::now().date_naive()).is_none() {
            return bad("dos_years_back goes before 1980, DOS's first year");
        }
        for f in &d.node_files {
            let p = Path::new(&f.path);
            if f.path.is_empty()
                || p.is_absolute()
                || p.components()
                    .any(|c| !matches!(c, std::path::Component::Normal(_)))
            {
                return bad("node_file path must be a plain name inside the door directory");
            }
        }
        Ok(d)
    }
}

/// All doors in `dir`, sorted by hotkey. A missing directory means no doors.
pub fn load_doors(dir: &Path) -> Result<Vec<DoorConfig>, DoorError> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(DoorError::Read(dir.to_owned(), e)),
    };
    let mut doors = Vec::new();
    for entry in entries {
        let path = entry
            .map_err(|e| DoorError::Read(dir.to_owned(), e))?
            .path();
        if path.extension().and_then(|e| e.to_str()) != Some("toml") {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|s| s.to_str()).map(str::to_owned) else {
            continue;
        };
        let text = std::fs::read_to_string(&path).map_err(|e| DoorError::Read(path.clone(), e))?;
        doors.push(DoorConfig::parse(&id, &path, &text)?);
    }
    doors.sort_by_key(|d| d.key);
    let mut seen: HashMap<char, &str> = HashMap::new();
    for d in &doors {
        if let Some(other) = seen.insert(d.key, &d.id) {
            return Err(DoorError::Invalid(
                d.id.clone(),
                format!("key {} is also used by {other}", d.key),
            ));
        }
    }
    Ok(doors)
}

/// Held while a single-node door is in use; released when dropped (or if the server
/// dies, by the kernel).
pub struct DoorLock {
    _lock: Flock<File>,
}

/// Take the lock for a door that allows one node at a time. `None` if another node has
/// it.
pub fn try_lock(locks_dir: &Path, door: &DoorConfig) -> Result<Option<DoorLock>, DoorError> {
    std::fs::create_dir_all(locks_dir)?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(locks_dir.join(format!("{}.lock", door.id)))?;
    match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
        Ok(lock) => Ok(Some(DoorLock { _lock: lock })),
        Err((_, nix::errno::Errno::EWOULDBLOCK)) => Ok(None),
        Err((_, e)) => Err(DoorError::Io(e.into())),
    }
}

/// Write the door's drop files into `node_dir`; returns their paths (first one is
/// `{dropfile}`).
pub fn write_drop_files(
    door: &DoorConfig,
    node_dir: &Path,
    info: &DropInfo,
) -> Result<Vec<PathBuf>, DoorError> {
    let mut paths = Vec::new();
    for kind in &door.drop_files {
        let path = node_dir.join(kind.file_name(info.node));
        std::fs::write(&path, kind.render(info))?;
        paths.push(path);
    }
    Ok(paths)
}

/// Values for a door's placeholders and environment.
#[derive(Debug, Clone)]
pub struct LaunchContext {
    pub node: u16,
    pub node_dir: PathBuf,
    /// Where the drop files are, as the door sees it.
    pub drop_dir: String,
    pub drop_files: Vec<PathBuf>,
    pub user: String,
    pub seconds_left: u64,
    pub ansi: bool,
    /// The caller's terminal takes UTF-8 (otherwise CP437 bytes).
    pub utf8: bool,
    pub width: u16,
    pub height: u16,
}

impl LaunchContext {
    fn charset(&self) -> &'static str {
        if self.utf8 {
            "utf8"
        } else {
            "cp437"
        }
    }
}

fn expand(arg: &str, ctx: &LaunchContext) -> String {
    let dropfile = ctx
        .drop_files
        .first()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    arg.replace("{node}", &ctx.node.to_string())
        .replace("{node_dir}", &ctx.node_dir.display().to_string())
        .replace("{drop_dir}", &ctx.drop_dir)
        .replace("{dropfile}", &dropfile)
        .replace("{user}", &ctx.user)
        .replace("{minutes}", &(ctx.seconds_left / 60).to_string())
        .replace("{seconds}", &ctx.seconds_left.to_string())
        .replace("{charset}", ctx.charset())
}

/// The command for a native door: placeholders filled in, a clean environment, run in
/// the door's directory (or the node directory).
pub fn native_command(door: &DoorConfig, ctx: &LaunchContext) -> Command {
    let argv: Vec<String> = door.command.iter().map(|a| expand(a, ctx)).collect();
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .current_dir(door.working_dir.as_deref().unwrap_or(&ctx.node_dir))
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("HOME", &ctx.node_dir)
        .env("LANG", "C")
        .env("TERM", if ctx.ansi { "ansi" } else { "dumb" })
        .env("COLUMNS", ctx.width.to_string())
        .env("LINES", ctx.height.to_string())
        .env("LANTERN_NODE", ctx.node.to_string())
        .env("LANTERN_NODE_DIR", &ctx.node_dir)
        .env("LANTERN_USER", &ctx.user)
        .env("LANTERN_SECONDS_LEFT", ctx.seconds_left.to_string())
        .env("LANTERN_CHARSET", ctx.charset());
    if let Some(first) = ctx.drop_files.first() {
        cmd.env("LANTERN_DROPFILE", first);
    }
    for (name, value) in &door.env {
        cmd.env(name, expand(value, ctx));
    }
    cmd
}

/// The drive letters a DOS door sees (fixed by the command line [`dos_command`] builds).
pub const DOS_NODE_DRIVE: &str = "G:";
pub const DOS_DOOR_DRIVE: &str = "H:";

/// Where DOSEMU is and how long to wait for it to bring up COM1.
#[derive(Debug, Clone)]
pub struct DosRuntime {
    pub dosemu: PathBuf,
    pub port_wait: std::time::Duration,
}

/// A DOS door ready to start: the command, and the COM1 pseudo-terminal it will create.
pub struct DosLaunch {
    pub command: Command,
    pub port: PathBuf,
}

/// The `DATE` command that sets DOS's clock `years_back` years before `today`, or an empty
/// string for 0. None if that is before 1980, where DOS dates start. February 29 becomes
/// the 28th in a year without one.
pub fn dos_date(years_back: u16, today: chrono::NaiveDate) -> Option<String> {
    use chrono::Datelike;
    if years_back == 0 {
        return Some(String::new());
    }
    let year = today.year() - i32::from(years_back);
    if year < 1980 {
        return None;
    }
    let day = today
        .with_year(year)
        .or_else(|| today.with_day(28).and_then(|d| d.with_year(year)))?;
    Some(format!("DATE {}", day.format("%m-%d-%Y")))
}

fn crlf(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for line in text.lines() {
        lantern_term::cp437::encode(line, &mut out);
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// Prepare a DOS door run: write its node files, a DOSEMU rc file with COM1 on a
/// pseudo-terminal in the node directory, and a batch file that loads the FOSSIL driver
/// and runs the door's command lines from its directory. The node directory becomes
/// `G:` (drop files) and the door's directory `H:`.
pub fn dos_command(
    door: &DoorConfig,
    ctx: &LaunchContext,
    runtime: &DosRuntime,
) -> Result<DosLaunch, DoorError> {
    let door_dir = door
        .working_dir
        .as_deref()
        .ok_or_else(|| DoorError::Invalid(door.id.clone(), "no working_dir".into()))?;
    for f in &door.node_files {
        std::fs::write(
            door_dir.join(expand(&f.path, ctx)),
            crlf(&expand(&f.text, ctx)),
        )?;
    }
    let node_dir = &ctx.node_dir;
    let node_str = node_dir.display().to_string();
    if node_str.contains('"') {
        return Err(DoorError::Invalid(
            door.id.clone(),
            "node directory path has a quote".into(),
        ));
    }
    let port = node_dir.join("com1");
    let rc = node_dir.join("dosemurc");
    std::fs::write(&rc, format!("$_com1 = \"pts {}\"\n", port.display()))?;
    let mut batch = String::from("@echo off\nfossil.com >NUL\n");
    if let Some(date) =
        dos_date(door.dos_years_back, chrono::Local::now().date_naive()).filter(|d| !d.is_empty())
    {
        batch.push_str(&date);
        batch.push('\n');
    }
    batch.push_str(&format!("{DOS_DOOR_DRIVE}\ncd \\\n"));
    for line in &door.command {
        batch.push_str(&expand(line, ctx));
        batch.push('\n');
    }
    std::fs::write(node_dir.join("RUN.BAT"), crlf(&batch))?;
    let local = node_dir.join("dosemu");
    std::fs::create_dir_all(&local)?;

    let mut cmd = Command::new(&runtime.dosemu);
    cmd.arg("-f")
        .arg(&rc)
        .arg("--Flocal_dir")
        .arg(&local)
        .arg("-dumb")
        .arg("-d")
        .arg(door_dir)
        .arg("-K")
        .arg(node_dir)
        .arg("-E")
        .arg("RUN.BAT")
        .current_dir(node_dir)
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("HOME", node_dir)
        .env("LANG", "C")
        .env("TERM", "dumb");
    Ok(DosLaunch { command: cmd, port })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_validate() {
        let p = Path::new("x.toml");
        let d = DoorConfig::parse(
            "trivia",
            p,
            r#"
name = "Trivia"
key = "t"
command = ["/usr/games/trivia", "{dropfile}", "--node", "{node}"]
drop_files = ["door.sys", "dorinfo"]
multi_node = false
"#,
        )
        .unwrap();
        assert_eq!(d.key, 'T');
        assert_eq!(d.drop_files, vec![DropFile::DoorSys, DropFile::Dorinfo]);
        assert!(!d.multi_node && d.pause_after);
        assert!(DoorConfig::parse("q", p, "name = \"Q\"\nkey = \"q\"\ncommand = [\"x\"]").is_err());
        assert!(DoorConfig::parse("e", p, "name = \"E\"\nkey = \"e\"\ncommand = []").is_err());
        assert!(DoorConfig::parse(
            "u",
            p,
            "name = \"U\"\nkey = \"u\"\ncommand = [\"x\"]\nbogus = 1"
        )
        .is_err());
    }

    #[test]
    fn load_dir_sorts_and_rejects_duplicate_keys() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_doors(&dir.path().join("missing")).unwrap().is_empty());
        std::fs::write(
            dir.path().join("b.toml"),
            "name = \"B\"\nkey = \"B\"\ncommand = [\"b\"]",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("a.toml"),
            "name = \"A\"\nkey = \"A\"\ncommand = [\"a\"]",
        )
        .unwrap();
        std::fs::write(dir.path().join("notes.txt"), "ignored").unwrap();
        let ids: Vec<_> = load_doors(dir.path())
            .unwrap()
            .into_iter()
            .map(|d| d.id)
            .collect();
        assert_eq!(ids, vec!["a", "b"]);
        std::fs::write(
            dir.path().join("c.toml"),
            "name = \"C\"\nkey = \"a\"\ncommand = [\"c\"]",
        )
        .unwrap();
        assert!(load_doors(dir.path()).is_err());
    }

    #[test]
    fn single_node_lock() {
        let dir = tempfile::tempdir().unwrap();
        let door = DoorConfig::parse(
            "solo",
            Path::new("s"),
            "name = \"S\"\nkey = \"S\"\ncommand = [\"s\"]",
        )
        .unwrap();
        let first = try_lock(dir.path(), &door).unwrap();
        assert!(first.is_some());
        assert!(try_lock(dir.path(), &door).unwrap().is_none());
        drop(first);
        assert!(try_lock(dir.path(), &door).unwrap().is_some());
    }

    #[test]
    fn placeholders() {
        let ctx = LaunchContext {
            node: 3,
            node_dir: PathBuf::from("/run/lantern/node3"),
            drop_dir: "/run/lantern/node3".into(),
            drop_files: vec![PathBuf::from("/run/lantern/node3/DOOR.SYS")],
            user: "ALICE".into(),
            seconds_left: 600,
            ansi: true,
            utf8: false,
            width: 80,
            height: 24,
        };
        assert_eq!(expand("{dropfile}", &ctx), "/run/lantern/node3/DOOR.SYS");
        assert_eq!(expand("-n{node} -t{minutes}", &ctx), "-n3 -t10");
        assert_eq!(expand("{charset}", &ctx), "cp437");
        let utf8 = LaunchContext { utf8: true, ..ctx };
        assert_eq!(expand("{charset}", &utf8), "utf8");
    }

    #[test]
    fn door_env_is_expanded() {
        let door = DoorConfig::parse(
            "sre",
            Path::new("sre.toml"),
            "name = \"S\"\nkey = \"S\"\ncommand = [\"sre\"]\n\
             env = { SRE_CHARSET = \"{charset}\", GAME_NODE = \"n{node}\" }",
        )
        .unwrap();
        let ctx = LaunchContext {
            node: 2,
            node_dir: PathBuf::from("/tmp"),
            drop_dir: "/tmp/".into(),
            drop_files: Vec::new(),
            user: "BOB".into(),
            seconds_left: 60,
            ansi: true,
            utf8: true,
            width: 80,
            height: 24,
        };
        let cmd = native_command(&door, &ctx);
        let envs: HashMap<String, String> = cmd
            .as_std()
            .get_envs()
            .filter_map(|(k, v)| Some((k.to_str()?.to_owned(), v?.to_str()?.to_owned())))
            .collect();
        assert_eq!(envs.get("SRE_CHARSET").map(String::as_str), Some("utf8"));
        assert_eq!(envs.get("GAME_NODE").map(String::as_str), Some("n2"));
        assert_eq!(
            envs.get("LANTERN_CHARSET").map(String::as_str),
            Some("utf8")
        );
    }

    #[test]
    fn dos_door_files_and_command() {
        let door_dir = tempfile::tempdir().unwrap();
        let node_dir = tempfile::tempdir().unwrap();
        let toml = format!(
            r#"
name = "LORD"
key = "L"
kind = "dos"
working_dir = "{}"
command = ["CALL START.BAT {{node}}"]
drop_files = ["door.sys"]

[[node_file]]
path = "NODE{{node}}.DAT"
text = """
BBSTYPE DOORSYS
BBSDROP {{drop_dir}}
"""
"#,
            door_dir.path().display()
        );
        let door = DoorConfig::parse("lord", Path::new("lord.toml"), &toml).unwrap();
        let ctx = LaunchContext {
            node: 2,
            node_dir: node_dir.path().to_owned(),
            drop_dir: "G:\\".into(),
            drop_files: vec![],
            user: "ALICE".into(),
            seconds_left: 600,
            ansi: true,
            utf8: false,
            width: 80,
            height: 24,
        };
        let runtime = DosRuntime {
            dosemu: PathBuf::from("/usr/bin/dosemu"),
            port_wait: std::time::Duration::from_secs(5),
        };
        let launch = dos_command(&door, &ctx, &runtime).unwrap();
        assert_eq!(launch.port, node_dir.path().join("com1"));
        assert_eq!(
            std::fs::read(door_dir.path().join("NODE2.DAT")).unwrap(),
            b"BBSTYPE DOORSYS\r\nBBSDROP G:\\\r\n"
        );
        assert_eq!(
            std::fs::read_to_string(node_dir.path().join("RUN.BAT")).unwrap(),
            "@echo off\r\nfossil.com >NUL\r\nH:\r\ncd \\\r\nCALL START.BAT 2\r\n"
        );
        let rc = std::fs::read_to_string(node_dir.path().join("dosemurc")).unwrap();
        assert_eq!(
            rc,
            format!("$_com1 = \"pts {}/com1\"\n", node_dir.path().display())
        );
        let args: Vec<String> = launch
            .command
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args[args.len() - 2..],
            ["-E".to_string(), "RUN.BAT".to_string()]
        );
    }

    #[test]
    fn dos_dates_go_back_whole_years() {
        let day = |y, m, d| chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap();
        assert_eq!(dos_date(0, day(2026, 12, 6)).unwrap(), "");
        assert_eq!(dos_date(28, day(2026, 12, 6)).unwrap(), "DATE 12-06-1998");
        assert_eq!(dos_date(27, day(2028, 2, 29)).unwrap(), "DATE 02-28-2001");
        assert_eq!(dos_date(28, day(2028, 2, 29)).unwrap(), "DATE 02-29-2000");
        assert!(dos_date(47, day(2026, 12, 6)).is_none());
    }

    #[test]
    fn years_back_sets_the_dos_clock_and_needs_a_dos_door() {
        let dir = tempfile::tempdir().unwrap();
        let node_dir = tempfile::tempdir().unwrap();
        let toml = format!(
            "name = \"BRE\"\nkey = \"B\"\nkind = \"dos\"\nworking_dir = \"{}\"\n\
             command = [\"BRE\"]\ndos_years_back = 28\n",
            dir.path().display()
        );
        let door = DoorConfig::parse("bre", Path::new("bre.toml"), &toml).unwrap();
        let ctx = LaunchContext {
            node: 1,
            node_dir: node_dir.path().to_owned(),
            drop_dir: "G:\\".into(),
            drop_files: vec![],
            user: "ALICE".into(),
            seconds_left: 600,
            ansi: true,
            utf8: false,
            width: 80,
            height: 24,
        };
        let runtime = DosRuntime {
            dosemu: PathBuf::from("/usr/bin/dosemu"),
            port_wait: std::time::Duration::from_secs(5),
        };
        dos_command(&door, &ctx, &runtime).unwrap();
        let bat = std::fs::read_to_string(node_dir.path().join("RUN.BAT")).unwrap();
        let date = dos_date(28, chrono::Local::now().date_naive()).unwrap();
        assert_eq!(
            bat,
            format!("@echo off\r\nfossil.com >NUL\r\n{date}\r\nH:\r\ncd \\\r\nBRE\r\n")
        );

        let p = Path::new("x.toml");
        let native = "name = \"D\"\nkey = \"D\"\ncommand = [\"x\"]\ndos_years_back = 28";
        assert!(DoorConfig::parse("d", p, native).is_err());
        let too_far = toml.replace("= 28", "= 60");
        assert!(DoorConfig::parse("d", p, &too_far).is_err());
    }

    #[test]
    fn dos_doors_need_a_directory_and_safe_node_files() {
        let p = Path::new("x.toml");
        assert!(DoorConfig::parse(
            "d",
            p,
            "name = \"D\"\nkey = \"D\"\nkind = \"dos\"\ncommand = [\"X\"]"
        )
        .is_err());
        let bad = "name = \"D\"\nkey = \"D\"\nkind = \"dos\"\nworking_dir = \"/x\"\ncommand = [\"X\"]\n[[node_file]]\npath = \"../evil\"\ntext = \"\"";
        assert!(DoorConfig::parse("d", p, bad).is_err());
    }
}
