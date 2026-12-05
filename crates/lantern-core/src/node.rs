use serde::{Deserialize, Serialize};

/// A node (line) number, starting at 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NodeNumber(pub u16);

impl std::fmt::Display for NodeNumber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// What a node is doing, for "who's online" and the sysop console.
/// The wording shown to callers comes from the strings table (`activity.<key>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeActivity {
    LoggingIn,
    MainMenu,
    Chatting,
    Transferring,
    InDoor,
    LoggingOff,
}

impl NodeActivity {
    /// Key into the strings table.
    pub fn key(self) -> &'static str {
        match self {
            NodeActivity::LoggingIn => "logging_in",
            NodeActivity::MainMenu => "main_menu",
            NodeActivity::Chatting => "chatting",
            NodeActivity::Transferring => "transferring",
            NodeActivity::InDoor => "in_door",
            NodeActivity::LoggingOff => "logging_off",
        }
    }
}

/// One row of the node table as reported to callers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeSummary {
    pub node: NodeNumber,
    /// `None` while nobody has logged in on the node yet.
    pub user: Option<String>,
    pub activity: NodeActivity,
    /// "telnet" or "ssh".
    pub transport: &'static str,
}
