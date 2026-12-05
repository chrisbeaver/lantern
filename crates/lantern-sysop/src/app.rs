//! Console state. Pure: messages from the server and keys from the sysop go in,
//! requests for the server come out. Drawing lives in `ui.rs`.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use lantern_core::console::{ConsoleMessage, ConsoleRequest, NodeRow, UserRow};

/// Size of the mirrored caller screen.
pub const SCREEN_ROWS: u16 = 24;
pub const SCREEN_COLS: u16 = 80;

const fn nonzero(n: u16) -> std::num::NonZeroU16 {
    match std::num::NonZeroU16::new(n) {
        Some(v) => v,
        None => panic!("screen size must be non-zero"),
    }
}

/// A fresh emulator for the mirrored screen.
pub fn new_screen() -> vt100::Parser {
    vt100::Parser::new(nonzero(SCREEN_ROWS), nonzero(SCREEN_COLS), 0)
}

/// A line of text being typed for some purpose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Purpose {
    /// One-line message to a node.
    Notice(u16),
    /// Reason shown to a caller being disconnected.
    Kick(u16),
    /// Edit a user's settings; `field` is the index into [`EDIT_FIELDS`].
    EditUser {
        id: i64,
        field: usize,
        values: [String; 4],
    },
}

pub const EDIT_FIELDS: [&str; 4] = [
    "BBS access",
    "Files access",
    "Time limit (minutes)",
    "New password",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Nodes,
    Input {
        purpose: Purpose,
        prompt: String,
        text: String,
    },
    Chat {
        node: u16,
        name: String,
    },
    Users {
        selected: usize,
    },
}

pub struct App {
    pub bbs: String,
    pub max_nodes: u16,
    pub nodes: Vec<NodeRow>,
    pub selected: usize,
    pub watching: Option<u16>,
    pub screen: vt100::Parser,
    pub mode: Mode,
    pub users: Vec<UserRow>,
    /// Chat text: the caller's lines and ours.
    pub chat_theirs: Vec<String>,
    pub chat_mine: Vec<String>,
    /// Last status/reply line.
    pub status: String,
    /// Callers paging the sysop: (node, name).
    pub pages: Vec<(u16, String)>,
    pub quit: bool,
}

impl Default for App {
    fn default() -> App {
        App::new()
    }
}

fn push_text(lines: &mut Vec<String>, text: &str) {
    if lines.is_empty() {
        lines.push(String::new());
    }
    if let Some(last) = lines.last_mut() {
        last.push_str(text);
    }
}

fn newline(lines: &mut Vec<String>) {
    lines.push(String::new());
    // Keep a bounded history.
    if lines.len() > 500 {
        lines.drain(..lines.len() - 500);
    }
}

fn backspace(lines: &mut [String]) {
    if let Some(last) = lines.last_mut() {
        last.pop();
    }
}

impl App {
    pub fn new() -> App {
        App {
            bbs: String::new(),
            max_nodes: 0,
            nodes: Vec::new(),
            selected: 0,
            watching: None,
            screen: new_screen(),
            mode: Mode::Nodes,
            users: Vec::new(),
            chat_theirs: Vec::new(),
            chat_mine: Vec::new(),
            status: "Connecting...".into(),
            pages: Vec::new(),
            quit: false,
        }
    }

    pub fn selected_node(&self) -> Option<&NodeRow> {
        self.nodes.get(self.selected)
    }

    /// Apply a message from the server.
    pub fn on_message(&mut self, msg: ConsoleMessage) {
        match msg {
            ConsoleMessage::Welcome {
                bbs,
                version,
                max_nodes,
            } => {
                self.status = format!("Connected to {bbs} (Lantern {version})");
                self.bbs = bbs;
                self.max_nodes = max_nodes;
            }
            ConsoleMessage::Nodes { nodes } => {
                self.nodes = nodes;
                if self.selected >= self.nodes.len() {
                    self.selected = self.nodes.len().saturating_sub(1);
                }
                // Drop pages from nodes that have gone.
                self.pages
                    .retain(|(n, _)| self.nodes.iter().any(|r| r.node == *n));
                if let Some(w) = self.watching {
                    if !self.nodes.iter().any(|r| r.node == w) {
                        self.watching = None;
                        self.status = format!("Node {w} hung up");
                    }
                }
            }
            ConsoleMessage::Output { node, data } => {
                if self.watching == Some(node) {
                    self.screen.process(&data);
                }
            }
            ConsoleMessage::Page { node, name } => {
                self.status =
                    format!("{name} on node {node} is paging you - select it and press C");
                if !self.pages.iter().any(|(n, _)| *n == node) {
                    self.pages.push((node, name));
                }
            }
            ConsoleMessage::ChatOpened { node, name } => {
                self.pages.retain(|(n, _)| *n != node);
                self.chat_theirs.clear();
                self.chat_mine.clear();
                self.status = format!("Chatting with {name} on node {node}. ESC ends the chat.");
                self.mode = Mode::Chat { node, name };
            }
            ConsoleMessage::ChatText { text } => push_text(&mut self.chat_theirs, &text),
            ConsoleMessage::ChatNewline => newline(&mut self.chat_theirs),
            ConsoleMessage::ChatBackspace => backspace(&mut self.chat_theirs),
            ConsoleMessage::ChatEnded => {
                if let Mode::Chat { name, .. } = &self.mode {
                    self.status = format!("Chat with {name} ended");
                }
                self.mode = Mode::Nodes;
            }
            ConsoleMessage::Users { users } => {
                self.users = users;
                if !matches!(self.mode, Mode::Users { .. } | Mode::Input { .. }) {
                    self.mode = Mode::Users { selected: 0 };
                }
            }
            ConsoleMessage::Ok { message } => self.status = message,
            ConsoleMessage::Error { message } => self.status = format!("Error: {message}"),
        }
    }

    /// Handle a key; returns requests to send.
    pub fn on_key(&mut self, key: KeyEvent) -> Vec<ConsoleRequest> {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return Vec::new();
        }
        match self.mode.clone() {
            Mode::Nodes => self.key_nodes(key),
            Mode::Input {
                purpose,
                prompt,
                text,
            } => self.key_input(key, purpose, prompt, text),
            Mode::Chat { .. } => self.key_chat(key),
            Mode::Users { selected } => self.key_users(key, selected),
        }
    }

    fn key_nodes(&mut self, key: KeyEvent) -> Vec<ConsoleRequest> {
        let node = self.selected_node().map(|n| n.node);
        match key.code {
            KeyCode::Char('q') | KeyCode::Char('Q') => self.quit = true,
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                if self.selected + 1 < self.nodes.len() {
                    self.selected += 1;
                }
            }
            KeyCode::Char('w') | KeyCode::Char('W') | KeyCode::Enter => {
                if let Some(n) = node {
                    let stop = self.watching == Some(n);
                    self.watching = if stop { None } else { Some(n) };
                    self.screen = new_screen();
                    return vec![ConsoleRequest::Watch {
                        node: self.watching,
                    }];
                }
            }
            KeyCode::Char('c') | KeyCode::Char('C') => {
                if let Some(n) = node {
                    return vec![ConsoleRequest::ChatStart { node: n }];
                }
            }
            KeyCode::Char('m') | KeyCode::Char('M') => {
                if let Some(n) = node {
                    self.mode = Mode::Input {
                        purpose: Purpose::Notice(n),
                        prompt: format!("Message to node {n}: "),
                        text: String::new(),
                    };
                }
            }
            KeyCode::Char('k') | KeyCode::Char('K') => {
                if let Some(n) = node {
                    self.mode = Mode::Input {
                        purpose: Purpose::Kick(n),
                        prompt: format!("Disconnect node {n} - reason: "),
                        text: String::new(),
                    };
                }
            }
            KeyCode::Char('u') | KeyCode::Char('U') => {
                self.mode = Mode::Users { selected: 0 };
                return vec![ConsoleRequest::Users];
            }
            _ => {}
        }
        Vec::new()
    }

    fn key_input(
        &mut self,
        key: KeyEvent,
        purpose: Purpose,
        prompt: String,
        mut text: String,
    ) -> Vec<ConsoleRequest> {
        match key.code {
            KeyCode::Esc => {
                self.mode = match purpose {
                    Purpose::EditUser { .. } => Mode::Users { selected: 0 },
                    _ => Mode::Nodes,
                };
                self.status = "Cancelled".into();
            }
            KeyCode::Backspace => {
                text.pop();
                self.mode = Mode::Input {
                    purpose,
                    prompt,
                    text,
                };
            }
            KeyCode::Char(ch) => {
                text.push(ch);
                self.mode = Mode::Input {
                    purpose,
                    prompt,
                    text,
                };
            }
            KeyCode::Enter => match purpose {
                Purpose::Notice(node) => {
                    self.mode = Mode::Nodes;
                    if !text.trim().is_empty() {
                        return vec![ConsoleRequest::Notice { node, text }];
                    }
                }
                Purpose::Kick(node) => {
                    self.mode = Mode::Nodes;
                    let message = if text.trim().is_empty() {
                        "Goodbye.".to_owned()
                    } else {
                        text
                    };
                    return vec![ConsoleRequest::Kick { node, message }];
                }
                Purpose::EditUser {
                    id,
                    field,
                    mut values,
                } => {
                    values[field] = text;
                    if field + 1 < EDIT_FIELDS.len() {
                        let next = field + 1;
                        self.mode = Mode::Input {
                            prompt: format!("{}: ", EDIT_FIELDS[next]),
                            text: values[next].clone(),
                            purpose: Purpose::EditUser {
                                id,
                                field: next,
                                values,
                            },
                        };
                    } else {
                        self.mode = Mode::Users { selected: 0 };
                        let num = |s: &str| s.trim().parse::<u32>().ok();
                        let (Some(bbs), Some(files), Some(time)) =
                            (num(&values[0]), num(&values[1]), num(&values[2]))
                        else {
                            self.status = "Error: access and time must be numbers".into();
                            return Vec::new();
                        };
                        if bbs > 255 || files > 255 {
                            self.status = "Error: access levels go up to 255".into();
                            return Vec::new();
                        }
                        let password = Some(values[3].clone()).filter(|p| !p.is_empty());
                        return vec![
                            ConsoleRequest::UserSet {
                                id,
                                bbs_access: bbs as u8,
                                files_access: files as u8,
                                time_limit_minutes: time,
                                password,
                            },
                            ConsoleRequest::Users,
                        ];
                    }
                }
            },
            _ => {}
        }
        Vec::new()
    }

    fn key_chat(&mut self, key: KeyEvent) -> Vec<ConsoleRequest> {
        match key.code {
            KeyCode::Esc => vec![ConsoleRequest::ChatEnd],
            KeyCode::Enter => {
                newline(&mut self.chat_mine);
                vec![ConsoleRequest::ChatNewline]
            }
            KeyCode::Backspace => {
                backspace(&mut self.chat_mine);
                vec![ConsoleRequest::ChatBackspace]
            }
            KeyCode::Char(ch) => {
                push_text(&mut self.chat_mine, &ch.to_string());
                vec![ConsoleRequest::ChatText {
                    text: ch.to_string(),
                }]
            }
            _ => Vec::new(),
        }
    }

    fn key_users(&mut self, key: KeyEvent, selected: usize) -> Vec<ConsoleRequest> {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => self.mode = Mode::Nodes,
            KeyCode::Up => {
                self.mode = Mode::Users {
                    selected: selected.saturating_sub(1),
                }
            }
            KeyCode::Down => {
                let s = (selected + 1).min(self.users.len().saturating_sub(1));
                self.mode = Mode::Users { selected: s };
            }
            KeyCode::Enter | KeyCode::Char('e') | KeyCode::Char('E') => {
                if let Some(u) = self.users.get(selected) {
                    let values = [
                        u.bbs_access.to_string(),
                        u.files_access.to_string(),
                        u.time_limit_minutes.to_string(),
                        String::new(),
                    ];
                    self.status = format!("Editing {} (Enter moves on, ESC cancels)", u.name);
                    self.mode = Mode::Input {
                        prompt: format!("{}: ", EDIT_FIELDS[0]),
                        text: values[0].clone(),
                        purpose: Purpose::EditUser {
                            id: u.id,
                            field: 0,
                            values,
                        },
                    };
                }
            }
            _ => {}
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn typed(app: &mut App, s: &str) -> Vec<ConsoleRequest> {
        s.chars()
            .flat_map(|c| app.on_key(key(KeyCode::Char(c))))
            .collect()
    }

    fn row(node: u16, user: &str) -> NodeRow {
        NodeRow {
            node,
            user: Some(user.into()),
            activity: "main_menu".into(),
            transport: "telnet".into(),
        }
    }

    #[test]
    fn watch_toggles_and_output_renders() {
        let mut app = App::new();
        app.on_message(ConsoleMessage::Nodes {
            nodes: vec![row(1, "ALICE"), row(2, "BOB")],
        });
        app.on_key(key(KeyCode::Down));
        assert_eq!(
            app.on_key(key(KeyCode::Char('w'))),
            vec![ConsoleRequest::Watch { node: Some(2) }]
        );
        app.on_message(ConsoleMessage::Output {
            node: 2,
            data: b"\x1b[2;3Hhello".to_vec(),
        });
        app.on_message(ConsoleMessage::Output {
            node: 1,
            data: b"ignored".to_vec(),
        });
        assert!(app.screen.screen().contents().contains("hello"));
        assert!(!app.screen.screen().contents().contains("ignored"));
        assert_eq!(
            app.on_key(key(KeyCode::Char('w'))),
            vec![ConsoleRequest::Watch { node: None }]
        );
        // The watched node hanging up stops the watch.
        app.on_key(key(KeyCode::Char('w')));
        app.on_message(ConsoleMessage::Nodes {
            nodes: vec![row(1, "ALICE")],
        });
        assert_eq!(app.watching, None);
    }

    #[test]
    fn notice_and_kick_prompts() {
        let mut app = App::new();
        app.on_message(ConsoleMessage::Nodes {
            nodes: vec![row(1, "ALICE")],
        });
        app.on_key(key(KeyCode::Char('m')));
        typed(&mut app, "hi");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            vec![ConsoleRequest::Notice {
                node: 1,
                text: "hi".into()
            }]
        );
        app.on_key(key(KeyCode::Char('k')));
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            vec![ConsoleRequest::Kick {
                node: 1,
                message: "Goodbye.".into()
            }]
        );
        assert_eq!(app.mode, Mode::Nodes);
    }

    #[test]
    fn chat_round_trip() {
        let mut app = App::new();
        app.on_message(ConsoleMessage::Page {
            node: 1,
            name: "ALICE".into(),
        });
        assert_eq!(app.pages.len(), 1);
        app.on_message(ConsoleMessage::ChatOpened {
            node: 1,
            name: "ALICE".into(),
        });
        assert!(app.pages.is_empty());
        assert_eq!(
            typed(&mut app, "ok"),
            vec![
                ConsoleRequest::ChatText { text: "o".into() },
                ConsoleRequest::ChatText { text: "k".into() },
            ]
        );
        app.on_message(ConsoleMessage::ChatText { text: "hey".into() });
        app.on_message(ConsoleMessage::ChatNewline);
        assert_eq!(app.chat_theirs, vec!["hey", ""]);
        assert_eq!(app.chat_mine, vec!["ok"]);
        assert_eq!(app.on_key(key(KeyCode::Esc)), vec![ConsoleRequest::ChatEnd]);
        app.on_message(ConsoleMessage::ChatEnded);
        assert_eq!(app.mode, Mode::Nodes);
    }

    #[test]
    fn edit_user_walks_the_fields() {
        let mut app = App::new();
        app.on_message(ConsoleMessage::Users {
            users: vec![UserRow {
                id: 7,
                name: "BOB".into(),
                location: String::new(),
                bbs_access: 10,
                files_access: 10,
                time_limit_minutes: 60,
                total_calls: 3,
                last_call: None,
            }],
        });
        assert_eq!(app.mode, Mode::Users { selected: 0 });
        app.on_key(key(KeyCode::Enter));
        // BBS access: replace 10 with 50.
        app.on_key(key(KeyCode::Backspace));
        app.on_key(key(KeyCode::Backspace));
        typed(&mut app, "50");
        app.on_key(key(KeyCode::Enter));
        app.on_key(key(KeyCode::Enter)); // files unchanged
        app.on_key(key(KeyCode::Enter)); // time unchanged
        typed(&mut app, "pw");
        let reqs = app.on_key(key(KeyCode::Enter));
        assert_eq!(
            reqs[0],
            ConsoleRequest::UserSet {
                id: 7,
                bbs_access: 50,
                files_access: 10,
                time_limit_minutes: 60,
                password: Some("pw".into()),
            }
        );
        assert_eq!(reqs[1], ConsoleRequest::Users);
    }

    #[test]
    fn bad_numbers_are_refused() {
        let mut app = App::new();
        app.mode = Mode::Input {
            purpose: Purpose::EditUser {
                id: 1,
                field: 3,
                values: ["999".into(), "1".into(), "1".into(), String::new()],
            },
            prompt: String::new(),
            text: String::new(),
        };
        assert!(app.on_key(key(KeyCode::Enter)).is_empty());
        assert!(app.status.starts_with("Error"));
    }
}
