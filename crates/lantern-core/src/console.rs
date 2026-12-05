//! The sysop console protocol: newline-delimited JSON over a Unix socket.
//!
//! The console (`lantern-sysop`) sends [`ConsoleRequest`]s; the server sends
//! [`ConsoleMessage`]s — replies and unsolicited updates (node table changes, pages,
//! watched-node output, chat text).

use serde::{Deserialize, Serialize};

/// A node as the console shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeRow {
    pub node: u16,
    pub user: Option<String>,
    /// Activity key (`main_menu`, `chatting`, ...).
    pub activity: String,
    pub transport: String,
}

/// A user account as the console shows and edits it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserRow {
    pub id: i64,
    pub name: String,
    pub location: String,
    pub bbs_access: u8,
    pub files_access: u8,
    pub time_limit_minutes: u32,
    pub total_calls: u32,
    /// RFC 3339, if the user has called.
    pub last_call: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum ConsoleRequest {
    /// Mirror a node's output (`None` stops watching).
    Watch {
        node: Option<u16>,
    },
    /// Disconnect a node's caller.
    Kick {
        node: u16,
        message: String,
    },
    /// Send a one-line message to a node.
    Notice {
        node: u16,
        text: String,
    },
    /// Break in to chat with a node's caller.
    ChatStart {
        node: u16,
    },
    ChatText {
        text: String,
    },
    ChatNewline,
    ChatBackspace,
    ChatEnd,
    /// List user accounts.
    Users,
    /// Change a user's access and time limit, and optionally password.
    UserSet {
        id: i64,
        bbs_access: u8,
        files_access: u8,
        time_limit_minutes: u32,
        password: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ConsoleMessage {
    Welcome {
        bbs: String,
        version: String,
        max_nodes: u16,
    },
    Nodes {
        nodes: Vec<NodeRow>,
    },
    /// Bytes sent to a watched node's caller (ANSI), converted to UTF-8.
    Output {
        node: u16,
        data: Vec<u8>,
    },
    /// A caller paged the sysop.
    Page {
        node: u16,
        name: String,
    },
    ChatOpened {
        node: u16,
        name: String,
    },
    ChatText {
        text: String,
    },
    ChatNewline,
    ChatBackspace,
    ChatEnded,
    Users {
        users: Vec<UserRow>,
    },
    Ok {
        message: String,
    },
    Error {
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_format_is_tagged_json() {
        let r = ConsoleRequest::Kick {
            node: 2,
            message: "bye".into(),
        };
        let s = serde_json::to_string(&r).unwrap();
        assert_eq!(s, r#"{"cmd":"kick","node":2,"message":"bye"}"#);
        assert_eq!(serde_json::from_str::<ConsoleRequest>(&s).unwrap(), r);
        let m: ConsoleMessage = serde_json::from_str(r#"{"event":"chat_newline"}"#).unwrap();
        assert_eq!(m, ConsoleMessage::ChatNewline);
    }
}
