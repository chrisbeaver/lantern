//! Installing doors: from a recipe (no questions), or from any archive the sysop names.
//!
//! Every install is staged in `<games_dir>/.<id>.new` and only moved into place (and its
//! config written to `doors_dir`) once every step has worked, so a failed install never
//! leaves a half-set-up door on the menu or damages an installed one.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use lantern_doors::{DoorConfig, DoorKind};

use crate::catalog::Platform;
use crate::detect::{self, Detection};
use crate::expect::{self, fill};
use crate::fetch;
use crate::recipe::{Build, Recipe, Step};
use crate::{CatalogError, Paths, Result};

/// Progress messages for the sysop.
pub type Log<'a> = &'a mut dyn FnMut(&str);

/// A door id: lower-case letters, digits and dashes.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !id.starts_with('-')
}

/// Make an id from a name: "Legend of the Red Dragon" -> "legend-of-the-red-dragon".
pub fn id_from(name: &str) -> String {
    let mut s = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c.to_ascii_lowercase());
        } else if !s.ends_with('-') && !s.is_empty() {
            s.push('-');
        }
    }
    let s = s.trim_end_matches('-').chars().take(40).collect::<String>();
    if s.is_empty() {
        "door".into()
    } else {
        s
    }
}

/// What an install produced.
#[derive(Debug, Clone)]
pub struct Installed {
    pub id: String,
    pub dir: PathBuf,
    pub config: PathBuf,
    pub door: DoorConfig,
}

fn need_dosemu(paths: &Paths) -> Result<()> {
    if paths.dosemu.is_file() {
        Ok(())
    } else {
        Err(CatalogError::Missing(
            "DOSEMU2".into(),
            format!(
                "{} not found. On Debian/Ubuntu: sudo add-apt-repository ppa:dosemu2/ppa && \
                 sudo apt install dosemu2 (or set [dos] dosemu in lantern.toml)",
                paths.dosemu.display()
            ),
        ))
    }
}

fn run_tool(cmd: &mut Command, what: &str) -> Result<()> {
    let prog = cmd.get_program().to_string_lossy().into_owned();
    let out = cmd
        .output()
        .map_err(|e| CatalogError::Missing(prog.clone(), e.to_string()))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(CatalogError::Step(format!(
            "{what}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

/// Unpack a zip into `dir` (Info-ZIP `unzip`, which also reads the old PKZIP 1.x
/// methods many door archives use).
pub fn unzip(archive: &Path, dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let out = Command::new("unzip")
        .arg("-o")
        .arg("-qq")
        .arg(archive)
        .arg("-d")
        .arg(dir)
        .output()
        .map_err(|e| CatalogError::Missing("unzip".into(), e.to_string()))?;
    // Status 1 is "finished with warnings" (e.g. the extra bytes at the start of a
    // self-extracting archive): everything was unpacked.
    match out.status.code() {
        Some(0 | 1) => Ok(()),
        _ => Err(CatalogError::Step(format!(
            "unpacking {}: {}",
            archive.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ))),
    }
}

/// Unpack one archive found inside another.
fn unzip_member(archive: &Path, member: &str, dir: &Path, scratch: &Path) -> Result<()> {
    let tmp = scratch.join("member");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    run_tool(
        Command::new("unzip")
            .arg("-o")
            .arg("-qq")
            .arg("-C")
            .arg(archive)
            .arg(member)
            .arg("-d")
            .arg(&tmp),
        &format!("taking {member} out of {}", archive.display()),
    )?;
    let inner = find_file(&tmp, member)?
        .ok_or_else(|| CatalogError::Step(format!("{member} not in {}", archive.display())))?;
    unzip(&inner, dir)
}

fn find_file(dir: &Path, name: &str) -> Result<Option<PathBuf>> {
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        if p.is_dir() {
            if let Some(f) = find_file(&p, name)? {
                return Ok(Some(f));
            }
        } else if p
            .file_name()
            .is_some_and(|f| f.to_string_lossy().eq_ignore_ascii_case(name))
        {
            return Ok(Some(p));
        }
    }
    Ok(None)
}

/// Doors often ship as an archive inside the download: when `dir` has no programs but
/// has archives, unpack those too. Returns what's there afterwards.
fn unzip_nested(dir: &Path, id: &str, log: Log) -> Result<Detection> {
    let detection = detect::detect(dir, id)?;
    if !detection.programs.is_empty() || detection.archives.is_empty() {
        return Ok(detection);
    }
    for inner in &detection.archives {
        log(&format!(
            "Unpacking {}",
            inner
                .file_name()
                .map(|f| f.to_string_lossy())
                .unwrap_or_default()
        ));
        unzip(inner, dir)?;
    }
    Ok(detect::detect(dir, id)?)
}

/// Start a DOS program in `dir` (drive H:) under DOSEMU2's terminal mode on a new
/// pseudo-terminal. `scratch` holds DOSEMU's own files for this run. `years_back` sets
/// DOS's clock back, as the door's `dos_years_back` does when callers play.
pub fn dos_session(
    paths: &Paths,
    dir: &Path,
    program: &str,
    years_back: u16,
    scratch: &Path,
) -> Result<expect::Session> {
    need_dosemu(paths)?;
    let k = scratch.join("k");
    let local = scratch.join("dosemu");
    std::fs::create_dir_all(&k)?;
    std::fs::create_dir_all(&local)?;
    let date = lantern_doors::dos_date(years_back, chrono::Local::now().date_naive())
        .ok_or_else(|| CatalogError::Invalid("dos_years_back goes before 1980".into()))?;
    let date = if date.is_empty() { date } else { date + "\r\n" };
    let batch = format!("@echo off\r\n{date}H:\r\ncd \\\r\n{program}\r\n");
    std::fs::write(k.join("SETUP.BAT"), batch)?;
    let cmd: Vec<String> = vec![
        paths.dosemu.display().to_string(),
        "--Flocal_dir".into(),
        local.display().to_string(),
        "-t".into(),
        "-d".into(),
        dir.display().to_string(),
        "-K".into(),
        k.display().to_string(),
        "-E".into(),
        "SETUP.BAT".into(),
    ];
    expect::spawn_pty(&cmd, scratch, &[("HOME", scratch.display().to_string())])
}

/// Run a DOS program in `dir` (as drive H:) under DOSEMU2 in a pseudo-terminal, following
/// `script`. Setup programs draw on the screen and read the keyboard, which only works
/// in DOSEMU's terminal mode (`-t`), not in the line mode doors use.
pub fn run_dos(
    paths: &Paths,
    dir: &Path,
    program: &str,
    years_back: u16,
    script: &[expect::Step],
    per_step: Duration,
    scratch: &Path,
) -> Result<Vec<u8>> {
    let mut s = dos_session(paths, dir, program, years_back, scratch)?;
    let r = s.driver.run(script, per_step);
    // Let the program finish writing its files and DOS exit.
    s.finish(Duration::from_secs(60));
    r.map(|()| std::mem::take(&mut s.driver.transcript))
}

fn run_shell(
    dir: &Path,
    command: &str,
    script: &[expect::Step],
    per_step: Duration,
    total: Duration,
) -> Result<()> {
    let mut s = expect::spawn_pty(&["sh".into(), "-c".into(), command.into()], dir, &[])?;
    s.driver.run(script, per_step)?;
    match s.finish(total) {
        Some(st) if st.success() => Ok(()),
        Some(st) => Err(CatalogError::Step(format!(
            "`{command}` failed ({st}): {}",
            tail(&s.driver.transcript)
        ))),
        None => Err(CatalogError::Step(format!("`{command}` took too long"))),
    }
}

fn tail(raw: &[u8]) -> String {
    let p = expect::plain(raw);
    let t: Vec<&str> = p.split_whitespace().collect();
    t[t.len().saturating_sub(40)..].join(" ")
}

/// Values for install-time placeholders.
fn vars(paths: &Paths, dir: &Path) -> Vec<(&'static str, String)> {
    vec![
        ("dir", dir.display().to_string()),
        ("bbs", paths.bbs_name.clone()),
        ("sysop", paths.sysop.clone()),
    ]
}

/// Fill `{dir}`, `{bbs}`, `{sysop}` in every string of a door table; launcher
/// placeholders are left alone.
fn fill_table(t: &toml::Table, v: &[(&str, String)]) -> toml::Table {
    fn val(x: &toml::Value, v: &[(&str, String)]) -> toml::Value {
        match x {
            toml::Value::String(s) => toml::Value::String(fill(s, v)),
            toml::Value::Array(a) => toml::Value::Array(a.iter().map(|y| val(y, v)).collect()),
            toml::Value::Table(t) => toml::Value::Table(fill_table(t, v)),
            other => other.clone(),
        }
    }
    t.iter().map(|(k, x)| (k.clone(), val(x, v))).collect()
}

/// A hotkey for `name` that no installed door uses (and isn't Q): `wanted` if free,
/// else letters of the name, else any letter or digit.
pub fn free_key(doors_dir: &Path, wanted: Option<char>, name: &str, except: &str) -> Result<char> {
    let used: Vec<char> = lantern_doors::load_doors(doors_dir)?
        .iter()
        .filter(|d| d.id != except)
        .map(|d| d.key)
        .collect();
    let ok = |c: char| c.is_ascii_alphanumeric() && c != 'Q' && !used.contains(&c);
    let candidates = wanted
        .into_iter()
        .chain(name.chars())
        .chain('A'..='Z')
        .chain('0'..='9')
        .map(|c| c.to_ascii_uppercase());
    for c in candidates {
        if ok(c) {
            return Ok(c);
        }
    }
    Err(CatalogError::Invalid("every menu hotkey is taken".into()))
}

/// Check and write `<doors_dir>/<id>.toml`.
fn write_config(paths: &Paths, id: &str, table: &toml::Table) -> Result<(PathBuf, DoorConfig)> {
    let text = toml::to_string(table).map_err(|e| CatalogError::Invalid(e.to_string()))?;
    let path = paths.doors_dir.join(format!("{id}.toml"));
    let door = DoorConfig::parse(id, &path, &text)?;
    std::fs::create_dir_all(&paths.doors_dir)?;
    let header = format!(
        "# Door \"{}\", written by `lantern-server door`. Edit freely; reinstalling replaces it.\n",
        door.name
    );
    std::fs::write(&path, header + &text)?;
    match_owner(&path, &paths.doors_dir);
    Ok((path, door))
}

/// Give `path` the owner of `like` (when installing with sudo, so the unprivileged
/// `lantern` user can use what root unpacked).
fn match_owner(path: &Path, like: &Path) {
    if nix::unistd::geteuid().is_root() {
        let _ = Command::new("chown")
            .arg("-R")
            .arg(format!("--reference={}", like.display()))
            .arg(path)
            .status();
    }
}

struct Stage {
    id: String,
    tmp: PathBuf,
    dir: PathBuf,
    scratch: PathBuf,
}

impl Stage {
    fn new(paths: &Paths, id: &str, force: bool) -> Result<Stage> {
        if !valid_id(id) {
            return Err(CatalogError::Invalid(format!(
                "bad door id {id:?}: use lower-case letters, digits and dashes"
            )));
        }
        let dir = paths.games_dir.join(id);
        let config = paths.doors_dir.join(format!("{id}.toml"));
        if !force && (dir.exists() || config.exists()) {
            return Err(CatalogError::Invalid(format!(
                "{id} is already installed ({}); use --force to reinstall from scratch",
                dir.display()
            )));
        }
        let tmp = paths.games_dir.join(format!(".{id}.new"));
        let scratch = paths.work_dir.join(format!("install-{id}"));
        for d in [&tmp, &scratch] {
            let _ = std::fs::remove_dir_all(d);
            std::fs::create_dir_all(d)?;
        }
        Ok(Stage {
            id: id.to_owned(),
            tmp,
            dir,
            scratch,
        })
    }

    /// Move the staged door into place; returns the final directory.
    fn commit(self, paths: &Paths) -> Result<PathBuf> {
        if self.dir.exists() {
            let old = paths.games_dir.join(format!(".{}.old", self.id));
            let _ = std::fs::remove_dir_all(&old);
            std::fs::rename(&self.dir, &old)?;
            std::fs::rename(&self.tmp, &self.dir)?;
            let _ = std::fs::remove_dir_all(&old);
        } else {
            std::fs::rename(&self.tmp, &self.dir)?;
        }
        let _ = std::fs::remove_dir_all(&self.scratch);
        if let Some(parent) = paths.games_dir.parent() {
            match_owner(&self.dir, parent);
        }
        Ok(self.dir.clone())
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.tmp);
    }
}

/// Options for [`install_recipe`].
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Build to install ("dos", "linux", a build id); default: the most native one.
    pub build: Option<String>,
    /// Menu hotkey; default: the recipe's, or a free one.
    pub key: Option<char>,
    /// Replace an installed copy.
    pub force: bool,
}

/// Install a door from its recipe, answering every setup question itself.
pub fn install_recipe(
    paths: &Paths,
    recipe: &Recipe,
    opts: &Options,
    log: Log,
) -> Result<Installed> {
    let build = recipe.choose(opts.build.as_deref())?;
    if build.platform == Platform::Dos {
        need_dosemu(paths)?;
    }
    log(&format!(
        "Installing {} ({} build{})",
        recipe.title,
        build.platform.label(),
        build
            .version
            .as_deref()
            .map(|v| format!(", version {v}"))
            .unwrap_or_default()
    ));
    let stage = Stage::new(paths, &recipe.id, opts.force)?;
    let files = download_all(paths, build, log)?;
    run_steps(paths, build, &stage, &files, log)?;

    // The config points at the final directory, not the staging one.
    let v = vars(paths, &stage.dir);
    let mut table = fill_table(&build.door, &v);
    if matches!(build.platform, Platform::Dos) || !table.contains_key("working_dir") {
        table.insert(
            "working_dir".into(),
            toml::Value::String(stage.dir.display().to_string()),
        );
    }
    let name = table
        .get("name")
        .and_then(|n| n.as_str())
        .unwrap_or(&recipe.title)
        .to_owned();
    let wanted = opts.key.or_else(|| {
        table
            .get("key")
            .and_then(|k| k.as_str())
            .and_then(|k| k.chars().next())
    });
    let key = free_key(&paths.doors_dir, wanted, &name, &recipe.id)?;
    table.insert("key".into(), toml::Value::String(key.to_string()));
    // Validate before moving anything into place.
    let text = toml::to_string(&table).map_err(|e| CatalogError::Invalid(e.to_string()))?;
    DoorConfig::parse(&recipe.id, Path::new("(new config)"), &text)?;
    let id = stage.id.clone();
    let dir = stage.commit(paths)?;
    let (config, door) = write_config(paths, &id, &table)?;
    log(&format!(
        "Installed {} as menu key {key}: {}",
        door.name,
        config.display()
    ));
    Ok(Installed {
        id,
        dir,
        config,
        door,
    })
}

fn download_all(paths: &Paths, build: &Build, log: Log) -> Result<Vec<(String, PathBuf)>> {
    let mut out = Vec::new();
    for d in &build.downloads {
        log(&format!("Downloading {} ...", d.name));
        let p = fetch::fetch_pinned(&paths.cache_dir, &d.name, &d.sha256, &d.urls)?;
        out.push((d.name.clone(), p));
    }
    Ok(out)
}

fn run_steps(
    paths: &Paths,
    build: &Build,
    stage: &Stage,
    files: &[(String, PathBuf)],
    log: Log,
) -> Result<()> {
    let base = vars(paths, &stage.tmp);
    // Setup programs see the same (possibly turned back) DOS clock as callers will.
    let years_back = build
        .door
        .get("dos_years_back")
        .and_then(toml::Value::as_integer)
        .and_then(|y| u16::try_from(y).ok())
        .unwrap_or(0);
    let file = |name: &str| {
        files
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, p)| p.clone())
            .ok_or_else(|| {
                CatalogError::Invalid(format!("step uses {name}, which isn't downloaded"))
            })
    };
    for step in &build.steps {
        match step {
            Step::Unzip {
                file: f,
                member,
                nested,
            } => {
                let archive = file(f)?;
                match member {
                    Some(m) => {
                        log(&format!("Unpacking {m} from {f}"));
                        unzip_member(&archive, m, &stage.tmp, &stage.scratch)?;
                    }
                    None => {
                        log(&format!("Unpacking {f}"));
                        unzip(&archive, &stage.tmp)?;
                    }
                }
                if *nested {
                    unzip_nested(&stage.tmp, &stage.id, log)?;
                }
            }
            Step::Git { repo, commit, into } => {
                let dest = stage.tmp.join(into);
                log(&format!(
                    "Fetching {repo} at {}",
                    &commit[..commit.len().min(12)]
                ));
                run_tool(
                    Command::new("git")
                        .arg("clone")
                        .arg("--quiet")
                        .arg(repo)
                        .arg(&dest),
                    "git clone",
                )?;
                run_tool(
                    Command::new("git")
                        .arg("-C")
                        .arg(&dest)
                        .args(["-c", "advice.detachedHead=false", "checkout", "--quiet"])
                        .arg(commit),
                    "git checkout",
                )?;
            }
            Step::Dos {
                run,
                script,
                per_node,
                timeout_secs,
                creates,
            } => {
                for node in nodes_for(*per_node, paths.nodes) {
                    let mut v = base.clone();
                    if let Some(n) = node {
                        v.push(("node", n.to_string()));
                        log(&format!("Setting up node {n}: {run}"));
                    } else {
                        log(&format!("Running {run} (DOS)"));
                    }
                    let script: Vec<_> = script.iter().map(|s| s.fill(&v)).collect();
                    run_dos(
                        paths,
                        &stage.tmp,
                        &fill(run, &v),
                        years_back,
                        &script,
                        Duration::from_secs(*timeout_secs),
                        &stage.scratch,
                    )
                    .map_err(|e| CatalogError::Step(format!("setting up with {run}: {e}")))?;
                    check_creates(&stage.tmp, run, creates, &v)?;
                }
            }
            Step::Shell {
                run,
                script,
                per_node,
                timeout_secs,
                creates,
            } => {
                for node in nodes_for(*per_node, paths.nodes) {
                    let mut v = base.clone();
                    if let Some(n) = node {
                        v.push(("node", n.to_string()));
                    }
                    let cmd = fill(run, &v);
                    log(&format!("Running {cmd}"));
                    let script: Vec<_> = script.iter().map(|s| s.fill(&v)).collect();
                    let t = Duration::from_secs(*timeout_secs);
                    run_shell(&stage.tmp, &cmd, &script, t, t)
                        .map_err(|e| CatalogError::Step(format!("setting up with {cmd}: {e}")))?;
                    check_creates(&stage.tmp, run, creates, &v)?;
                }
            }
        }
    }
    Ok(())
}

/// A step's `creates` list: each file must now exist in the door directory.
fn check_creates(dir: &Path, run: &str, creates: &[String], v: &[(&str, String)]) -> Result<()> {
    for f in creates {
        let name = fill(f, v);
        // A path ("src/sre") must be exactly there; a bare name ("LORD.DAT") may be
        // anywhere in the door, in any case (DOS programs pick their own).
        let found = if name.contains('/') {
            dir.join(&name).exists()
        } else {
            find_file(dir, &name)?.is_some()
        };
        if !found {
            return Err(CatalogError::Step(format!(
                "{run} finished but didn't create {name}"
            )));
        }
    }
    Ok(())
}

fn nodes_for(per_node: bool, nodes: u16) -> Vec<Option<u16>> {
    if per_node {
        (1..=nodes.max(1)).map(Some).collect()
    } else {
        vec![None]
    }
}

/// An archive unpacked for a manual install, waiting for the sysop's choices.
pub struct Prepared {
    stage: Stage,
    pub archive: PathBuf,
    pub sha256: String,
    pub detection: Detection,
}

impl Prepared {
    pub fn id(&self) -> &str {
        &self.stage.id
    }
    /// Where the door will live once installed.
    pub fn final_dir(&self) -> &Path {
        &self.stage.dir
    }
    /// Where it is unpacked now.
    pub fn staged_dir(&self) -> &Path {
        &self.stage.tmp
    }
}

/// Fetch (if a URL) and unpack an archive for a manual install. An archive that holds
/// only other archives (common for doors) has those unpacked too.
pub fn prepare(
    paths: &Paths,
    source: &str,
    pinned: Option<(&str, &str, &[String])>,
    id: &str,
    force: bool,
    log: Log,
) -> Result<Prepared> {
    let stage = Stage::new(paths, id, force)?;
    let (archive, sha256) = match pinned {
        Some((name, sum, urls)) => {
            log(&format!("Downloading {name} ..."));
            let p = fetch::fetch_pinned(&paths.cache_dir, name, sum, urls)?;
            (p, sum.to_owned())
        }
        None => {
            if source.contains("://") {
                log(&format!("Downloading {source} ..."));
            }
            fetch::fetch_any(&paths.cache_dir, source)?
        }
    };
    log(&format!("Unpacking {}", archive.display()));
    unzip(&archive, &stage.tmp)?;
    let detection = unzip_nested(&stage.tmp, id, log)?;
    Ok(Prepared {
        stage,
        archive,
        sha256,
        detection,
    })
}

/// The sysop's answers for a manual install.
#[derive(Debug, Clone)]
pub struct Choices {
    pub name: String,
    pub description: String,
    pub key: Option<char>,
    pub kind: DoorKind,
    /// Native: program and arguments (relative programs are under the door directory).
    /// DOS: batch lines run in the door directory.
    pub command: Vec<String>,
    pub drop_files: Vec<String>,
    pub multi_node: bool,
}

/// Defaults for a manual install from what's in the archive.
pub fn suggest(p: &Prepared, name: &str) -> Option<Choices> {
    let platform = p.detection.platform()?;
    let prog = p.detection.best(platform)?;
    let (kind, command) = match platform {
        Platform::Linux => (
            DoorKind::Native,
            vec![
                p.final_dir().join(&prog.path).display().to_string(),
                "{dropfile}".into(),
            ],
        ),
        _ => {
            let dos_path = prog.path.replace('/', "\\");
            let line = if dos_path.to_ascii_lowercase().ends_with(".bat") {
                format!("CALL {dos_path} {{node}}")
            } else {
                format!("{dos_path} {{drop_dir}}DOOR.SYS")
            };
            (DoorKind::Dos, vec![line])
        }
    };
    Some(Choices {
        name: name.to_owned(),
        description: String::new(),
        key: None,
        kind,
        command,
        drop_files: vec!["door.sys".into()],
        multi_node: false,
    })
}

/// Finish a manual install with the sysop's choices.
pub fn finish(paths: &Paths, p: Prepared, c: &Choices, log: Log) -> Result<Installed> {
    if c.kind == DoorKind::Dos {
        need_dosemu(paths)?;
    }
    let id = p.stage.id.clone();
    let key = free_key(&paths.doors_dir, c.key, &c.name, &id)?;
    let mut t = toml::Table::new();
    t.insert("name".into(), c.name.clone().into());
    t.insert("key".into(), key.to_string().into());
    if !c.description.is_empty() {
        t.insert("description".into(), c.description.clone().into());
    }
    t.insert(
        "kind".into(),
        match c.kind {
            DoorKind::Dos => "dos",
            DoorKind::Native => "native",
        }
        .into(),
    );
    t.insert(
        "command".into(),
        toml::Value::Array(c.command.iter().map(|s| s.clone().into()).collect()),
    );
    t.insert(
        "working_dir".into(),
        p.final_dir().display().to_string().into(),
    );
    t.insert(
        "drop_files".into(),
        toml::Value::Array(c.drop_files.iter().map(|s| s.clone().into()).collect()),
    );
    t.insert("multi_node".into(), c.multi_node.into());
    let text = toml::to_string(&t).map_err(|e| CatalogError::Invalid(e.to_string()))?;
    DoorConfig::parse(&id, Path::new("(new config)"), &text)?;
    let dir = p.stage.commit(paths)?;
    let (config, door) = write_config(paths, &id, &t)?;
    log(&format!(
        "Installed {} as menu key {key}: {}",
        door.name,
        config.display()
    ));
    Ok(Installed {
        id,
        dir,
        config,
        door,
    })
}

/// Download registration keys or key generators a catalog entry lists into
/// `<door dir>/KEYS/`. Returns where each went.
pub fn fetch_keys(
    paths: &Paths,
    entry: &crate::catalog::Entry,
    dir: &Path,
    log: Log,
) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for k in &entry.keys {
        let (Some(sum), Some(name)) = (
            k.sha256.as_deref(),
            k.urls.first().and_then(|u| u.rsplit('/').next()),
        ) else {
            continue;
        };
        log(&format!("Downloading {} ...", k.title));
        let archive = fetch::fetch_pinned(&paths.cache_dir, name, sum, &k.urls)?;
        let dest = dir
            .join("KEYS")
            .join(id_from(name.trim_end_matches(".zip")));
        unzip(&archive, &dest)?;
        if let Some(parent) = paths.games_dir.parent() {
            match_owner(&dest, parent);
        }
        out.push(dest);
    }
    Ok(out)
}

/// Remove an installed door: its config and its files.
pub fn remove(paths: &Paths, id: &str) -> Result<bool> {
    if !valid_id(id) {
        return Err(CatalogError::Invalid(format!("bad door id {id:?}")));
    }
    let mut any = false;
    let config = paths.doors_dir.join(format!("{id}.toml"));
    if config.exists() {
        std::fs::remove_file(&config)?;
        any = true;
    }
    let dir = paths.games_dir.join(id);
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
        any = true;
    }
    Ok(any)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(root: &Path) -> Paths {
        Paths {
            doors_dir: root.join("etc/doors"),
            games_dir: root.join("data/doors"),
            cache_dir: root.join("data/cache"),
            work_dir: root.join("run"),
            assets: root.join("assets"),
            dosemu: root.join("no-dosemu"),
            nodes: 2,
            bbs_name: "Test BBS".into(),
            sysop: "Sysop".into(),
        }
    }

    #[test]
    fn ids_and_keys() {
        assert_eq!(
            id_from("Legend of the Red Dragon!"),
            "legend-of-the-red-dragon"
        );
        assert!(valid_id("lord"));
        assert!(!valid_id("../x"));
        assert!(!valid_id("Lord"));
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path());
        std::fs::create_dir_all(&p.doors_dir).unwrap();
        std::fs::write(
            p.doors_dir.join("a.toml"),
            "name = \"A\"\nkey = \"L\"\ncommand = [\"/bin/true\"]\n",
        )
        .unwrap();
        assert_eq!(
            free_key(&p.doors_dir, Some('L'), "Lord", "lord").unwrap(),
            'O'
        );
        assert_eq!(free_key(&p.doors_dir, Some('L'), "Lord", "a").unwrap(), 'L');
        assert_eq!(
            free_key(&p.doors_dir, Some('Q'), "Quest", "x").unwrap(),
            'U'
        );
    }

    fn zip_dir(src: &Path, out: &Path) {
        let st = Command::new("zip")
            .arg("-qr")
            .arg(out)
            .arg(".")
            .current_dir(src)
            .status()
            .unwrap();
        assert!(st.success());
    }

    #[test]
    fn manual_install_of_a_native_door() {
        if Command::new("zip").arg("-v").output().is_err() {
            eprintln!("zip not installed; skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path());
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("hello.sh"), "#!/bin/sh\necho hello\n").unwrap();
        std::fs::write(src.join("README"), "read me").unwrap();
        let archive = dir.path().join("hello.zip");
        zip_dir(&src, &archive);

        let mut log = |_: &str| {};
        let prep = prepare(
            &p,
            archive.to_str().unwrap(),
            None,
            "hello",
            false,
            &mut log,
        )
        .unwrap();
        assert_eq!(prep.detection.platform(), Some(Platform::Linux));
        let c = suggest(&prep, "Hello").unwrap();
        assert_eq!(c.kind, DoorKind::Native);
        assert!(
            c.command[0].ends_with("/data/doors/hello/hello.sh"),
            "{:?}",
            c.command
        );
        let done = finish(&p, prep, &c, &mut log).unwrap();
        assert!(done.dir.join("hello.sh").exists());
        assert_eq!(done.door.key, 'H');
        assert!(!p.games_dir.join(".hello.new").exists());
        let loaded = lantern_doors::load_doors(&p.doors_dir).unwrap();
        assert_eq!(loaded[0].name, "Hello");

        // Installing again needs --force; with it the door is replaced.
        assert!(prepare(
            &p,
            archive.to_str().unwrap(),
            None,
            "hello",
            false,
            &mut log
        )
        .is_err());
        let prep = prepare(&p, archive.to_str().unwrap(), None, "hello", true, &mut log).unwrap();
        finish(&p, prep, &c, &mut log).unwrap();
        assert!(remove(&p, "hello").unwrap());
        assert!(!p.games_dir.join("hello").exists());
    }

    #[test]
    fn dos_doors_need_dosemu() {
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path());
        let e = need_dosemu(&p).unwrap_err();
        assert!(e.to_string().contains("DOSEMU2"));
    }
}
