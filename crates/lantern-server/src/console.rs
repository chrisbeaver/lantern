//! Server side of the sysop console socket.
//!
//! One task per connected console. Requests arrive as JSON lines; replies and updates go
//! back the same way. Access control is the socket's file permissions (mode 0660, group
//! `lantern` in production).

use std::path::Path;
use std::sync::Arc;

use anyhow::Context;
use lantern_core::console::{ConsoleMessage, ConsoleRequest, NodeRow, UserRow};
use lantern_core::{AccessLevel, NodeNumber, NodeSummary, UserId};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{broadcast, mpsc};

use crate::app::{App, VERSION};
use crate::nodes::{chat_pair, ChatLink, ChatMsg, ChatPeer, ConsoleEvent, NodeEvent};

/// Longest request line accepted (guards memory against a misbehaving client).
const MAX_LINE: usize = 64 * 1024;

pub fn bind(path: &Path) -> anyhow::Result<UnixListener> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    // A socket left behind by an earlier run.
    if path.exists() {
        std::fs::remove_file(path).with_context(|| format!("removing stale {}", path.display()))?;
    }
    let listener =
        UnixListener::bind(path).with_context(|| format!("binding {}", path.display()))?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660))?;
    }
    Ok(listener)
}

pub async fn serve(app: Arc<App>, listener: UnixListener) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let app = app.clone();
                tokio::spawn(async move {
                    tracing::info!("sysop console connected");
                    if let Err(e) = handle(app, stream).await {
                        tracing::debug!(error = %e, "sysop console error");
                    }
                    tracing::info!("sysop console disconnected");
                });
            }
            Err(e) => {
                tracing::warn!(error = %e, "console accept failed");
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        }
    }
}

fn rows(nodes: &[NodeSummary]) -> Vec<NodeRow> {
    nodes
        .iter()
        .map(|n| NodeRow {
            node: n.node.0,
            user: n.user.clone(),
            activity: n.activity.key().to_owned(),
            transport: n.transport.to_owned(),
        })
        .collect()
}

struct Console {
    app: Arc<App>,
    out: mpsc::UnboundedSender<ConsoleMessage>,
    watching: Option<NodeNumber>,
    /// The sysop's end of a chat in progress.
    chat: Option<mpsc::UnboundedSender<ChatMsg>>,
}

async fn handle(app: Arc<App>, stream: UnixStream) -> anyhow::Result<()> {
    let (r, mut w) = stream.into_split();
    let (out, mut out_rx) = mpsc::unbounded_channel::<ConsoleMessage>();
    // Writer task: everything to the console goes through one channel.
    let writer = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            let Ok(mut line) = serde_json::to_vec(&msg) else {
                continue;
            };
            line.push(b'\n');
            if w.write_all(&line).await.is_err() {
                break;
            }
        }
    });

    let mut events = app.nodes.console_events();
    let mut con = Console {
        app: app.clone(),
        out: out.clone(),
        watching: None,
        chat: None,
    };
    let _ = out.send(ConsoleMessage::Welcome {
        bbs: app.config.bbs.name.clone(),
        version: VERSION.to_owned(),
        max_nodes: app.config.nodes.max,
    });
    let _ = out.send(ConsoleMessage::Nodes {
        nodes: rows(&app.nodes.list().await),
    });

    let mut lines = BufReader::new(r);
    let mut buf = Vec::new();
    loop {
        tokio::select! {
            n = lines.read_until(b'\n', &mut buf) => {
                let n = n?;
                if n == 0 {
                    break;
                }
                if buf.len() > MAX_LINE {
                    anyhow::bail!("console request too long");
                }
                match serde_json::from_slice::<ConsoleRequest>(&buf) {
                    Ok(req) => con.request(req).await,
                    Err(e) => {
                        let _ = out.send(ConsoleMessage::Error { message: format!("bad request: {e}") });
                    }
                }
                buf.clear();
            }
            ev = events.recv() => match ev {
                Ok(ConsoleEvent::Nodes(list)) => {
                    let _ = out.send(ConsoleMessage::Nodes { nodes: rows(&list) });
                }
                Ok(ConsoleEvent::Page { node, name }) => {
                    let _ = out.send(ConsoleMessage::Page { node: node.0, name });
                }
                Ok(ConsoleEvent::Output { node, data }) => {
                    if con.watching == Some(node) {
                        let _ = out.send(ConsoleMessage::Output { node: node.0, data: data.to_vec() });
                    }
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::debug!(n, "console fell behind");
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
        }
    }
    if let Some(chat) = con.chat.take() {
        let _ = chat.send(ChatMsg::End);
    }
    drop(out);
    let _ = writer.await;
    Ok(())
}

impl Console {
    fn reply(&self, msg: ConsoleMessage) {
        let _ = self.out.send(msg);
    }

    fn ok(&self, message: impl Into<String>) {
        self.reply(ConsoleMessage::Ok {
            message: message.into(),
        });
    }

    fn error(&self, message: impl Into<String>) {
        self.reply(ConsoleMessage::Error {
            message: message.into(),
        });
    }

    async fn request(&mut self, req: ConsoleRequest) {
        match req {
            ConsoleRequest::Watch { node } => {
                self.watching = node.map(NodeNumber);
                self.ok(match node {
                    Some(n) => format!("watching node {n}"),
                    None => "stopped watching".into(),
                });
            }
            ConsoleRequest::Kick { node, message } => {
                if self.app.nodes.kick(NodeNumber(node), message).await {
                    tracing::info!(node, "sysop kicked caller");
                    self.ok(format!("node {node} disconnected"));
                } else {
                    self.error(format!("node {node} isn't in use"));
                }
            }
            ConsoleRequest::Notice { node, text } => {
                let ev = NodeEvent::Notice {
                    from_node: None,
                    from: "SYSOP".into(),
                    text,
                };
                match self.app.nodes.send(NodeNumber(node), ev).await {
                    Ok(()) => self.ok(format!("message sent to node {node}")),
                    Err(_) => self.error(format!("node {node} isn't in use")),
                }
            }
            ConsoleRequest::ChatStart { node } => self.start_chat(NodeNumber(node)).await,
            ConsoleRequest::ChatText { text } => self.chat_send(ChatMsg::Text(text)),
            ConsoleRequest::ChatNewline => self.chat_send(ChatMsg::Newline),
            ConsoleRequest::ChatBackspace => self.chat_send(ChatMsg::Backspace),
            ConsoleRequest::ChatEnd => {
                self.chat_send(ChatMsg::End);
                self.chat = None;
                self.reply(ConsoleMessage::ChatEnded);
            }
            ConsoleRequest::Users => match self.app.store.users().await {
                Ok(users) => self.reply(ConsoleMessage::Users {
                    users: users
                        .into_iter()
                        .map(|u| UserRow {
                            id: u.id.0,
                            name: u.name,
                            location: u.location,
                            bbs_access: u.access.bbs,
                            files_access: u.access.files,
                            time_limit_minutes: u.time_limit_minutes,
                            total_calls: u.total_calls,
                            last_call: u.last_call.map(|t| t.to_rfc3339()),
                        })
                        .collect(),
                }),
                Err(e) => self.error(e.to_string()),
            },
            ConsoleRequest::UserSet {
                id,
                bbs_access,
                files_access,
                time_limit_minutes,
                password,
            } => {
                let store = &self.app.store;
                let access = AccessLevel {
                    bbs: bbs_access,
                    files: files_access,
                };
                let mut r = store
                    .set_access(UserId(id), access, time_limit_minutes)
                    .await;
                if r.is_ok() {
                    if let Some(pw) = password.filter(|p| !p.is_empty()) {
                        r = store.set_password(UserId(id), &pw).await;
                    }
                }
                match r {
                    Ok(()) => {
                        tracing::info!(user = id, "sysop updated user");
                        self.ok("user updated");
                    }
                    Err(e) => self.error(e.to_string()),
                }
            }
        }
    }

    fn chat_send(&mut self, msg: ChatMsg) {
        if let Some(tx) = &self.chat {
            if tx.send(msg).is_err() {
                self.chat = None;
                self.reply(ConsoleMessage::ChatEnded);
            }
        }
    }

    async fn start_chat(&mut self, node: NodeNumber) {
        let nodes = self.app.nodes.list().await;
        let Some(name) = nodes
            .iter()
            .find(|n| n.node == node)
            .and_then(|n| n.user.clone())
        else {
            self.error(format!("nobody is signed in on node {node}"));
            return;
        };
        if let Some(old) = self.chat.take() {
            let _ = old.send(ChatMsg::End);
        }
        let (sysop_side, node_side) =
            chat_pair(ChatPeer::Sysop, ChatPeer::Node(node, name.clone()));
        if self
            .app
            .nodes
            .send(node, NodeEvent::ChatOpen(node_side))
            .await
            .is_err()
        {
            self.error(format!("node {node} isn't in use"));
            return;
        }
        let ChatLink { tx, mut rx, .. } = sysop_side;
        self.chat = Some(tx);
        self.reply(ConsoleMessage::ChatOpened { node: node.0, name });
        // Forward the caller's typing to the console.
        let out = self.out.clone();
        tokio::spawn(async move {
            while let Some(m) = rx.recv().await {
                let msg = match m {
                    ChatMsg::Text(text) => ConsoleMessage::ChatText { text },
                    ChatMsg::Newline => ConsoleMessage::ChatNewline,
                    ChatMsg::Backspace => ConsoleMessage::ChatBackspace,
                    ChatMsg::End => break,
                };
                if out.send(msg).is_err() {
                    return;
                }
            }
            let _ = out.send(ConsoleMessage::ChatEnded);
        });
    }
}
