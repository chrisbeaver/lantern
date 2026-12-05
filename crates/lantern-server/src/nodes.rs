//! The node manager: the only shared mutable state. It owns the node table and is reached
//! through message passing.

use lantern_core::{NodeActivity, NodeNumber, NodeSummary};
use tokio::sync::{mpsc, oneshot};

#[derive(Debug, Clone)]
struct Slot {
    user: Option<String>,
    activity: NodeActivity,
    transport: &'static str,
}

enum Cmd {
    Acquire {
        transport: &'static str,
        reply: oneshot::Sender<Option<NodeNumber>>,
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
}

/// Handle to the node manager task. Cheap to clone.
#[derive(Clone)]
pub struct NodeManager {
    tx: mpsc::UnboundedSender<Cmd>,
}

/// A node held by a session. Released automatically when dropped, so a crashed or
/// disconnected session always frees its node.
pub struct NodeLease {
    node: NodeNumber,
    mgr: NodeManager,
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

impl NodeManager {
    /// Start the manager task for `max` nodes.
    pub fn spawn(max: u16) -> NodeManager {
        let (tx, mut rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut slots: Vec<Option<Slot>> = vec![None; usize::from(max)];
            while let Some(cmd) = rx.recv().await {
                match cmd {
                    Cmd::Acquire { transport, reply } => {
                        // Lowest free node, as callers expect node 1 first.
                        let free = slots.iter().position(Option::is_none);
                        if let Some(i) = free {
                            slots[i] = Some(Slot {
                                user: None,
                                activity: NodeActivity::LoggingIn,
                                transport,
                            });
                            tracing::info!(node = i + 1, transport, "node in use");
                        }
                        let _ = reply.send(free.map(|i| NodeNumber(i as u16 + 1)));
                    }
                    Cmd::Release(node) => {
                        if let Some(slot) = slots.get_mut(usize::from(node.0).saturating_sub(1)) {
                            if slot.take().is_some() {
                                tracing::info!(%node, "node free");
                            }
                        }
                    }
                    Cmd::Update {
                        node,
                        user,
                        activity,
                    } => {
                        if let Some(Some(slot)) =
                            slots.get_mut(usize::from(node.0).saturating_sub(1))
                        {
                            slot.user = user;
                            slot.activity = activity;
                        }
                    }
                    Cmd::List { reply } => {
                        let list = slots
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
                            .collect();
                        let _ = reply.send(list);
                    }
                }
            }
        });
        NodeManager { tx }
    }

    /// Claim the lowest free node, or `None` if every node is busy.
    pub async fn acquire(&self, transport: &'static str) -> Option<NodeLease> {
        let (reply, rx) = oneshot::channel();
        self.tx.send(Cmd::Acquire { transport, reply }).ok()?;
        let node = rx.await.ok()??;
        Some(NodeLease {
            node,
            mgr: self.clone(),
        })
    }

    /// Nodes currently in use.
    pub async fn list(&self) -> Vec<NodeSummary> {
        let (reply, rx) = oneshot::channel();
        if self.tx.send(Cmd::List { reply }).is_err() {
            return Vec::new();
        }
        rx.await.unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn nodes_are_allocated_lowest_first_and_released_on_drop() {
        let mgr = NodeManager::spawn(2);
        let a = mgr.acquire("telnet").await.unwrap();
        let b = mgr.acquire("ssh").await.unwrap();
        assert_eq!((a.number(), b.number()), (NodeNumber(1), NodeNumber(2)));
        assert!(mgr.acquire("telnet").await.is_none());
        drop(a);
        let c = mgr.acquire("telnet").await.unwrap();
        assert_eq!(c.number(), NodeNumber(1));
        c.update(Some("ALICE".into()), NodeActivity::MainMenu);
        let list = mgr.list().await;
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].user.as_deref(), Some("ALICE"));
        assert_eq!(list[1].activity, NodeActivity::LoggingIn);
    }
}
