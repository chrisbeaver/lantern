use chrono::{DateTime, Utc};

use crate::user::UserId;

/// Database id of a message area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AreaId(pub i64);

/// Database id of a message (not the per-area number callers see).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MessageId(pub i64);

/// A message area (Searchlight calls them subboards or conferences).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageArea {
    pub id: AreaId,
    /// Short name shown in prompts, e.g. `GENERAL`.
    pub name: String,
    pub description: String,
    pub read_access: u8,
    pub post_access: u8,
    /// The private-mail area.
    pub is_mail: bool,
}

impl MessageArea {
    pub fn can_read(&self, access: u8) -> bool {
        access >= self.read_access
    }

    pub fn can_post(&self, access: u8) -> bool {
        access >= self.post_access
    }
}

/// An area with message counts, for lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AreaSummary {
    pub area: MessageArea,
    /// Messages not deleted.
    pub count: u32,
    /// Highest message number (0 if empty).
    pub high: u32,
}

/// Name used for public messages addressed to everyone.
pub const TO_ALL: &str = "All";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub id: MessageId,
    pub area: AreaId,
    /// Per-area number (1, 2, 3, ...).
    pub number: u32,
    pub from_name: String,
    pub from_user: Option<UserId>,
    pub to_name: String,
    pub to_user: Option<UserId>,
    pub subject: String,
    pub body: String,
    pub posted_at: DateTime<Utc>,
    pub reply_to: Option<MessageId>,
    pub times_read: u32,
}

/// What a caller submits when posting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMessage {
    pub area: AreaId,
    pub to_name: String,
    pub to_user: Option<UserId>,
    pub subject: String,
    pub body: String,
    pub reply_to: Option<MessageId>,
}

/// Subject for a reply: "Re: " prefixed once.
pub fn reply_subject(subject: &str) -> String {
    let s = subject.trim();
    if s.len() >= 3 && s[..3].eq_ignore_ascii_case("re:") {
        s.to_owned()
    } else {
        format!("Re: {s}")
    }
}

/// Quote a message body for a reply: each line prefixed with `>` (as Searchlight does,
/// no space), blank lines kept.
pub fn quote_lines(body: &str) -> Vec<String> {
    body.lines().map(|l| format!(">{l}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_subjects() {
        assert_eq!(reply_subject("Modem init"), "Re: Modem init");
        assert_eq!(reply_subject("re: Modem init"), "re: Modem init");
        assert_eq!(reply_subject("Re"), "Re: Re");
    }

    #[test]
    fn quoting() {
        assert_eq!(quote_lines("a\n\nb"), vec![">a", ">", ">b"]);
    }
}
