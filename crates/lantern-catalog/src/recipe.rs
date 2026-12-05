//! Install recipes: `assets/doors/recipes/<id>.toml`, one per door that installs with no
//! questions asked.
//!
//! ```toml
//! id = "lord"
//! title = "Legend of the Red Dragon"
//! status = "sold"            # "sold", "abandoned", "free" or "open-source"
//!
//! [[build]]
//! id = "dos"
//! platform = "dos"           # "linux", "source" or "dos"; Linux builds are preferred
//! version = "4.06"
//!
//! [[build.download]]
//! name = "lord406.zip"
//! sha256 = "..."
//! urls = ["https://...", "http://..."]   # tried in order
//!
//! [[build.step]]
//! action = "unzip"           # unzip | dos | shell | git
//! file = "lord406.zip"
//! member = "LORD.ZIP"        # optional: unzip this archive from inside the first
//!
//! [[build.step]]
//! action = "dos"             # run a DOS program in the door directory (drive H:)
//! run = "LORDCFG"
//! per_node = false           # true: once for each node, {node} = 1..nodes
//! script = [
//!   { expect = "Create a NEW", send = "A" },
//!   { expect = "Save changes", send = "Y" },
//! ]
//! creates = ["LORD.DAT"]     # files the step must leave behind
//!
//! [build.door]               # the door config to write (lantern-doors format);
//! name = "..."               # working_dir is filled in
//!
//! [build.verify]             # what a caller should see (see `verify`)
//! script = [ { expect = "Enter the realm" } ]
//! ```
//!
//! Placeholders in steps and the door table: `{dir}` (the door's directory), `{bbs}`,
//! `{sysop}`, and in per-node steps `{node}`. Others (`{node}`, `{drop_dir}`...) in the
//! door table are left for the launcher.

use std::path::Path;

use serde::Deserialize;

use crate::catalog::Platform;
use crate::expect::Step as ScriptStep;
use crate::{CatalogError, Result};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub id: String,
    pub title: String,
    /// Short names for `door install` (e.g. "lord").
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Commercial status, which decides how registration is handled.
    #[serde(default)]
    pub status: Status,
    /// Where to buy a key, for doors still sold.
    #[serde(default)]
    pub register_url: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(rename = "build")]
    pub builds: Vec<Build>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    /// Still sold by its owner: never apply a generated key.
    Sold,
    /// The author is gone and nobody sells it.
    #[default]
    Abandoned,
    /// Freeware, or a free key from the author.
    Free,
    OpenSource,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Build {
    pub id: String,
    pub platform: Platform,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default, rename = "download")]
    pub downloads: Vec<Download>,
    #[serde(default, rename = "step")]
    pub steps: Vec<Step>,
    pub door: toml::Table,
    #[serde(default)]
    pub verify: Option<Verify>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Download {
    pub name: String,
    pub sha256: String,
    pub urls: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub enum Step {
    /// Unpack a downloaded archive (or an archive inside it) into the door directory.
    Unzip {
        file: String,
        #[serde(default)]
        member: Option<String>,
        /// If the top level holds no programs, also unpack the archives inside it (many
        /// doors ship as a zip in a zip).
        #[serde(default)]
        nested: bool,
    },
    /// Run a DOS program (or batch file) from the door directory under DOSEMU2, answering
    /// its prompts.
    Dos {
        run: String,
        #[serde(default)]
        script: Vec<ScriptStep>,
        #[serde(default)]
        per_node: bool,
        #[serde(default = "default_timeout")]
        timeout_secs: u64,
        /// Files the step must leave in the door directory (case ignored): the surest
        /// sign a setup program did its job.
        #[serde(default)]
        creates: Vec<String>,
    },
    /// A shell command in the door directory (for source builds).
    Shell {
        run: String,
        #[serde(default)]
        script: Vec<ScriptStep>,
        #[serde(default)]
        per_node: bool,
        #[serde(default = "default_timeout")]
        timeout_secs: u64,
        #[serde(default)]
        creates: Vec<String>,
    },
    /// Clone a git repository at a pinned commit into `into` (under the door directory).
    Git {
        repo: String,
        commit: String,
        into: String,
    },
}

fn default_timeout() -> u64 {
    300
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verify {
    pub script: Vec<ScriptStep>,
    #[serde(default = "default_verify_timeout")]
    pub timeout_secs: u64,
}

fn default_verify_timeout() -> u64 {
    120
}

impl Recipe {
    pub fn load(path: &Path) -> Result<Recipe> {
        let text =
            std::fs::read_to_string(path).map_err(|e| CatalogError::Read(path.to_owned(), e))?;
        let r: Recipe = toml::from_str(&text)
            .map_err(|e| CatalogError::Parse(path.to_owned(), e.to_string()))?;
        if r.builds.is_empty() {
            return Err(CatalogError::Parse(path.to_owned(), "no [[build]]".into()));
        }
        Ok(r)
    }

    /// The recipe in `dir` whose id or alias is `name`.
    pub fn find(dir: &Path, name: &str) -> Result<Option<Recipe>> {
        let name = name.to_ascii_lowercase();
        let path = dir.join(format!("{name}.toml"));
        if path.exists() {
            return Recipe::load(&path).map(Some);
        }
        for r in Recipe::all(dir)? {
            if r.aliases.iter().any(|a| a.eq_ignore_ascii_case(&name)) {
                return Ok(Some(r));
            }
        }
        Ok(None)
    }

    /// Every recipe in `dir`, by id.
    pub fn all(dir: &Path) -> Result<Vec<Recipe>> {
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(CatalogError::Read(dir.to_owned(), e)),
        };
        let mut out = Vec::new();
        for e in entries {
            let p = e.map_err(|e| CatalogError::Read(dir.to_owned(), e))?.path();
            if p.extension().and_then(|x| x.to_str()) == Some("toml") {
                out.push(Recipe::load(&p)?);
            }
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(out)
    }

    /// Builds in preference order: native Linux, then from source, then DOS.
    pub fn ranked(&self) -> Vec<&Build> {
        let mut b: Vec<&Build> = self.builds.iter().collect();
        b.sort_by_key(|b| b.platform);
        b
    }

    /// The build to install: the one named, or the most native one.
    pub fn choose(&self, wanted: Option<&str>) -> Result<&Build> {
        match wanted {
            Some(w) => self
                .builds
                .iter()
                .find(|b| {
                    b.id.eq_ignore_ascii_case(w) || b.platform.label().eq_ignore_ascii_case(w)
                })
                .ok_or_else(|| {
                    CatalogError::Invalid(format!(
                        "{} has no build {w:?} (builds: {})",
                        self.id,
                        self.builds
                            .iter()
                            .map(|b| b.id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                }),
            None => self
                .ranked()
                .first()
                .copied()
                .ok_or_else(|| CatalogError::Invalid(format!("{} has no builds", self.id))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_rank() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.toml");
        std::fs::write(
            &path,
            r#"
id = "x"
title = "X"
status = "sold"
[[build]]
id = "dos"
platform = "dos"
[[build.download]]
name = "x.zip"
sha256 = "ab"
urls = ["http://a/x.zip"]
[[build.step]]
action = "unzip"
file = "x.zip"
[[build.step]]
action = "dos"
run = "XCFG"
per_node = true
script = [ { expect = "Node", send = "{node}\r" } ]
[build.door]
name = "X"
key = "X"
kind = "dos"
command = ["X.EXE"]

[[build]]
id = "native"
platform = "linux"
[[build.step]]
action = "git"
repo = "https://example.org/x"
commit = "abc"
into = "src"
[build.door]
name = "X"
key = "X"
command = ["{dir}/x"]
"#,
        )
        .unwrap();
        let r = Recipe::load(&path).unwrap();
        assert_eq!(r.status, Status::Sold);
        assert_eq!(r.choose(None).unwrap().id, "native");
        assert_eq!(r.choose(Some("dos")).unwrap().id, "dos");
        assert_eq!(r.choose(Some("DOS")).unwrap().id, "dos");
        assert!(r.choose(Some("win")).is_err());
        assert!(matches!(
            r.builds[0].steps[1],
            Step::Dos { per_node: true, .. }
        ));
    }
}
