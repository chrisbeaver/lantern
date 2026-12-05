//! Menus as data (`assets/menus/*.toml`).

use std::collections::HashMap;
use std::path::Path;

use lantern_core::HelpLevel;
use lantern_term::widgets::BarItem;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Menu {
    pub title: String,
    pub area: String,
    #[serde(default)]
    pub display_for: Vec<HelpLevel>,
    #[serde(rename = "command")]
    pub commands: Vec<MenuCommand>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuCommand {
    pub key: char,
    pub label: String,
    pub desc: String,
    pub action: String,
    #[serde(default)]
    pub help: String,
    /// Minimum BBS access level to see and use the command.
    #[serde(default)]
    pub access: u8,
}

#[derive(Debug, thiserror::Error)]
pub enum MenuError {
    #[error("can't read menu {0}: {1}")]
    Read(String, std::io::Error),
    #[error("invalid menu {0}: {1}")]
    Parse(String, Box<toml::de::Error>),
    #[error("menu {0}: {1}")]
    Invalid(String, String),
}

impl Menu {
    pub fn parse(name: &str, text: &str) -> Result<Menu, MenuError> {
        let mut menu: Menu =
            toml::from_str(text).map_err(|e| MenuError::Parse(name.into(), Box::new(e)))?;
        if menu.commands.is_empty() {
            return Err(MenuError::Invalid(name.into(), "no commands".into()));
        }
        for c in &mut menu.commands {
            c.key = c.key.to_ascii_uppercase();
            if c.label.trim().is_empty() {
                return Err(MenuError::Invalid(
                    name.into(),
                    format!("command {} has no label", c.key),
                ));
            }
        }
        Ok(menu)
    }

    /// Commands available at an access level.
    pub fn visible(&self, access: u8) -> Vec<&MenuCommand> {
        self.commands
            .iter()
            .filter(|c| c.access <= access)
            .collect()
    }

    pub fn bar_items(commands: &[&MenuCommand]) -> Vec<BarItem> {
        commands
            .iter()
            .map(|c| BarItem::new(c.label.clone(), c.key, c.desc.clone()))
            .collect()
    }

    pub fn auto_display(&self, level: HelpLevel) -> bool {
        self.display_for.contains(&level)
    }
}

/// Load every `*.toml` in the menus directory, keyed by file stem.
pub fn load_menus(dir: &Path) -> Result<HashMap<String, Menu>, MenuError> {
    let mut menus = HashMap::new();
    let entries =
        std::fs::read_dir(dir).map_err(|e| MenuError::Read(dir.display().to_string(), e))?;
    for entry in entries {
        let path = entry
            .map_err(|e| MenuError::Read(dir.display().to_string(), e))?
            .path();
        if path.extension().and_then(|e| e.to_str()) != Some("toml") {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_owned();
        let text = std::fs::read_to_string(&path)
            .map_err(|e| MenuError::Read(path.display().to_string(), e))?;
        menus.insert(name.clone(), Menu::parse(&name, &text)?);
    }
    if !menus.contains_key("main") {
        return Err(MenuError::Invalid(
            dir.display().to_string(),
            "main.toml is missing".into(),
        ));
    }
    Ok(menus)
}

/// Lay out the two-column menu body: `Label ....... Description` pairs, left column
/// filled first, second column at column 40. Returns one string per row (no colour);
/// callers colour the first letter. Each entry is (label, padded text).
/// One cell of the menu layout: hotkey and text.
pub type MenuCell = Option<(char, String)>;

pub fn layout(commands: &[&MenuCommand]) -> Vec<(MenuCell, MenuCell)> {
    const NAME_WIDTH: usize = 13;
    let entry = |c: &MenuCommand| {
        let label_len = c.label.chars().count();
        let dots = NAME_WIDTH.saturating_sub(label_len + 1).max(1);
        (
            c.key,
            format!("{} {} {}", c.label, ".".repeat(dots), c.desc),
        )
    };
    let half = commands.len().div_ceil(2);
    (0..half)
        .map(|i| {
            (
                commands.get(i).map(|c| entry(c)),
                commands.get(half + i).map(|c| entry(c)),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: &str = include_str!("../../../assets/menus/main.toml");

    #[test]
    fn main_menu_parses() {
        let m = Menu::parse("main", MAIN).unwrap();
        assert_eq!(m.area, "MAIN");
        assert!(m.commands.iter().any(|c| c.action == "logoff"));
        // Sysop command is hidden from ordinary callers.
        assert!(m.visible(10).iter().all(|c| c.key != '2'));
        assert!(m.visible(255).iter().any(|c| c.key == '2'));
        // Hotkeys are unique.
        let mut keys: Vec<char> = m.commands.iter().map(|c| c.key).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), m.commands.len());
    }

    #[test]
    fn layout_matches_reference_columns() {
        let m = Menu::parse("main", MAIN).unwrap();
        let cmds = m.visible(255);
        let rows = layout(&cmds);
        assert_eq!(rows.len(), cmds.len().div_ceil(2));
        let (left, _) = &rows[0];
        let (_, text) = left.as_ref().unwrap();
        // "Help ........ Show this menu": description starts at column 15.
        assert_eq!(text.find("Show").unwrap(), 14);
        // Left-column entries must end before the right column (col 40) starts.
        for (left, right) in &rows {
            if let Some((_, t)) = left {
                assert!(t.chars().count() <= 38, "left column too wide: {t:?}");
            }
            if let Some((_, t)) = right {
                assert!(t.chars().count() <= 40, "right column too wide: {t:?}");
            }
        }
    }
}
