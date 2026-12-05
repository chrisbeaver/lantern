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
    /// A DOS program under an emulator (not available yet).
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
    /// Program and arguments. Placeholders: `{node}`, `{node_dir}`, `{dropfile}` (path of
    /// the first drop file), `{user}`, `{minutes}`, `{seconds}`, `{charset}` (`cp437` or
    /// `utf8`: what the caller's terminal expects).
    pub command: Vec<String>,
    /// Extra environment variables for the door; values take the same placeholders.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Directory to run in (the door's own files). Defaults to the node directory.
    #[serde(default)]
    pub working_dir: Option<PathBuf>,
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
}

fn yes() -> bool {
    true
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

/// Values for a native door's command-line placeholders and environment.
#[derive(Debug, Clone)]
pub struct LaunchContext {
    pub node: u16,
    pub node_dir: PathBuf,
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
}
