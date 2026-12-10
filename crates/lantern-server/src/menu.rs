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

/// One cell of the menu layout: hotkey and text.
pub type MenuCell = Option<(char, String)>;

/// Widest entry in the left column, which must end before the right one at column 40.
const LEFT_WIDTH: usize = 38;
/// Widest entry in the right column (stops short of column 80, so it can't wrap).
const RIGHT_WIDTH: usize = 40;
/// Widest entry when the menu is a single column.
const FULL_WIDTH: usize = 79;
/// Most entries in a single column: with the header, rules and prompt, this fills 24 rows.
const MAX_SINGLE: usize = 15;

/// Lay out the menu body for an 80x24 screen: `Label ....... Description` pairs, left
/// column filled first, second column at column 40. When an entry is too wide for that,
/// the menu becomes a single column; a menu too long for one keeps two columns and cuts
/// its entries to fit. Returns one pair of cells per row (no colour); callers colour the
/// hotkey letter.
pub fn layout(commands: &[&MenuCommand]) -> Vec<(MenuCell, MenuCell)> {
    const NAME_WIDTH: usize = 13;
    let entry = |c: &MenuCommand, name_width: usize| {
        let label_len = c.label.chars().count();
        let dots = name_width.saturating_sub(label_len + 1).max(1);
        format!("{} {} {}", c.label, ".".repeat(dots), c.desc)
    };
    let cut = |text: String, width: usize| {
        let text: String = text.chars().take(width).collect();
        text.trim_end().to_owned()
    };

    let half = commands.len().div_ceil(2);
    let fits = commands.iter().enumerate().all(|(i, c)| {
        let width = if i < half { LEFT_WIDTH } else { RIGHT_WIDTH };
        entry(c, NAME_WIDTH).chars().count() <= width
    });
    if !fits && commands.len() <= MAX_SINGLE {
        // Line the descriptions up after the longest name, but leave them some room.
        let name_width = commands
            .iter()
            .map(|c| c.label.chars().count() + 3)
            .max()
            .unwrap_or(0)
            .clamp(NAME_WIDTH, LEFT_WIDTH);
        return commands
            .iter()
            .map(|c| (Some((c.key, cut(entry(c, name_width), FULL_WIDTH))), None))
            .collect();
    }
    let cell = |i: usize, width: usize| {
        commands
            .get(i)
            .map(|c| (c.key, cut(entry(c, NAME_WIDTH), width)))
    };
    (0..half)
        .map(|i| (cell(i, LEFT_WIDTH), cell(half + i, RIGHT_WIDTH)))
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

    fn command(key: char, label: &str, desc: &str) -> MenuCommand {
        MenuCommand {
            key,
            label: label.into(),
            desc: desc.into(),
            action: String::new(),
            help: String::new(),
            access: 0,
        }
    }

    #[test]
    fn wide_entries_go_in_a_single_aligned_column() {
        let cmds = [
            command('Q', "Quit", "Back to the previous menu"),
            command(
                'L',
                "Legend of the Red Dragon",
                "Slay the dragon, woo the barmaid",
            ),
            command(
                'T',
                "Trade Wars 2002",
                "Trade, fight and colonize across the galaxy",
            ),
            command('X', "Long", &"x".repeat(200)),
        ];
        let rows = layout(&cmds.iter().collect::<Vec<_>>());
        assert_eq!(rows.len(), cmds.len());
        for ((left, right), c) in rows.iter().zip(&cmds) {
            let (_, text) = left.as_ref().unwrap();
            assert!(right.is_none());
            assert!(text.chars().count() <= FULL_WIDTH, "too wide: {text:?}");
            assert_eq!(
                text.find(&format!(". {}", &c.desc[..4])),
                Some(26),
                "{text:?}"
            );
        }
        // The real descriptions aren't cut.
        assert!(rows[2].0.as_ref().unwrap().1.ends_with("galaxy"));
    }

    #[test]
    fn long_menus_keep_two_columns_cut_to_fit() {
        let cmds: Vec<_> = ('A'..='P')
            .map(|k| command(k, "Legend of the Red Dragon", "Slay the dragon, woo"))
            .collect();
        let rows = layout(&cmds.iter().collect::<Vec<_>>());
        assert_eq!(rows.len(), 8);
        for (left, right) in &rows {
            assert!(left.as_ref().unwrap().1.chars().count() <= LEFT_WIDTH);
            assert!(right.as_ref().unwrap().1.chars().count() <= RIGHT_WIDTH);
        }
    }
}
