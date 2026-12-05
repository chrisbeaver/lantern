//! Pages, chat invitations and split-screen chat (node-to-node and with the sysop).
//!
//! Events for a node arrive in its inbox at any time; they're shown when the caller is
//! at a command prompt (the prompt arms the terminal's attention signal), as notices
//! appear "at the next prompt" in the reference.

use std::time::Duration;

use lantern_core::{NodeActivity, NodeNumber};
use lantern_term::{Key, TermError};
use tokio::time::Instant;

use super::messages::user;
use super::ui;
use super::{Caller, FlowResult};
use crate::nodes::{chat_pair, ChatLink, ChatMsg, ChatPeer, ConsoleEvent, NodeEvent};

/// How long to wait for the sysop or another node to answer.
const PAGE_WAIT: Duration = Duration::from_secs(45);

fn peer_name(c: &Caller, peer: &ChatPeer) -> String {
    match peer {
        ChatPeer::Node(_, name) => name.clone(),
        ChatPeer::Sysop => c.s("chat.sysop_name"),
    }
}

/// Show anything waiting in the inbox. Called at command prompts.
pub async fn handle_events(c: &mut Caller) -> FlowResult<()> {
    while let Ok(event) = c.inbox.try_recv() {
        match event {
            NodeEvent::Notice {
                from_node,
                from,
                text,
            } => {
                c.term.newline();
                let head = match from_node {
                    Some(n) => c.f(
                        "chat.notice_from",
                        &[("name", &from), ("node", &n.to_string())],
                    ),
                    None => c.s("chat.notice_sysop"),
                };
                c.sayln(&head);
                let line = c.f("chat.notice_text", &[("text", &text)]);
                c.sayln(&line);
                c.term.newline();
                c.press_enter().await?;
            }
            NodeEvent::ChatInvite { from_node, from } => {
                c.term.newline();
                let theme = c.app.theme.clone();
                let q = c.f(
                    "chat.invite",
                    &[("name", &from), ("node", &from_node.to_string())],
                );
                if ui::yes_no(c, &q, theme.normal, true).await? {
                    let me = ChatPeer::Node(c.lease.number(), user(c)?.name);
                    let them = ChatPeer::Node(from_node, from.clone());
                    let (mine, theirs) = chat_pair(me, them);
                    if c.app
                        .nodes
                        .send(from_node, NodeEvent::ChatOpen(theirs))
                        .await
                        .is_ok()
                    {
                        chat(c, mine).await?;
                    } else {
                        let msg = c.f("chat.gone", &[("name", &from)]);
                        c.sayln(&msg);
                    }
                } else {
                    let me = user(c)?.name;
                    let _ = c
                        .app
                        .nodes
                        .send(from_node, NodeEvent::ChatDeclined { from: me })
                        .await;
                }
            }
            NodeEvent::ChatOpen(link) => chat(c, link).await?,
            NodeEvent::ChatDeclined { from } => {
                let msg = c.f("chat.declined", &[("name", &from)]);
                c.term.newline();
                c.sayln(&msg);
            }
        }
    }
    Ok(())
}

/// The node list shared by Who and Chat: nodes in use with what they're doing, free
/// nodes, and whether the sysop can be paged. Returns the list.
pub async fn print_nodes(c: &mut Caller) -> Vec<lantern_core::NodeSummary> {
    let theme = c.app.theme.clone();
    let nodes = c.app.nodes.list().await;
    c.term.newline();
    let line = c.f("who.active", &[("count", &nodes.len().to_string())]);
    c.sayln(&line);
    c.term.newline();
    for n in &nodes {
        let name = n.user.clone().unwrap_or_else(|| c.s("who.no_name"));
        let activity = c.s(&format!("activity.{}", n.activity.key()));
        let line = c.f(
            "who.node",
            &[("node", &format!("{:>2}", n.node)), ("name", &name)],
        );
        let used = lantern_term::markup::visible_len(&theme, &line);
        c.say(&line);
        // Activity in a column of its own, as in the reference.
        c.term.put(
            theme.normal,
            &" ".repeat(50usize.saturating_sub(used).max(2)),
        );
        c.term.put(theme.command, &activity);
        c.term.newline();
    }
    c.term.newline();
    let free = usize::from(c.app.config.nodes.max).saturating_sub(nodes.len());
    let line = c.f("who.free", &[("count", &free.to_string())]);
    c.sayln(&line);
    c.term.newline();
    let sysop = if c.app.nodes.console_connected() {
        c.s("who.sysop_here")
    } else {
        c.s("who.sysop_away")
    };
    c.sayln(&sysop);
    nodes
}

/// The Chat command: list who's on, then invite a node or page the sysop.
pub async fn command(c: &mut Caller) -> FlowResult<()> {
    let area = super::messages::area_name(c, "");
    let title = c.s("chat.title");
    c.header(&title, &area);
    let me = c.lease.number();
    let nodes = print_nodes(c).await;
    c.term.newline();
    let prompt = c.s("chat.prompt");
    let answer = ui::ask(c, &prompt, 3).await?;
    if answer.is_empty() {
        return Ok(());
    }
    let Ok(target) = answer.parse::<u16>() else {
        return Ok(());
    };
    let name = user(c)?.name;
    if target == 0 {
        if !c.app.nodes.console_connected() {
            let msg = c.s("chat.sysop_away");
            c.sayln(&msg);
            return Ok(());
        }
        c.app
            .nodes
            .to_console(ConsoleEvent::Page { node: me, name });
    } else {
        let target = NodeNumber(target);
        if target == me {
            let msg = c.s("chat.self");
            c.sayln(&msg);
            return Ok(());
        }
        let logged_in = nodes.iter().any(|n| n.node == target && n.user.is_some());
        let invite = NodeEvent::ChatInvite {
            from_node: me,
            from: name,
        };
        if !logged_in || c.app.nodes.send(target, invite).await.is_err() {
            let msg = c.f("chat.no_node", &[("node", &target.to_string())]);
            c.sayln(&msg);
            return Ok(());
        }
    }
    wait_for_answer(c).await
}

/// "Paging..." with a dot a second until a chat opens, a decline arrives, the caller
/// presses ESC, or we give up.
async fn wait_for_answer(c: &mut Caller) -> FlowResult<()> {
    let paging = c.s("chat.paging");
    c.say(&paging);
    let deadline = Instant::now() + PAGE_WAIT;
    let was = c.term.arm_attention(true);
    let result = loop {
        if Instant::now() >= deadline {
            c.term.newline();
            let msg = c.s("chat.no_answer");
            c.sayln(&msg);
            break Ok(());
        }
        match c.term.read_key_timeout(Duration::from_secs(1)).await {
            Ok(Some(Key::Esc)) => {
                c.term.newline();
                break Ok(());
            }
            Ok(Some(_)) => {}
            Ok(None) => c.term.print("."),
            Err(TermError::Attention) => {
                // Only a chat opening or a refusal ends the wait; other events wait.
                match c.inbox.try_recv() {
                    Ok(NodeEvent::ChatOpen(link)) => {
                        c.term.arm_attention(was);
                        return chat(c, link).await;
                    }
                    Ok(NodeEvent::ChatDeclined { from }) => {
                        c.term.newline();
                        let msg = c.f("chat.declined", &[("name", &from)]);
                        c.sayln(&msg);
                        break Ok(());
                    }
                    Ok(other) => {
                        // Put it back in front for the next prompt by handling it then.
                        c.term.arm_attention(was);
                        c.term.newline();
                        handle_one(c, other).await?;
                        return Ok(());
                    }
                    Err(_) => {}
                }
            }
            Err(e) => {
                c.term.arm_attention(was);
                return Err(e.into());
            }
        }
    };
    c.term.arm_attention(was);
    result
}

async fn handle_one(c: &mut Caller, event: NodeEvent) -> FlowResult<()> {
    // Re-queue is awkward with a receiver; handle notices inline instead.
    match event {
        NodeEvent::Notice {
            from_node,
            from,
            text,
        } => {
            let head = match from_node {
                Some(n) => c.f(
                    "chat.notice_from",
                    &[("name", &from), ("node", &n.to_string())],
                ),
                None => c.s("chat.notice_sysop"),
            };
            c.sayln(&head);
            let line = c.f("chat.notice_text", &[("text", &text)]);
            c.sayln(&line);
        }
        NodeEvent::ChatInvite { from_node, .. } => {
            let me = user(c)?.name;
            let _ = c
                .app
                .nodes
                .send(from_node, NodeEvent::ChatDeclined { from: me })
                .await;
        }
        NodeEvent::ChatOpen(link) => chat(c, link).await?,
        NodeEvent::ChatDeclined { .. } => {}
    }
    Ok(())
}

/// One half of the split screen.
struct Pane {
    top: u16,
    bottom: u16,
    row: u16,
    col: u16,
}

const PANE_WIDTH: u16 = 79;

impl Pane {
    fn new(top: u16, bottom: u16) -> Pane {
        Pane {
            top,
            bottom,
            row: top,
            col: 1,
        }
    }

    fn clear(&mut self, c: &mut Caller) {
        for r in self.top..=self.bottom {
            c.term.goto(r, 1);
            c.term.clear_eol();
        }
        self.row = self.top;
        self.col = 1;
    }

    fn newline(&mut self, c: &mut Caller) {
        self.row += 1;
        self.col = 1;
        if self.row > self.bottom {
            self.clear(c);
        }
    }

    fn text(&mut self, c: &mut Caller, attr: lantern_term::Attr, s: &str) {
        c.term.goto(self.row, self.col);
        for ch in s.chars() {
            if self.col > PANE_WIDTH {
                self.newline(c);
                c.term.goto(self.row, self.col);
            }
            let mut b = [0u8; 4];
            c.term.put(attr, ch.encode_utf8(&mut b));
            self.col += 1;
        }
    }

    fn backspace(&mut self, c: &mut Caller) {
        if self.col > 1 {
            self.col -= 1;
            c.term.goto(self.row, self.col);
            c.term.print(" ");
        }
    }

    fn park(&self, c: &mut Caller) {
        c.term.goto(self.row, self.col);
    }
}

fn draw_divider(c: &mut Caller, row: u16, me: &str, them: &str, started: Instant) {
    let mins = (started.elapsed().as_secs() / 60).to_string();
    let left = c.f("chat.divider", &[("me", me), ("them", them)]);
    let right = c.f("chat.elapsed", &[("minutes", &mins)]);
    let theme = c.app.theme.clone();
    let width = usize::from(c.term.info().width.clamp(40, 80)) - 1;
    let l = lantern_term::markup::plain(&theme, &left);
    let r = lantern_term::markup::plain(&theme, &right);
    let pad = width.saturating_sub(l.chars().count() + r.chars().count());
    c.term.goto(row, 1);
    c.term
        .put(theme.inverse, &format!("{l}{}{r}", " ".repeat(pad)));
    c.term.color(theme.normal);
}

/// Split-screen chat: your typing above the divider, theirs below. ESC ends it for both.
pub async fn chat(c: &mut Caller, mut link: ChatLink) -> FlowResult<()> {
    let theme = c.app.theme.clone();
    let me = user(c)?.name;
    let them = peer_name(c, &link.peer);
    let activity_before = NodeActivity::MainMenu;
    c.set_activity(NodeActivity::Chatting);
    tracing::info!(node = %c.lease.number(), peer = %them, "chat started");

    let height = c.term.info().height.clamp(10, 60);
    let divider = height / 2 + 1;
    c.term.clear_screen();
    let started = Instant::now();
    draw_divider(c, divider, &me, &them, started);
    let mut minutes_shown = 0;
    let mut mine = Pane::new(1, divider - 1);
    let mut theirs = Pane::new(divider + 1, height);
    mine.park(c);

    let end = loop {
        c.term.flush().await?;
        tokio::select! {
            key = c.term.read_key() => {
                match key? {
                    Key::Esc => {
                        let _ = link.tx.send(ChatMsg::End);
                        break None;
                    }
                    Key::Enter => {
                        mine.newline(c);
                        let _ = link.tx.send(ChatMsg::Newline);
                    }
                    Key::Backspace => {
                        mine.backspace(c);
                        let _ = link.tx.send(ChatMsg::Backspace);
                    }
                    Key::Char(ch) => {
                        let s = ch.to_string();
                        mine.text(c, theme.input, &s);
                        if link.tx.send(ChatMsg::Text(s)).is_err() {
                            break Some(them.clone());
                        }
                    }
                    _ => {}
                }
                mine.park(c);
            }
            msg = link.rx.recv() => {
                match msg {
                    Some(ChatMsg::Text(s)) => theirs.text(c, theme.special, &s),
                    Some(ChatMsg::Newline) => theirs.newline(c),
                    Some(ChatMsg::Backspace) => theirs.backspace(c),
                    Some(ChatMsg::End) | None => break Some(them.clone()),
                }
                // The divider only changes when the chat clock ticks over.
                let minutes = started.elapsed().as_secs() / 60;
                if minutes != minutes_shown {
                    minutes_shown = minutes;
                    draw_divider(c, divider, &me, &them, started);
                }
                mine.park(c);
            }
        }
    };
    c.term.goto(height, 1);
    c.term.newline();
    if let Some(name) = end {
        let msg = c.f("chat.left", &[("name", &name)]);
        c.sayln(&msg);
    }
    tracing::info!(node = %c.lease.number(), "chat ended");
    c.set_activity(activity_before);
    Ok(())
}
