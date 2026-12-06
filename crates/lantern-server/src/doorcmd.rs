//! `lantern-server door ...`: browse the door catalog, install doors (from a recipe, from
//! the catalog, or from any .zip the sysop has), check they work, and remove them.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context};
use clap::Subcommand;
use lantern_catalog::catalog::{Catalog, Entry, Filter, Platform};
use lantern_catalog::install::{self, Installed};
use lantern_catalog::recipe::{Recipe, Status};
use lantern_catalog::triage::{Finding, Verdict};
use lantern_catalog::{expect, record as rec, triage as tri, verify, Paths};
use lantern_doors::DoorKind;

use crate::config::Config;

#[derive(Subcommand)]
pub enum DoorCommand {
    /// Browse the door catalog (hundreds of classic doors), optionally searching.
    Browse {
        /// Words to search for in titles, authors and descriptions.
        query: Vec<String>,
        /// Only doors with a native Linux version.
        #[arg(long)]
        linux: bool,
        /// Only DOS doors.
        #[arg(long)]
        dos: bool,
        /// Only doors that install and set themselves up with no questions.
        #[arg(long)]
        auto: bool,
        /// Only doors with a published registration key or key generator.
        #[arg(long)]
        keys: bool,
        /// Include doors Lantern can't run (Windows, OS/2) or that have no download.
        #[arg(long)]
        all: bool,
    },
    /// Everything the catalog knows about one door.
    Info { id: String },
    /// Install a door from the catalog: download, unpack, set up, add to the doors menu,
    /// and check it works. Linux versions are preferred over DOS ones.
    Install {
        id: String,
        /// Which build to install when there's a choice: "linux", "source" or "dos".
        #[arg(long)]
        build: Option<String>,
        /// Doors menu hotkey.
        #[arg(long)]
        key: Option<char>,
        /// Reinstall over an installed copy (its saved games are lost).
        #[arg(long)]
        force: bool,
        /// Don't ask anything; take the suggested answers.
        #[arg(long, short)]
        yes: bool,
        /// Skip the check that the door runs.
        #[arg(long)]
        no_verify: bool,
        /// Allow a native Linux program from this download to run on the host (DOS doors
        /// run inside DOSEMU2; Linux ones run directly as the lantern user).
        #[arg(long)]
        trust_native: bool,
        /// Install with this recipe file instead of the built-in one (for testing a
        /// recipe from `door record`).
        #[arg(long)]
        recipe: Option<PathBuf>,
    },
    /// Install a door from a .zip file or URL you have (not in the catalog).
    Add {
        /// Path or http(s) URL of the door's .zip.
        source: String,
        /// Short name for the door (default: from the file name).
        #[arg(long)]
        id: Option<String>,
        /// Name on the doors menu.
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        key: Option<char>,
        /// Run under DOSEMU2 (default: detected from the archive).
        #[arg(long, conflicts_with = "native")]
        dos: bool,
        /// Run as a Linux program (default: detected from the archive).
        #[arg(long)]
        native: bool,
        /// Command: a batch line for DOS doors (e.g. "GAME.EXE {drop_dir}DOOR.SYS"), or a
        /// program for Linux doors. Repeat for several lines/arguments.
        #[arg(long)]
        command: Vec<String>,
        /// Drop file(s) the door reads: door.sys, dorinfo, chain.txt.
        #[arg(long = "drop-file")]
        drop_files: Vec<String>,
        /// Several callers may play at once (the door handles sharing itself).
        #[arg(long)]
        multi_node: bool,
        #[arg(long)]
        force: bool,
        #[arg(long, short)]
        yes: bool,
        #[arg(long)]
        no_verify: bool,
        /// Allow a native Linux program from this download to run on the host (DOS doors
        /// run inside DOSEMU2; Linux ones run directly as the lantern user).
        #[arg(long)]
        trust_native: bool,
    },
    /// Installed doors.
    List,
    /// Check installed doors work: start each as a caller would, play a short script,
    /// hang up, and make sure it stops. All doors if none named.
    Verify {
        ids: Vec<String>,
        /// Save what each door sent to DIR/<id>.ans.
        #[arg(long)]
        transcripts: Option<PathBuf>,
    },
    /// Open DOS in a door's directory (drive H:) on this terminal, to run its setup,
    /// editor or key generator by hand.
    Dos {
        id: String,
        /// Program to run (default: a DOS prompt).
        program: Option<String>,
    },
    /// Remove an installed door and its files.
    Remove { id: String },
    /// Try catalog doors without a recipe in scratch boards (never this board) and sort
    /// them: works as-is, needs its setup program, doesn't answer, broken.
    Triage {
        /// Doors to try (default: every runnable catalog door without a recipe).
        ids: Vec<String>,
        /// Try at most this many.
        #[arg(long)]
        limit: Option<usize>,
        /// How many doors to try at once.
        #[arg(long, default_value_t = 4)]
        jobs: usize,
        /// Only part K of N (e.g. 2/6), for splitting the catalog across machines.
        #[arg(long)]
        shard: Option<String>,
        /// Where to write the report (default <data_dir>/triage.toml; merged with
        /// earlier runs).
        #[arg(long)]
        report: Option<PathBuf>,
        /// Save what each door sent to DIR/<id>.ans.
        #[arg(long)]
        transcripts: Option<PathBuf>,
        /// Also try native Linux programs (they run on this machine, not in DOSEMU2).
        #[arg(long)]
        trust_native: bool,
        /// Include doors that already have a recipe.
        #[arg(long)]
        all: bool,
    },
    /// Run a door's setup program on this terminal while recording it, then write a
    /// recipe that repeats it, so the door installs with no questions from then on.
    Record {
        /// An installed DOS door (`door install` or `door add` it first).
        id: String,
        /// The setup program, as you'd type it in DOS (e.g. INSTALL, LORDCFG).
        program: String,
        /// Where to write the recipe (default: the recipes folder, or ./<id>.toml).
        #[arg(long)]
        out: Option<PathBuf>,
        /// The program must run once per node; edit {node} into the recipe after.
        #[arg(long)]
        per_node: bool,
    },
}

fn catalog_paths(config: &Config) -> Paths {
    let data = &config.paths.data_dir;
    Paths {
        doors_dir: config.resolve(&config.paths.doors_dir),
        games_dir: data.join("doors"),
        cache_dir: data.join("cache").join("doors"),
        work_dir: config.resolve(&config.paths.run_dir).join("door-tools"),
        assets: config.paths.assets_dir.join("doors"),
        dosemu: config.resolve(&config.dos.dosemu),
        nodes: config.nodes.max,
        bbs_name: config.bbs.name.clone(),
        sysop: config.bbs.sysop.clone(),
    }
}

fn load_catalog(paths: &Paths) -> anyhow::Result<Catalog> {
    let path = paths.assets.join("catalog.toml");
    Catalog::load(&path).with_context(|| format!("loading the door catalog ({})", path.display()))
}

fn recipes_dir(paths: &Paths) -> PathBuf {
    paths.assets.join("recipes")
}

fn say(s: &str) {
    println!("{s}");
}

/// Ask a question on the terminal; Enter takes the default. Without a terminal (or with
/// --yes) the default is taken.
fn ask(yes: bool, q: &str, default: &str) -> anyhow::Result<String> {
    if yes || !std::io::stdin().is_terminal() {
        return Ok(default.to_owned());
    }
    if default.is_empty() {
        print!("{q}: ");
    } else {
        print!("{q} [{default}]: ");
    }
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    let line = line.trim();
    Ok(if line.is_empty() {
        default.to_owned()
    } else {
        line.to_owned()
    })
}

fn confirm(yes: bool, q: &str) -> anyhow::Result<bool> {
    Ok(ask(yes, &format!("{q} (y/n)"), "y")?
        .to_ascii_lowercase()
        .starts_with('y'))
}

/// If the sysop presses Ctrl-C (or the terminal goes away) mid-install, stop any DOS setup
/// program still running: each has its own session, so it wouldn't get the signal itself.
///
/// The handlers live on their own thread and runtime, and are in place before this
/// returns: installs block the calling thread, so a task spawned here might not run in
/// time.
fn stop_children_on_signal() {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            let _ = ready_tx.send(());
            return;
        };
        rt.block_on(async move {
            use tokio::signal::unix::{signal, SignalKind};
            let (Ok(mut int), Ok(mut term), Ok(mut hup)) = (
                signal(SignalKind::interrupt()),
                signal(SignalKind::terminate()),
                signal(SignalKind::hangup()),
            ) else {
                let _ = ready_tx.send(());
                return;
            };
            let _ = ready_tx.send(());
            tokio::select! {
                _ = int.recv() => {}
                _ = term.recv() => {}
                _ = hup.recv() => {}
            }
            lantern_catalog::expect::stop_all();
            eprintln!("\nStopped; nothing was installed.");
            std::process::exit(130);
        });
    });
    let _ = ready_rx.recv_timeout(Duration::from_secs(5));
}

/// Commands that change the board.
fn changes_board(cmd: &DoorCommand) -> bool {
    matches!(
        cmd,
        DoorCommand::Install { .. }
            | DoorCommand::Add { .. }
            | DoorCommand::Dos { .. }
            | DoorCommand::Record { .. }
            | DoorCommand::Remove { .. }
    )
}

pub async fn run(config: Config, cmd: DoorCommand) -> anyhow::Result<()> {
    stop_children_on_signal();
    if changes_board(&cmd) && nix::unistd::geteuid().is_root() {
        eprintln!(
            "Tip: run door commands as the lantern user (sudo -u lantern lantern-server door ...) \
             so downloads and setup programs don't run as root. Continuing; files will be given \
             to the board's owner."
        );
    }
    let paths = catalog_paths(&config);
    let port_wait = Duration::from_secs(config.dos.port_wait_secs.max(5));
    match cmd {
        DoorCommand::Browse {
            query,
            linux,
            dos,
            auto,
            keys,
            all,
        } => browse(&paths, &query.join(" "), linux, dos, auto, keys, all),
        DoorCommand::Info { id } => info(&paths, &id),
        DoorCommand::Install {
            id,
            build,
            key,
            force,
            yes,
            no_verify,
            trust_native,
            recipe,
        } => {
            let from_file = recipe.is_some();
            let done = install_door(
                &paths,
                &id,
                build,
                key,
                force,
                yes,
                trust_native,
                recipe.as_deref(),
            )?;
            if !no_verify {
                let recipe = from_file || Recipe::find(&recipes_dir(&paths), &done.id)?.is_some();
                check_new(&paths, &done, recipe, port_wait).await?;
            }
            Ok(())
        }
        DoorCommand::Add {
            source,
            id,
            name,
            key,
            dos,
            native,
            command,
            drop_files,
            multi_node,
            force,
            yes,
            no_verify,
            trust_native,
        } => {
            let kind = if dos {
                Some(DoorKind::Dos)
            } else if native {
                Some(DoorKind::Native)
            } else {
                None
            };
            let given = Given {
                name,
                description: None,
                key,
                kind,
                command,
                drop_files,
                multi_node,
                trust_native,
            };
            let done = add(&paths, &source, None, id, given, force, yes)?;
            if !no_verify {
                check_new(&paths, &done, false, port_wait).await?;
            }
            Ok(())
        }
        DoorCommand::List => list(&paths),
        DoorCommand::Verify { ids, transcripts } => {
            let ids: Vec<String> = if ids.is_empty() {
                lantern_doors::load_doors(&paths.doors_dir)?
                    .into_iter()
                    .map(|d| d.id)
                    .collect()
            } else {
                ids.iter().map(|i| resolve_installed(&paths, i)).collect()
            };
            if ids.is_empty() {
                say("No doors installed.");
                return Ok(());
            }
            check(&paths, &ids, transcripts.as_deref(), port_wait).await
        }
        DoorCommand::Dos { id, program } => {
            dos_shell(&paths, &resolve_installed(&paths, &id), program)
        }
        DoorCommand::Triage {
            ids,
            limit,
            jobs,
            shard,
            report,
            transcripts,
            trust_native,
            all,
        } => {
            let opts = TriageArgs {
                ids,
                limit,
                jobs,
                shard,
                report,
                transcripts,
                trust_native,
                all,
            };
            triage(&config, &paths, opts, port_wait).await
        }
        DoorCommand::Record {
            id,
            program,
            out,
            per_node,
        } => record(
            &paths,
            &resolve_installed(&paths, &id),
            &program,
            out,
            per_node,
        ),
        DoorCommand::Remove { id } => {
            let id = resolve_installed(&paths, &id);
            if install::remove(&paths, &id)? {
                say(&format!("Removed {id}."));
            } else {
                say(&format!("{id} isn't installed."));
            }
            Ok(())
        }
    }
}

/// A recipe alias ("lord") names the same door as its id.
fn resolve_installed(paths: &Paths, id: &str) -> String {
    match Recipe::find(&recipes_dir(paths), id) {
        Ok(Some(r)) => r.id,
        _ => id.to_ascii_lowercase(),
    }
}

fn browse(
    paths: &Paths,
    query: &str,
    linux: bool,
    dos: bool,
    auto: bool,
    keys: bool,
    all: bool,
) -> anyhow::Result<()> {
    let cat = load_catalog(paths)?;
    let filter = Filter {
        platform: if linux {
            Some(Platform::Linux)
        } else if dos {
            Some(Platform::Dos)
        } else {
            None
        },
        recipes_only: auto,
        runnable_only: !all,
        keys_only: keys,
    };
    let found = cat.search(query, &filter);
    let triaged = triage_results(paths);
    println!(
        "{:<30} {:<36} {:>4}  {:<16} NOTES",
        "ID", "TITLE", "YEAR", "PLATFORMS"
    );
    for d in &found {
        let mut notes = Vec::new();
        // A recipe replaces whatever triage found.
        if let Some(f) = triaged.get(&d.id).filter(|_| d.recipe.is_none()) {
            notes.push(match f.verdict {
                Verdict::Works => "works",
                Verdict::NeedsSetup => "setup",
                Verdict::NoAnswer => "no-answer",
                Verdict::Broken => "broken",
                Verdict::Skipped => "",
            });
        }
        if d.recipe.is_some() {
            notes.push("auto");
        }
        if d.free_key || !d.keys.is_empty() {
            notes.push("key");
        }
        println!(
            "{:<30} {:<36} {:>4}  {:<16} {}",
            trunc(&d.id, 30),
            trunc(&d.title, 36),
            d.year.map(|y| y.to_string()).unwrap_or_default(),
            trunc(&d.platform_labels(), 16),
            notes.join(" ")
        );
    }
    println!(
        "\n{} of {} doors. \"auto\": installs with no questions. \"key\": a registration key or key \
         generator is available. \"works\"/\"setup\"/\"no-answer\": what `door triage` found.\nMore: lantern-server door info <ID>    Install: sudo -u lantern lantern-server door install <ID>",
        found.len(),
        cat.doors.len()
    );
    Ok(())
}

fn trunc(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_owned()
    } else {
        let mut t: String = s.chars().take(n - 1).collect();
        t.push('…');
        t
    }
}

fn info(paths: &Paths, id: &str) -> anyhow::Result<()> {
    let cat = load_catalog(paths)?;
    let recipe = Recipe::find(&recipes_dir(paths), id)?;
    let key = recipe.as_ref().map(|r| r.id.as_str()).unwrap_or(id);
    let entry = cat.get(key);
    if entry.is_none() && recipe.is_none() {
        bail!("no door {id:?} in the catalog; try: lantern-server door browse {id}");
    }
    if let Some(e) = entry {
        say(&e.title);
        let mut by = Vec::new();
        if let Some(a) = &e.author {
            by.push(a.clone());
        }
        if let Some(y) = e.year {
            by.push(y.to_string());
        }
        if let Some(v) = &e.version {
            by.push(format!("version {v}"));
        }
        if !by.is_empty() {
            say(&format!("  {}", by.join(", ")));
        }
        if let Some(s) = &e.summary {
            say(&format!("\n  {}", wrap(s, 76, "  ")));
        }
        say(&format!("\n  Platforms:  {}", e.platform_labels()));
        for f in &e.files {
            say(&format!(
                "  Download:   {} ({} KB){}",
                f.name,
                f.size.unwrap_or(0) / 1024,
                if f.programs.is_empty() {
                    String::new()
                } else {
                    format!(", programs: {}", f.programs.join(" "))
                }
            ));
        }
        if !e.registration().is_empty() {
            say(&format!("  Registration: {}", e.registration()));
            for k in &e.keys {
                say(&format!("    - {}", k.title));
            }
        }
        if let Some(p) = &e.page {
            say(&format!("  More:       {p}"));
        }
    }
    if let Some(f) = triage_results(paths).get(key).filter(|_| recipe.is_none()) {
        say(&format!(
            "\n  Triage:     {} ({})",
            f.verdict.label(),
            f.detail
        ));
    }
    if let Some(r) = &recipe {
        say("\n  Installs with no questions. Builds, most native first:");
        for b in r.ranked() {
            say(&format!(
                "    {:<8} {}{}",
                b.id,
                b.version
                    .as_deref()
                    .map(|v| format!("{v}: "))
                    .unwrap_or_default(),
                b.note.as_deref().unwrap_or(b.platform.label())
            ));
        }
        if r.status == Status::Sold {
            if let Some(u) = &r.register_url {
                say(&format!("  Still sold; register at {u}"));
            }
        }
    }
    say(&format!(
        "\n  Install: sudo -u lantern lantern-server door install {}",
        recipe.as_ref().map(|r| r.id.as_str()).unwrap_or(key)
    ));
    Ok(())
}

fn wrap(s: &str, width: usize, indent: &str) -> String {
    let mut out = String::new();
    let mut line = 0;
    for w in s.split_whitespace() {
        if line > 0 && line + w.len() + 1 > width {
            out.push('\n');
            out.push_str(indent);
            line = 0;
        } else if line > 0 {
            out.push(' ');
            line += 1;
        }
        out.push_str(w);
        line += w.len();
    }
    out
}

/// Answers given on the command line for a manual install.
struct Given {
    name: Option<String>,
    description: Option<String>,
    key: Option<char>,
    kind: Option<DoorKind>,
    command: Vec<String>,
    drop_files: Vec<String>,
    multi_node: bool,
    /// The sysop said a native program from this source may run on the host.
    trust_native: bool,
}

#[allow(clippy::too_many_arguments)]
fn install_door(
    paths: &Paths,
    id: &str,
    build: Option<String>,
    key: Option<char>,
    force: bool,
    yes: bool,
    trust_native: bool,
    recipe_file: Option<&Path>,
) -> anyhow::Result<Installed> {
    let mut log = |s: &str| say(s);
    let cat = load_catalog(paths).ok();
    let recipe = match recipe_file {
        Some(f) => Some(Recipe::load(f)?),
        None => Recipe::find(&recipes_dir(paths), id)?,
    };
    if let Some(r) = recipe {
        let chosen = r.choose(build.as_deref())?;
        let others: Vec<&str> = r
            .ranked()
            .iter()
            .filter(|b| b.id != chosen.id)
            .map(|b| b.id.as_str())
            .collect();
        if !others.is_empty() {
            say(&format!(
                "Using the {} build (also available: {}; choose with --build).",
                chosen.id,
                others.join(", ")
            ));
        }
        let opts = install::Options {
            build: Some(chosen.id.clone()),
            key,
            force,
        };
        let done = install::install_recipe(paths, &r, &opts, &mut log)?;
        match r.status {
            Status::Sold => {
                if let Some(u) = &r.register_url {
                    say(&format!(
                        "Unregistered copy. {} is still sold: register at {u}",
                        r.title
                    ));
                }
            }
            // Abandoned shareware: fetch the keys people have published for it.
            Status::Abandoned => {
                if let Some(e) = cat.as_ref().and_then(|c| c.get(&r.id)) {
                    offer_keys(paths, e, &done.dir, &mut log)?;
                }
            }
            // Free and open-source doors need no key.
            Status::Free | Status::OpenSource => {}
        }
        return Ok(done);
    }
    let cat = cat.context("the door catalog is missing")?;
    let Some(entry) = cat.get(id) else {
        bail!("no door {id:?} in the catalog; try: lantern-server door browse {id}");
    };
    let Some(platform) = entry.best_platform() else {
        bail!(
            "{} has no version Lantern can run (platforms: {})",
            entry.title,
            entry.platform_labels()
        );
    };
    if let Some(b) = &build {
        if !b.eq_ignore_ascii_case(platform.label())
            && !entry
                .platforms
                .iter()
                .any(|p| p.label().eq_ignore_ascii_case(b))
        {
            bail!(
                "{} has no {b} version (platforms: {})",
                entry.title,
                entry.platform_labels()
            );
        }
    }
    let Some(file) = entry.files.first() else {
        bail!("{} has no download in the catalog", entry.title);
    };
    say(&format!(
        "{} has no automatic recipe yet: Lantern will unpack it and suggest settings.",
        entry.title
    ));
    let given = Given {
        name: Some(entry.title.clone()),
        description: entry.summary.as_ref().map(|s| trunc(s, 50)),
        key,
        kind: build.as_deref().map(|b| {
            if b.eq_ignore_ascii_case("dos") {
                DoorKind::Dos
            } else {
                DoorKind::Native
            }
        }),
        command: Vec::new(),
        drop_files: Vec::new(),
        multi_node: false,
        trust_native,
    };
    let done = add(
        paths,
        &file.name,
        Some((
            file.name.as_str(),
            file.sha256.as_str(),
            file.urls.as_slice(),
        )),
        Some(entry.id.clone()),
        given,
        force,
        yes,
    )?;
    offer_keys(paths, entry, &done.dir, &mut log)?;
    Ok(done)
}

fn offer_keys(paths: &Paths, e: &Entry, dir: &Path, log: install::Log) -> anyhow::Result<()> {
    if e.free_key {
        say("A free registration key is published for this door (sysop name \"FREE COPY\", BBS \"BBSFiles.com\").");
    }
    if e.keys.is_empty() {
        return Ok(());
    }
    let got = install::fetch_keys(paths, e, dir, log)?;
    for g in got {
        say(&format!("Registration files: {}", g.display()));
    }
    say(&format!(
        "To make a key, run the generator in DOS: sudo -u lantern lantern-server door dos {} KEYS\\<folder>\\<program>",
        e.id
    ));
    Ok(())
}

fn add(
    paths: &Paths,
    source: &str,
    pinned: Option<(&str, &str, &[String])>,
    id: Option<String>,
    given: Given,
    force: bool,
    yes: bool,
) -> anyhow::Result<Installed> {
    let mut log = |s: &str| say(s);
    let stem = source
        .split(['?', '#'])
        .next()
        .unwrap_or(source)
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(source)
        .trim_end_matches(".zip")
        .trim_end_matches(".ZIP")
        .to_owned();
    let id = id.unwrap_or_else(|| install::id_from(&stem));
    let prep = install::prepare(paths, source, pinned, &id, force, &mut log)?;
    let det = &prep.detection;
    if det.programs.is_empty() {
        bail!(
            "no DOS or Linux program found in {} (is it a door?)",
            prep.archive.display()
        );
    }
    say("Found:");
    for p in det.programs.iter().take(8) {
        say(&format!("  {:<10} {}", p.platform.label(), p.path));
    }
    if !det.docs.is_empty() {
        say(&format!(
            "Sysop docs to read (in {}): {}",
            prep.final_dir().display(),
            det.docs
                .iter()
                .take(6)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let name_default = given.name.clone().unwrap_or_else(|| stem.clone());
    let mut c = install::suggest(&prep, &name_default).context(
        "nothing in the archive runs on Lantern (Windows or OS/2 only?); use --command to say what to run",
    )?;
    if let Some(k) = given.kind {
        if k != c.kind {
            let want = if k == DoorKind::Dos {
                Platform::Dos
            } else {
                Platform::Linux
            };
            let Some(prog) = det.best(want) else {
                bail!("no {} program in the archive", want.label());
            };
            c.kind = k;
            c.command = if k == DoorKind::Dos {
                vec![format!(
                    "{} {{drop_dir}}DOOR.SYS",
                    prog.path.replace('/', "\\")
                )]
            } else {
                vec![
                    prep.final_dir().join(&prog.path).display().to_string(),
                    "{dropfile}".into(),
                ]
            };
        }
    }
    if !given.command.is_empty() {
        c.command = given.command.clone();
    }
    if !given.drop_files.is_empty() {
        c.drop_files = given.drop_files.clone();
    }
    c.multi_node = given.multi_node;
    c.key = given.key;
    c.description = given.description.clone().unwrap_or_default();

    let interactive = !yes && std::io::stdin().is_terminal();
    if interactive {
        say(&format!(
            "\nSuggested: {} door, command {:?}, drop file {}.",
            if c.kind == DoorKind::Dos {
                "DOS"
            } else {
                "Linux"
            },
            c.command.join(" ; "),
            c.drop_files.join(", ")
        ));
        if c.kind == DoorKind::Dos {
            say("  (DOS commands run in the door's directory; {node} is the node number, {drop_dir} is G:\\ where the drop file is.)");
        }
        c.name = ask(yes, "Name on the doors menu", &c.name)?;
        c.description = ask(yes, "Description", &c.description)?;
        let key = ask(
            yes,
            "Menu hotkey",
            &c.key.map(String::from).unwrap_or_default(),
        )?;
        c.key = key.chars().next();
        let cmd = ask(
            yes,
            "Command (lines separated by ;)",
            &c.command.join(" ; "),
        )?;
        c.command = split_command(&cmd, c.kind);
        let drops = ask(
            yes,
            "Drop file (door.sys, dorinfo, chain.txt)",
            &c.drop_files.join(","),
        )?;
        c.drop_files = drops
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        c.multi_node = confirm(yes, "Can several callers play at once")?;
    }
    if c.kind == DoorKind::Native && !given.trust_native {
        let what = c.command.first().cloned().unwrap_or_default();
        let from = pinned
            .map(|(_, _, urls)| urls.join(", "))
            .unwrap_or_else(|| source.to_owned());
        say(&format!(
            "\nThis door is a Linux program ({what}) from {from}. Unlike DOS doors, which run \
             inside DOSEMU2, it will run directly on this machine as the lantern user, for every \
             caller and for the check after installing. Only continue if you trust its source."
        ));
        if !std::io::stdin().is_terminal() || yes {
            bail!("not installed: add --trust-native to allow a Linux program from this source");
        }
        if !ask(false, "Install and run it? (y/n)", "n")?
            .to_ascii_lowercase()
            .starts_with('y')
        {
            bail!("not installed");
        }
    }
    let setup = lantern_catalog::detect::setup_program(det);
    let done = install::finish(paths, prep, &c, &mut log)?;
    if done.door.kind == DoorKind::Dos {
        match setup {
            Some(p) => say(&format!(
                "{} comes with {p}, which most doors need run once before the first caller \
                 (it writes the door's own settings). Run it with:\n  sudo -u lantern lantern-server door dos {} {}",
                done.door.name,
                done.id,
                p.trim_end_matches(".EXE").trim_end_matches(".exe")
            )),
            None => say(&format!(
                "If the door has its own setup program, run it once with: sudo -u lantern lantern-server door dos {}",
                done.id
            )),
        }
    }
    Ok(done)
}

/// Run the check after an install; for doors without a recipe, explain a failure.
async fn check_new(
    paths: &Paths,
    done: &Installed,
    recipe: bool,
    port_wait: Duration,
) -> anyhow::Result<()> {
    let r = check(paths, std::slice::from_ref(&done.id), None, port_wait).await;
    if r.is_err() && !recipe {
        say(&format!(
            "The door is installed but didn't answer yet. Most often it needs its setup program \
             run first (see above); then check again with: lantern-server door verify {}",
            done.id
        ));
    }
    r
}

fn split_command(s: &str, kind: DoorKind) -> Vec<String> {
    match kind {
        DoorKind::Dos => s
            .split(';')
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty())
            .collect(),
        DoorKind::Native => s.split_whitespace().map(str::to_owned).collect(),
    }
}

fn list(paths: &Paths) -> anyhow::Result<()> {
    let doors = lantern_doors::load_doors(&paths.doors_dir)?;
    if doors.is_empty() {
        say(&format!("No doors in {}.", paths.doors_dir.display()));
        return Ok(());
    }
    println!("{:<4} {:<30} {:<6} NAME", "KEY", "ID", "KIND");
    for d in doors {
        println!(
            "{:<4} {:<30} {:<6} {}",
            d.key,
            d.id,
            if d.kind == DoorKind::Dos {
                "DOS"
            } else {
                "Linux"
            },
            d.name
        );
    }
    Ok(())
}

async fn check(
    paths: &Paths,
    ids: &[String],
    transcripts: Option<&Path>,
    port_wait: Duration,
) -> anyhow::Result<()> {
    let doors = lantern_doors::load_doors(&paths.doors_dir)?;
    let mut failed = 0;
    for id in ids {
        let Some(door) = doors.iter().find(|d| &d.id == id) else {
            say(&format!("{id}: not installed"));
            failed += 1;
            continue;
        };
        say(&format!("Checking {} ...", door.name));
        let recipe = Recipe::find(&recipes_dir(paths), id)?;
        let script: Option<Vec<expect::Step>> = recipe.as_ref().and_then(|r| {
            r.builds
                .iter()
                .find(|b| (b.platform == Platform::Dos) == (door.kind == DoorKind::Dos))
                .and_then(|b| b.verify.as_ref())
                .map(|v| v.script.clone())
        });
        let per_step = Duration::from_secs(
            recipe
                .as_ref()
                .and_then(|r| r.builds.iter().find_map(|b| b.verify.as_ref()))
                .map(|v| v.timeout_secs)
                .unwrap_or(120),
        );
        let o = verify::verify(paths, door, script.as_deref(), per_step, port_wait).await?;
        if let Some(dir) = transcripts {
            std::fs::create_dir_all(dir)?;
            std::fs::write(dir.join(format!("{id}.ans")), &o.transcript)?;
        }
        if o.passed {
            say(&format!("  OK: {}", o.detail));
        } else {
            failed += 1;
            say(&format!("  FAILED: {}", o.detail));
        }
    }
    if failed > 0 {
        bail!("{failed} door(s) failed the check");
    }
    Ok(())
}

/// DOS on this terminal in the door's directory, for setup tools and key generators.
fn dos_shell(paths: &Paths, id: &str, program: Option<String>) -> anyhow::Result<()> {
    let door = lantern_doors::load_doors(&paths.doors_dir)?
        .into_iter()
        .find(|d| d.id == id)
        .with_context(|| format!("{id} isn't installed"))?;
    let dir = door
        .working_dir
        .clone()
        .with_context(|| format!("{id} has no working directory"))?;
    if door.kind != DoorKind::Dos {
        bail!("{id} is a Linux door; its files are in {}", dir.display());
    }
    if !paths.dosemu.is_file() {
        bail!("DOSEMU2 isn't installed ({})", paths.dosemu.display());
    }
    let scratch = paths.work_dir.join(format!("dos-{id}"));
    let k = scratch.join("k");
    std::fs::create_dir_all(&k)?;
    let mut batch = String::from("@echo off\r\n");
    let date = lantern_doors::dos_date(door.dos_years_back, chrono::Local::now().date_naive())
        .unwrap_or_default();
    if !date.is_empty() {
        batch.push_str(&date);
        batch.push_str("\r\n");
    }
    batch.push_str("H:\r\ncd \\\r\n");
    if let Some(p) = &program {
        batch.push_str(p);
        batch.push_str("\r\n");
    } else {
        batch.push_str("echo The door's files are on H:. Type EXITEMU to leave.\r\ncommand\r\n");
    }
    std::fs::write(k.join("SHELL.BAT"), batch)?;
    say(&format!("Starting DOS in {} (drive H:) ...", dir.display()));
    let st = std::process::Command::new(&paths.dosemu)
        // DOSEMU keeps its own files under $HOME; keep them out of the lantern user's home.
        .env("HOME", &scratch)
        .arg("--Flocal_dir")
        .arg(scratch.join("dosemu"))
        .arg("-t")
        .arg("-d")
        .arg(&dir)
        .arg("-K")
        .arg(&k)
        .arg("-E")
        .arg("SHELL.BAT")
        .status()
        .context("starting DOSEMU2")?;
    let _ = std::fs::remove_dir_all(&scratch);
    if !st.success() {
        bail!("DOSEMU2 exited with {st}");
    }
    Ok(())
}

/// Triage results: those shipped with the catalog, then this board's own (which win).
fn triage_results(paths: &Paths) -> std::collections::HashMap<String, Finding> {
    let mut all = tri::load_report(&paths.assets.join("triage.toml")).unwrap_or_default();
    if let Some(data) = paths.games_dir.parent() {
        all.extend(tri::load_report(&data.join("triage.toml")).unwrap_or_default());
    }
    all
}

struct TriageArgs {
    ids: Vec<String>,
    limit: Option<usize>,
    jobs: usize,
    shard: Option<String>,
    report: Option<PathBuf>,
    transcripts: Option<PathBuf>,
    trust_native: bool,
    all: bool,
}

async fn triage(
    config: &Config,
    paths: &Paths,
    a: TriageArgs,
    port_wait: Duration,
) -> anyhow::Result<()> {
    let cat = load_catalog(paths)?;
    let recipes: Vec<String> = Recipe::all(&recipes_dir(paths))?
        .into_iter()
        .map(|r| r.id)
        .collect();
    let (shard_k, shard_n) = match &a.shard {
        Some(s) => {
            let (k, n) = s.split_once('/').context("--shard is K/N, e.g. 2/6")?;
            let (k, n): (usize, usize) = (k.parse()?, n.parse()?);
            if k == 0 || k > n {
                bail!("--shard K/N needs 1 <= K <= N");
            }
            (k - 1, n)
        }
        None => (0, 1),
    };
    let mut todo: Vec<Entry> = cat
        .doors
        .iter()
        .filter(|d| {
            if !a.ids.is_empty() {
                return a.ids.iter().any(|i| i.eq_ignore_ascii_case(&d.id));
            }
            !d.files.is_empty()
                && d.best_platform().is_some()
                && (a.all || !recipes.contains(&d.id))
        })
        .enumerate()
        .filter(|(i, _)| i % shard_n == shard_k)
        .map(|(_, d)| d.clone())
        .collect();
    if let Some(n) = a.limit {
        todo.truncate(n);
    }
    if todo.is_empty() {
        say("Nothing to triage.");
        return Ok(());
    }
    let report = a
        .report
        .clone()
        .unwrap_or_else(|| config.paths.data_dir.join("triage.toml"));
    say(&format!(
        "Trying {} door(s), {} at a time, each in its own scratch board ...",
        todo.len(),
        a.jobs.max(1)
    ));
    let opts = tri::Options {
        port_wait,
        trust_native: a.trust_native,
        transcripts: a.transcripts.clone(),
    };
    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(a.jobs.max(1)));
    let mut set = tokio::task::JoinSet::new();
    for entry in todo.clone() {
        let (paths, opts, sem) = (paths.clone(), opts.clone(), sem.clone());
        set.spawn(async move {
            let _permit = sem.acquire_owned().await;
            tri::triage(&paths, &entry, &opts).await
        });
    }
    let total = todo.len();
    let mut found: Vec<Finding> = Vec::new();
    while let Some(r) = set.join_next().await {
        let Ok(f) = r else { continue };
        say(&format!(
            "[{}/{total}] {:<30} {:<12} {}",
            found.len() + 1,
            trunc(&f.id, 30),
            f.verdict.label(),
            trunc(&f.detail, 90)
        ));
        found.push(f);
        // Write as we go, so an interrupted run keeps what it learned.
        tri::write_report(&report, &found)?;
    }
    let count = |v: Verdict| found.iter().filter(|f| f.verdict == v).count();
    say(&format!(
        "\nworks {}, needs setup {}, no answer {}, broken {}, skipped {}. Report: {}",
        count(Verdict::Works),
        count(Verdict::NeedsSetup),
        count(Verdict::NoAnswer),
        count(Verdict::Broken),
        count(Verdict::Skipped),
        report.display()
    ));
    if count(Verdict::NeedsSetup) > 0 {
        say(
            "Doors that need setup: install one, then record its setup once to make a recipe:\n  \
             sudo -u lantern lantern-server door install <id>\n  \
             sudo -u lantern lantern-server door record <id> <SETUP PROGRAM>",
        );
    }
    Ok(())
}

/// Puts the terminal in raw mode (keys go straight to DOS) until dropped.
struct RawTerminal {
    saved: nix::sys::termios::Termios,
}

impl RawTerminal {
    fn new() -> anyhow::Result<RawTerminal> {
        use nix::sys::termios;
        let stdin = std::io::stdin();
        let saved = termios::tcgetattr(&stdin).context("reading the terminal's settings")?;
        let mut raw = saved.clone();
        termios::cfmakeraw(&mut raw);
        termios::tcsetattr(&stdin, termios::SetArg::TCSANOW, &raw)
            .context("putting the terminal in raw mode")?;
        Ok(RawTerminal { saved })
    }
}

impl Drop for RawTerminal {
    fn drop(&mut self) {
        let _ = nix::sys::termios::tcsetattr(
            std::io::stdin(),
            nix::sys::termios::SetArg::TCSANOW,
            &self.saved,
        );
    }
}

fn record(
    paths: &Paths,
    id: &str,
    program: &str,
    out: Option<PathBuf>,
    per_node: bool,
) -> anyhow::Result<()> {
    if !std::io::stdin().is_terminal() {
        bail!("door record needs a terminal: you run the setup program by hand");
    }
    let door = lantern_doors::load_doors(&paths.doors_dir)?
        .into_iter()
        .find(|d| d.id == id)
        .with_context(|| {
            format!("{id} isn't installed; install it first (door install or door add)")
        })?;
    if door.kind != DoorKind::Dos {
        bail!("{id} is a Linux door; record works with DOS setup programs");
    }
    let dir = door
        .working_dir
        .clone()
        .with_context(|| format!("{id} has no working directory"))?;
    let config_path = paths.doors_dir.join(format!("{id}.toml"));
    let table: toml::Table = toml::from_str(&std::fs::read_to_string(&config_path)?)
        .with_context(|| format!("reading {}", config_path.display()))?;
    say(&format!(
        "Recording {program} in {}. Set it up as you normally would; the recipe is written \
         when the program exits. Ctrl-] stops without saving.",
        door.name
    ));
    say("Press Enter to start.");
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    let scratch = paths.work_dir.join(format!("record-{id}"));
    let _ = std::fs::remove_dir_all(&scratch);
    let recording = {
        let _raw = RawTerminal::new()?;
        let mut session =
            install::dos_session(paths, &dir, program, door.dos_years_back, &scratch)?;
        let mut stdout = std::io::stdout();
        let r = rec::record(&mut session, std::io::stdin(), &mut stdout);
        session.finish(Duration::from_secs(5));
        r
    };
    let _ = std::fs::remove_dir_all(&scratch);
    // Leave the program's screen behind.
    print!("\x1b[0m\x1b[2J\x1b[H");
    let recording = recording?;
    let steps = rec::script(&recording);
    if steps.is_empty() {
        bail!("nothing was typed, so there's nothing to record");
    }
    let cat = load_catalog(paths).ok();
    let entry = cat.as_ref().and_then(|c| c.get(id));
    let when = chrono::Local::now().format("%Y-%m-%d").to_string();
    let text = rec::recipe_toml(&rec::RecipeInput {
        id,
        title: &door.name,
        entry,
        door: &table,
        program,
        steps: &steps,
        per_node,
        when: &when,
    })?;
    let target = out.unwrap_or_else(|| recipes_dir(paths).join(format!("{id}.toml")));
    let written = match std::fs::write(&target, &text) {
        Ok(()) => target,
        Err(e)
            if e.kind() == std::io::ErrorKind::PermissionDenied
                || e.kind() == std::io::ErrorKind::NotFound =>
        {
            let here = PathBuf::from(format!("{id}.toml"));
            std::fs::write(&here, &text)?;
            here
        }
        Err(e) => return Err(e.into()),
    };
    say(&format!(
        "Recorded {} answer(s). Recipe: {}",
        steps.len(),
        written.display()
    ));
    if entry.is_none() {
        say("This door isn't in the catalog, so add its download to the recipe (see the comments in it).");
    }
    say(&format!(
        "Test it from scratch (the door is reinstalled, then checked):\n  \
         sudo -u lantern lantern-server door install {id} --force --recipe {}",
        written.display()
    ));
    Ok(())
}
