//! Triage: which catalog doors work as they come, which need their setup program run,
//! and which don't answer at all.
//!
//! Each door is installed into its own scratch board (never the real one), started the
//! way a caller would start it, and sorted by what happened. The report tells a sysop (or
//! a recipe writer) where to spend time.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lantern_doors::DoorKind;
use serde::{Deserialize, Serialize};

use crate::catalog::Entry;
use crate::{detect, expect, install, verify, CatalogError, Paths, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    /// Answered a caller with no setup at all.
    Works,
    /// Didn't answer, and ships a setup program (run it once: `door dos <id> <program>`).
    NeedsSetup,
    /// Didn't answer and has no setup program: probably needs a different command line.
    NoAnswer,
    /// Couldn't be downloaded, unpacked or configured.
    Broken,
    /// Not tried: no version Lantern runs, or a Linux program (needs --trust-native).
    Skipped,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Works => "works",
            Verdict::NeedsSetup => "needs setup",
            Verdict::NoAnswer => "no answer",
            Verdict::Broken => "broken",
            Verdict::Skipped => "skipped",
        }
    }
}

/// What triage found for one door.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Finding {
    pub id: String,
    pub title: String,
    pub verdict: Verdict,
    pub detail: String,
    /// The program Lantern chose to start the door.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    /// A setup program found in the archive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<String>,
    /// The start of what the door showed, if anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<String>,
    pub seconds: f64,
}

/// Options for [`triage`].
#[derive(Debug, Clone)]
pub struct Options {
    pub port_wait: Duration,
    /// Let native Linux programs run (they run on the host, not in DOSEMU).
    pub trust_native: bool,
    /// Keep each door's transcript here as `<id>.ans`.
    pub transcripts: Option<PathBuf>,
}

/// A scratch board of its own for one door, under `<work_dir>/triage/<id>`.
fn sandbox(base: &Paths, id: &str) -> Paths {
    let root = base.work_dir.join("triage").join(id);
    Paths {
        doors_dir: root.join("doors"),
        games_dir: root.join("games"),
        cache_dir: base.cache_dir.clone(),
        work_dir: root.join("work"),
        assets: base.assets.clone(),
        dosemu: base.dosemu.clone(),
        nodes: 1,
        bbs_name: base.bbs_name.clone(),
        sysop: base.sysop.clone(),
    }
}

/// Install `entry` in a scratch board, check it, and say what happened.
pub async fn triage(base: &Paths, entry: &Entry, opts: &Options) -> Finding {
    let start = Instant::now();
    let mut f = Finding {
        id: entry.id.clone(),
        title: entry.title.clone(),
        verdict: Verdict::Broken,
        detail: String::new(),
        program: None,
        setup: None,
        screen: None,
        seconds: 0.0,
    };
    let paths = sandbox(base, &entry.id);
    let root = paths.games_dir.parent().map(Path::to_owned);
    match run(&paths, entry, opts, &mut f).await {
        Ok(()) => {}
        Err(e) => {
            f.verdict = Verdict::Broken;
            f.detail = e.to_string();
        }
    }
    if let Some(r) = root {
        let _ = std::fs::remove_dir_all(r);
    }
    f.seconds = (start.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    f
}

async fn run(paths: &Paths, entry: &Entry, opts: &Options, f: &mut Finding) -> Result<()> {
    if entry.best_platform().is_none() {
        f.verdict = Verdict::Skipped;
        f.detail = format!("no version Lantern runs ({})", entry.platform_labels());
        return Ok(());
    }
    let Some(file) = entry.files.first().cloned() else {
        f.detail = "no download in the catalog".into();
        return Ok(());
    };
    let p = paths.clone();
    let id = entry.id.clone();
    let title = entry.title.clone();
    let trust = opts.trust_native;
    let prepared = tokio::task::spawn_blocking(move || {
        let mut quiet = |_: &str| {};
        let prep = install::prepare(
            &p,
            &file.name,
            Some((&file.name, &file.sha256, &file.urls)),
            &id,
            true,
            &mut quiet,
        )?;
        let setup = detect::setup_program(&prep.detection);
        let Some(choices) = install::suggest(&prep, &title) else {
            return Ok::<_, CatalogError>((None, setup, None));
        };
        let program = choices.command.first().cloned();
        if choices.kind == DoorKind::Native && !trust {
            return Ok((None, setup, program));
        }
        let done = install::finish(&p, prep, &choices, &mut quiet)?;
        Ok((Some(done), setup, program))
    });
    let (installed, setup, program) = prepared
        .await
        .map_err(|e| CatalogError::Step(format!("triage crashed: {e}")))??;
    f.setup = setup;
    f.program = program;
    let Some(done) = installed else {
        if f.program.is_none() {
            f.detail = "nothing in the archive runs on Lantern".into();
        } else {
            // A Linux program, and the sysop didn't say to trust it.
            f.verdict = Verdict::Skipped;
            f.detail = "a Linux program: not run without --trust-native".into();
        }
        return Ok(());
    };
    let o = verify::verify(
        paths,
        &done.door,
        None,
        Duration::from_secs(60),
        opts.port_wait,
    )
    .await?;
    if let Some(dir) = &opts.transcripts {
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join(format!("{}.ans", f.id)), &o.transcript)?;
    }
    let shown = expect::render(&o.transcript);
    if !shown.is_empty() {
        f.screen = Some(shown.chars().take(160).collect());
    }
    if o.passed {
        f.verdict = Verdict::Works;
        f.detail = format!("answered a caller ({} bytes)", o.transcript.len());
    } else if let Some(s) = &f.setup {
        f.verdict = Verdict::NeedsSetup;
        f.detail = format!(
            "{}; it ships {s}: run it once with `door dos {} {}`",
            o.detail,
            f.id,
            s.trim_end_matches(".EXE").trim_end_matches(".exe")
        );
    } else {
        f.verdict = Verdict::NoAnswer;
        f.detail = format!(
            "{}; no setup program found (check its docs for the command line)",
            o.detail
        );
    }
    Ok(())
}

/// Findings as TOML: `[[door]]` tables, newest run replacing older entries by id.
pub fn write_report(path: &Path, findings: &[Finding]) -> Result<()> {
    let mut all: HashMap<String, Finding> = load_report(path).unwrap_or_default();
    for f in findings {
        all.insert(f.id.clone(), f.clone());
    }
    let mut list: Vec<Finding> = all.into_values().collect();
    list.sort_by(|a, b| a.verdict.cmp(&b.verdict).then(a.id.cmp(&b.id)));
    #[derive(Serialize)]
    struct Report<'a> {
        door: &'a [Finding],
    }
    let text = toml::to_string(&Report { door: &list })
        .map_err(|e| CatalogError::Invalid(e.to_string()))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(
        path,
        format!(
            "# Door triage: written by `lantern-server door triage`. Verdicts: works, \
             needs-setup, no-answer, broken, skipped.\n\n{text}"
        ),
    )?;
    Ok(())
}

/// A triage report, by door id. Missing file: empty.
pub fn load_report(path: &Path) -> Result<HashMap<String, Finding>> {
    #[derive(Deserialize)]
    struct Report {
        #[serde(default)]
        door: Vec<Finding>,
    }
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(e) => return Err(CatalogError::Read(path.to_owned(), e)),
    };
    let r: Report =
        toml::from_str(&text).map_err(|e| CatalogError::Parse(path.to_owned(), e.to_string()))?;
    Ok(r.door.into_iter().map(|f| (f.id.clone(), f)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_merge_by_id() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("triage.toml");
        let f = |id: &str, v: Verdict| Finding {
            id: id.into(),
            title: id.to_uppercase(),
            verdict: v,
            detail: "d".into(),
            program: Some("GAME.EXE".into()),
            setup: None,
            screen: None,
            seconds: 1.5,
        };
        write_report(&path, &[f("a", Verdict::NoAnswer), f("b", Verdict::Works)]).unwrap();
        write_report(&path, &[f("a", Verdict::Works)]).unwrap();
        let r = load_report(&path).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(r["a"].verdict, Verdict::Works);
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("verdict = \"works\""));
        assert!(load_report(&dir.path().join("none.toml"))
            .unwrap()
            .is_empty());
    }
}
