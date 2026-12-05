use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Database id of a user account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct UserId(pub i64);

/// Access levels, 0–255. Searchlight keeps separate levels for the message system and the
/// file system; we do the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessLevel {
    pub bbs: u8,
    pub files: u8,
}

impl AccessLevel {
    pub const SYSOP: AccessLevel = AccessLevel {
        bbs: 255,
        files: 255,
    };

    pub fn is_sysop(self) -> bool {
        self.bbs == 255
    }
}

/// How much menu text a caller wants. Menus decide per level whether to draw themselves
/// and which prompt style to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HelpLevel {
    #[default]
    Novice,
    Intermediate,
    Expert,
}

impl HelpLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            HelpLevel::Novice => "novice",
            HelpLevel::Intermediate => "intermediate",
            HelpLevel::Expert => "expert",
        }
    }

    pub fn parse(s: &str) -> Option<HelpLevel> {
        match s {
            "novice" => Some(HelpLevel::Novice),
            "intermediate" => Some(HelpLevel::Intermediate),
            "expert" => Some(HelpLevel::Expert),
            _ => None,
        }
    }
}

/// ANSI compatibility level chosen at registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnsiCompat {
    /// No ANSI: plain text, line-based prompts.
    None,
    /// Minimal ANSI (colour, clear screen; no cursor positioning tricks).
    Generic,
    /// Full ANSI/VT100.
    #[default]
    Full,
}

impl AnsiCompat {
    pub fn as_str(self) -> &'static str {
        match self {
            AnsiCompat::None => "none",
            AnsiCompat::Generic => "generic",
            AnsiCompat::Full => "full",
        }
    }

    pub fn parse(s: &str) -> Option<AnsiCompat> {
        match s {
            "none" => Some(AnsiCompat::None),
            "generic" => Some(AnsiCompat::Generic),
            "full" => Some(AnsiCompat::Full),
            _ => None,
        }
    }
}

/// A user account as stored. The password hash never leaves `lantern-store`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: UserId,
    pub name: String,
    pub location: String,
    pub system_type: String,
    pub phone: String,
    pub access: AccessLevel,
    pub time_limit_minutes: u32,
    pub help_level: HelpLevel,
    pub ansi: AnsiCompat,
    pub screen_length: u8,
    pub first_call: DateTime<Utc>,
    pub last_call: Option<DateTime<Utc>>,
    pub total_calls: u32,
}

/// What the new-user application collects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewUser {
    pub name: String,
    pub password: String,
    pub location: String,
    pub system_type: String,
    pub phone: String,
    pub ansi: AnsiCompat,
    pub access: AccessLevel,
    pub time_limit_minutes: u32,
}

pub const MAX_NAME_LEN: usize = 25;

/// Names that can't be registered because they mean something at the login prompt.
pub const RESERVED_NAMES: &[&str] = &["NEW", "ALL", "SYSOP"];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NameError {
    #[error("name is empty")]
    Empty,
    #[error("name is longer than {MAX_NAME_LEN} characters")]
    TooLong,
    #[error("name contains a character that isn't allowed")]
    BadCharacter,
    #[error("name is reserved")]
    Reserved,
}

/// Normalise and validate a name a caller wants to register. Names are stored upper-case,
/// as Searchlight displays them, with runs of spaces collapsed. Reserved names are refused.
pub fn validate_user_name(raw: &str) -> Result<String, NameError> {
    let name = normalize_user_name(raw)?;
    if RESERVED_NAMES.contains(&name.as_str()) {
        return Err(NameError::Reserved);
    }
    Ok(name)
}

/// Normalise a name without the reserved-name check (for sysop tools, which may create
/// an account called SYSOP).
pub fn normalize_user_name(raw: &str) -> Result<String, NameError> {
    let name = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase();
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name.chars().count() > MAX_NAME_LEN {
        return Err(NameError::TooLong);
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '-' | '\'' | '_'))
    {
        return Err(NameError::BadCharacter);
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_normalised() {
        assert_eq!(validate_user_name("  joe   user ").unwrap(), "JOE USER");
        assert_eq!(
            validate_user_name("o'brien-smith").unwrap(),
            "O'BRIEN-SMITH"
        );
    }

    #[test]
    fn bad_names_are_rejected() {
        assert_eq!(validate_user_name("   "), Err(NameError::Empty));
        assert_eq!(validate_user_name("new"), Err(NameError::Reserved));
        assert_eq!(
            validate_user_name("a\u{1b}[2J"),
            Err(NameError::BadCharacter)
        );
        assert_eq!(validate_user_name(&"x".repeat(26)), Err(NameError::TooLong));
    }

    #[test]
    fn enum_round_trips() {
        for h in [
            HelpLevel::Novice,
            HelpLevel::Intermediate,
            HelpLevel::Expert,
        ] {
            assert_eq!(HelpLevel::parse(h.as_str()), Some(h));
        }
        for a in [AnsiCompat::None, AnsiCompat::Generic, AnsiCompat::Full] {
            assert_eq!(AnsiCompat::parse(a.as_str()), Some(a));
        }
    }
}
