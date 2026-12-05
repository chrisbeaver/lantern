//! The user-visible strings table (`assets/strings.toml`).
//!
//! Keys are dotted paths (`login.name_prompt`). Values may use colour markup (see
//! `lantern_term::markup`) and `{placeholders}` filled by [`Strings::fmt`]. The built-in
//! table is compiled in; the sysop can override any entry with `paths.strings`.

use std::collections::HashMap;
use std::path::Path;

use lantern_term::markup;

const BUILTIN: &str = include_str!("../../../assets/strings.toml");

#[derive(Debug, Clone)]
pub struct Strings {
    map: HashMap<String, String>,
}

#[derive(Debug, thiserror::Error)]
pub enum StringsError {
    #[error("can't read strings file {0}: {1}")]
    Read(String, std::io::Error),
    #[error("invalid strings file {0}: {1}")]
    Parse(String, Box<toml::de::Error>),
}

fn flatten(prefix: &str, table: &toml::Table, out: &mut HashMap<String, String>) {
    for (k, v) in table {
        let key = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        match v {
            toml::Value::String(s) => {
                out.insert(key, s.clone());
            }
            toml::Value::Table(t) => flatten(&key, t, out),
            _ => tracing::warn!(%key, "strings table entry is not a string; ignored"),
        }
    }
}

fn parse(name: &str, text: &str) -> Result<HashMap<String, String>, StringsError> {
    let table: toml::Table = text
        .parse()
        .map_err(|e| StringsError::Parse(name.into(), Box::new(e)))?;
    let mut map = HashMap::new();
    flatten("", &table, &mut map);
    Ok(map)
}

impl Strings {
    /// The built-in table, optionally overlaid with a sysop's file.
    pub fn load(overrides: Option<&Path>) -> Result<Strings, StringsError> {
        let mut map = parse("built-in strings", BUILTIN)?;
        if let Some(path) = overrides {
            let name = path.display().to_string();
            let text =
                std::fs::read_to_string(path).map_err(|e| StringsError::Read(name.clone(), e))?;
            map.extend(parse(&name, &text)?);
        }
        Ok(Strings { map })
    }

    #[cfg(test)]
    pub fn builtin() -> Result<Strings, StringsError> {
        Strings::load(None)
    }

    /// Raw entry (with markup). A missing key returns the key itself, so a mistake shows
    /// up on screen instead of crashing a session.
    pub fn get<'a>(&'a self, key: &'a str) -> &'a str {
        match self.map.get(key) {
            Some(s) => s,
            None => {
                tracing::warn!(%key, "missing string");
                key
            }
        }
    }

    /// Entry with `{name}` placeholders replaced. Values are escaped so user-supplied
    /// text can't inject colour markup.
    pub fn fmt(&self, key: &str, args: &[(&str, &str)]) -> String {
        let mut s = self.get(key).to_owned();
        for (name, value) in args {
            s = s.replace(&format!("{{{name}}}"), &markup::escape(value));
        }
        s
    }

    #[cfg(test)]
    pub fn has(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_table_loads() {
        let s = Strings::builtin().unwrap();
        assert!(s.has("login.name_prompt"));
        assert_eq!(s.get("no.such.key"), "no.such.key");
    }

    #[test]
    fn placeholders_are_escaped() {
        let mut s = Strings::builtin().unwrap();
        s.map.insert("t".into(), "Hi {name}!".into());
        assert_eq!(s.fmt("t", &[("name", "{error}X")]), "Hi {{error}}X!");
    }
}
