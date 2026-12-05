//! The node manager: the only shared mutable state. It owns the node table and routes
//! events between nodes (pages, chat) and from the sysop console. Everything goes
//! through message passing.

use std::sync::Arc;

use lantern_core::{NodeActivity, NodeNumber, NodeSummary};
use tokio::sync::{broadcast, mpsc, oneshot, Notify};

/// Who is on the other end of a chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatPeer {
    Node(NodeNumber, String),
    Sysop,
}

/// One keystroke-level item of chat traffic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatMsg {
    Text(String),
    Newline,
    Backspace,
    End,
}

/// The two halves of a chat link, from one side's point of view.
#[derive(Debug)]
pub struct ChatLink {
    pub peer: ChatPeer,
    pub tx: mpsc::UnboundedSender<ChatMsg>,
    pub rx: mpsc::UnboundedReceiver<ChatMsg>,
}

/// A pair of connected chat links: the first is side `a`'s (its peer is `b`).
pub fn chat_pair(a: ChatPeer, b: ChatPeer) -> (ChatLink, ChatLink) {
    let (tx_ab, rx_ab) = mpsc::unbounded_channel();
    let (tx_ba, rx_ba) = mpsc::unbounded_channel();
    (
        ChatLink {
            peer: b,
            tx: tx_ab,
            rx: rx_ba,
        },
        ChatLink {
            peer: a,
            tx: tx_ba,
            rx: rx_ab,
        },
    )
}

/// Something delivered to a node's inbox.
#[derive(Debug)]
pub enum NodeEvent {
    /// A one-line page or notice. `from_node` is `None` for the sysop console.
    Notice {
        from_node: Option<NodeNumber>,
        from: String,
        text: String,
    },
    /// Someone on another node would like to chat.
    ChatInvite { from_node: NodeNumber, from: String },
    /// A chat is starting: switch to chat mode with this link.
    ChatOpen(ChatLink),
    /// The node we invited declined.
    ChatDeclined { from: String },
}

/// Updates for the sysop console.
#[derive(Debug, Clone)]
pub enum ConsoleEvent {
    /// The node table changed.
    Nodes(Vec<NodeSummary>),
    /// A caller paged the sysop.
    Page { node: NodeNumber, name: String },
    /// Output a node sent to its caller (for watching a node).
    Output {
        node: NodeNumber,
        data: Arc<Vec<u8>>,
    },
}

struct Slot {
    user: Option<String>,
    activity: NodeActivity,
    transport: &'static str,
    inbox: mpsc::UnboundedSender<NodeEvent>,
    attention: Arc<Notify>,
    kick: mpsc::UnboundedSender<String>,
}

enum Cmd {
    Acquire {
        transport: &'static str,
        reply: oneshot::Sender<Option<Acquired>>,
    },
    Release(NodeNumber),
    Update {
        node: NodeNumber,
        user: Option<String>,
        activity: NodeActivity,
    },
    List {
        reply: oneshot::Sender<Vec<NodeSummary>>,
    },
    Send {
        node: NodeNumber,
        event: NodeEvent,
        reply: oneshot::Sender<Result<(), NodeEvent>>,
    },
    Kick {
        node: NodeNumber,
        message: String,
        reply: oneshot::Sender<bool>,
    },
}

struct Acquired {
    node: NodeNumber,
    inbox: mpsc::UnboundedReceiver<NodeEvent>,
    attention: Arc<Notify>,
    kick: mpsc::UnboundedReceiver<String>,
}

/// Handle to the node manager task. Cheap to clone.
#[derive(Clone)]
pub struct NodeManager {
    tx: mpsc::UnboundedSender<Cmd>,
    console: broadcast::Sender<ConsoleEvent>,
}

/// A node held by a session. Released automatically when dropped, so a crashed or
/// disconnected session always frees its node.
pub struct NodeLease {
    node: NodeNumber,
    mgr: NodeManager,
}

/// The receiving ends a session needs for its node.
pub struct NodeChannels {
    pub inbox: mpsc::UnboundedReceiver<NodeEvent>,
    pub attention: Arc<Notify>,
    pub kick: mpsc::UnboundedReceiver<String>,
}

impl NodeLease {
    pub fn number(&self) -> NodeNumber {
        self.node
    }

    pub fn update(&self, user: Option<String>, activity: NodeActivity) {
        let _ = self.mgr.tx.send(Cmd::Update {
            node: self.node,
            user,
            activity,
        });
    }
}

impl Drop for NodeLease {
    fn drop(&mut self) {
        let _ = self.mgr.tx.send(Cmd::Release(self.node));
    }
}

fn summaries(slots: &[Option<Slot>]) -> Vec<NodeSummary> {
    slots
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            s.as_ref().map(|s| NodeSummary {
                node: NodeNumber(i as u16 + 1),
                user: s.user.clone(),
                activity: s.activity,
                transport: s.transport,
            })
        })
        .collect()
}

fn slot_index(slots: &[Option<Slot>], node: NodeNumber) -> Option<usize> {
    let i = usize::from(node.0).checked_sub(1)?;
    slots.get(i).and_then(Option::as_ref).map(|_| i)
}

impl NodeManager {
    /// Start the manager task for `max` nodes.
    pub fn spawn(max: u16) -> NodeManager {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (console, _) = broadcast::channel(1024);
        let console_tx = console.clone();
        tokio::spawn(async move {
            let mut slots: Vec<Option<Slot>> = (0..max).map(|_| None).collect();
            while let Some(cmd) = rx.recv().await {
                let mut changed = false;
                match cmd {
                    Cmd::Acquire { transport, reply } => {
                        // Lowest free node, as callers expect node 1 first.
                        let acquired = slots.iter().position(Option::is_none).map(|i| {
                            let (inbox_tx, inbox) = mpsc::unbounded_channel();
                            let (kick_tx, kick) = mpsc::unbounded_channel();
                            let attention = Arc::new(Notify::new());
                            slots[i] = Some(Slot {
                                user: None,
                                activity: NodeActivity::LoggingIn,
                                transport,
                                inbox: inbox_tx,
                                attention: attention.clone(),
                                kick: kick_tx,
                            });
                            tracing::info!(node = i + 1, transport, "node in use");
                            Acquired {
                                node: NodeNumber(i as u16 + 1),
                                inbox,
                                attention,
                                kick,
                            }
                        });
                        changed = acquired.is_some();
                        let _ = reply.send(acquired);
                    }
                    Cmd::Release(node) => {
                        if let Some(i) = slot_index(&slots, node) {
                            slots[i] = None;
                            tracing::info!(%node, "node free");
                            changed = true;
                        }
                    }
                    Cmd::Update {
                        node,
                        user,
                        activity,
                    } => {
                        if let Some(s) = slot_index(&slots, node).and_then(|i| slots[i].as_mut()) {
                            s.user = user;
                            s.activity = activity;
                            changed = true;
                        }
                    }
                    Cmd::List { reply } => {
                        let _ = reply.send(summaries(&slots));
                    }
                    Cmd::Send { node, event, reply } => {
                        let r = match slot_index(&slots, node).and_then(|i| slots[i].as_ref()) {
                            Some(s) => match s.inbox.send(event) {
                                Ok(()) => {
                                    s.attention.notify_one();
                                    Ok(())
                                }
                                Err(e) => Err(e.0),
                            },
                            None => Err(event),
                        };
                        let _ = reply.send(r);
                    }
                    Cmd::Kick {
                        node,
                        message,
                        reply,
                    } => {
                        let ok = slot_index(&slots, node)
                            .and_then(|i| slots[i].as_ref())
                            .is_some_and(|s| s.kick.send(message).is_ok());
                        let _ = reply.send(ok);
                    }
                }
                if changed {
                    let _ = console_tx.send(ConsoleEvent::Nodes(summaries(&slots)));
                }
            }
        });
        NodeManager { tx, console }
    }

    /// Claim the lowest free node, or `None` if every node is busy.
    pub async fn acquire(&self, transport: &'static str) -> Option<(NodeLease, NodeChannels)> {
        let (reply, rx) = oneshot::channel();
        self.tx.send(Cmd::Acquire { transport, reply }).ok()?;
        let a = rx.await.ok()??;
        Some((
            NodeLease {
                node: a.node,
                mgr: self.clone(),
            },
            NodeChannels {
                inbox: a.inbox,
                attention: a.attention,
                kick: a.kick,
            },
        ))
    }

    /// Nodes currently in use.
    pub async fn list(&self) -> Vec<NodeSummary> {
        let (reply, rx) = oneshot::channel();
        if self.tx.send(Cmd::List { reply }).is_err() {
            return Vec::new();
        }
        rx.await.unwrap_or_default()
    }

    /// Deliver an event to a node. Gives the event back if the node isn't in use.
    pub async fn send(&self, node: NodeNumber, event: NodeEvent) -> Result<(), NodeEvent> {
        let (reply, rx) = oneshot::channel();
        if let Err(mpsc::error::SendError(cmd)) = self.tx.send(Cmd::Send { node, event, reply }) {
            return match cmd {
                Cmd::Send { event, .. } => Err(event),
                _ => Ok(()),
            };
        }
        rx.await.unwrap_or(Ok(()))
    }

    /// Disconnect a node's caller with a message. False if the node isn't in use.
    pub async fn kick(&self, node: NodeNumber, message: String) -> bool {
        let (reply, rx) = oneshot::channel();
        if self
            .tx
            .send(Cmd::Kick {
                node,
                message,
                reply,
            })
            .is_err()
        {
            return false;
        }
        rx.await.unwrap_or(false)
    }

    /// Updates for the sysop console.
    pub fn console_events(&self) -> broadcast::Receiver<ConsoleEvent> {
        self.console.subscribe()
    }

    /// Publish something for the sysop console (pages, node output).
    pub fn to_console(&self, event: ConsoleEvent) {
        let _ = self.console.send(event);
    }

    /// Whether any sysop console is listening.
    pub fn console_connected(&self) -> bool {
        self.console.receiver_count() > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn nodes_are_allocated_lowest_first_and_released_on_drop() {
        let mgr = NodeManager::spawn(2);
        let (a, _ca) = mgr.acquire("telnet").await.unwrap();
        let (b, _cb) = mgr.acquire("ssh").await.unwrap();
        assert_eq!((a.number(), b.number()), (NodeNumber(1), NodeNumber(2)));
        assert!(mgr.acquire("telnet").await.is_none());
        drop(a);
        let (c, _cc) = mgr.acquire("telnet").await.unwrap();
        assert_eq!(c.number(), NodeNumber(1));
        c.update(Some("ALICE".into()), NodeActivity::MainMenu);
        let list = mgr.list().await;
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].user.as_deref(), Some("ALICE"));
        assert_eq!(list[1].activity, NodeActivity::LoggingIn);
        assert_eq!(list[1].transport, "ssh");
    }

    #[tokio::test]
    async fn events_reach_the_node_and_raise_attention() {
        let mgr = NodeManager::spawn(2);
        let (a, mut chans) = mgr.acquire("telnet").await.unwrap();
        let ev = NodeEvent::Notice {
            from_node: None,
            from: "SYSOP".into(),
            text: "hi".into(),
        };
        mgr.send(a.number(), ev).await.unwrap();
        // A stored permit means notified() completes immediately.
        tokio::time::timeout(
            std::time::Duration::from_millis(100),
            chans.attention.notified(),
        )
        .await
        .unwrap();
        assert!(matches!(
            chans.inbox.recv().await,
            Some(NodeEvent::Notice { .. })
        ));
        // Unused node: the event comes back.
        let ev = NodeEvent::ChatDeclined { from: "x".into() };
        assert!(mgr.send(NodeNumber(2), ev).await.is_err());
        assert!(mgr.kick(a.number(), "bye".into()).await);
        assert_eq!(chans.kick.recv().await.as_deref(), Some("bye"));
    }

    #[tokio::test]
    async fn console_sees_node_changes() {
        let mgr = NodeManager::spawn(2);
        let mut events = mgr.console_events();
        assert!(mgr.console_connected());
        let (_a, _c) = mgr.acquire("telnet").await.unwrap();
        match events.recv().await.unwrap() {
            ConsoleEvent::Nodes(list) => assert_eq!(list.len(), 1),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn chat_pairs_cross_over() {
        let (a, mut b) = chat_pair(ChatPeer::Node(NodeNumber(1), "A".into()), ChatPeer::Sysop);
        let mut a = a;
        assert_eq!(a.peer, ChatPeer::Sysop);
        a.tx.send(ChatMsg::Text("x".into())).unwrap();
        assert_eq!(b.rx.try_recv().unwrap(), ChatMsg::Text("x".into()));
        b.tx.send(ChatMsg::End).unwrap();
        assert_eq!(a.rx.try_recv().unwrap(), ChatMsg::End);
    }
}
