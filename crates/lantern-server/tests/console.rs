//! Phase 3: the sysop console socket end to end.

#![allow(clippy::unwrap_used, clippy::expect_used)] // test code may panic

mod common;

use std::time::{Duration, Instant};

use common::{Caller, Server};
use lantern_core::console::{ConsoleMessage, ConsoleRequest};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::UnixStream;

struct Console {
    lines: tokio::io::Lines<BufReader<OwnedReadHalf>>,
    w: OwnedWriteHalf,
}

impl Console {
    async fn connect(server: &Server) -> Console {
        let s = UnixStream::connect(server.socket_path()).await.unwrap();
        let (r, w) = s.into_split();
        Console {
            lines: BufReader::new(r).lines(),
            w,
        }
    }

    async fn send(&mut self, req: ConsoleRequest) {
        let mut line = serde_json::to_vec(&req).unwrap();
        line.push(b'\n');
        self.w.write_all(&line).await.unwrap();
    }

    /// Next message matching `pred`, skipping others.
    async fn wait<F: Fn(&ConsoleMessage) -> bool>(
        &mut self,
        what: &str,
        pred: F,
    ) -> ConsoleMessage {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = tokio::time::timeout(left, self.lines.next_line())
                .await
                .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
                .unwrap()
                .expect("console socket closed");
            let msg: ConsoleMessage = serde_json::from_str(&line).unwrap();
            if pred(&msg) {
                return msg;
            }
        }
    }

    /// Collect watched output until it contains `text`.
    async fn wait_output(&mut self, text: &str) {
        let mut seen = Vec::new();
        let needle = text.as_bytes();
        self.wait(text, |m| {
            if let ConsoleMessage::Output { data, .. } = m {
                // Pred can't mutate; check this chunk plus what we had.
                let mut all = seen.clone();
                all.extend_from_slice(data);
                all.windows(needle.len()).any(|w| w == needle)
            } else {
                false
            }
        })
        .await;
        seen.clear();
    }
}

async fn login(c: &mut Caller, name: &str, password: &str) {
    c.expect("to sign up").await;
    c.send(&format!("{name}\r")).await;
    c.expect("Password:").await;
    c.send(&format!("{password}\r")).await;
    c.expect("to go on").await;
    c.send("\r").await;
    loop {
        match c
            .expect_any(&[
                "Command:",
                "Read your new mail now?",
                "Look for new messages now?",
            ])
            .await
        {
            0 => return,
            _ => c.send("n").await,
        }
    }
}

#[tokio::test]
async fn sysop_watches_messages_chats_and_kicks() {
    let server = Server::start("");
    server.adduser("ALICE", "alice-pass", false);
    let mut con = Console::connect(&server).await;
    con.wait("welcome", |m| matches!(m, ConsoleMessage::Welcome { .. }))
        .await;
    con.wait(
        "empty node list",
        |m| matches!(m, ConsoleMessage::Nodes { nodes } if nodes.is_empty()),
    )
    .await;

    let mut alice = Caller::connect(server.telnet).await;
    con.wait(
        "node 1 in use",
        |m| matches!(m, ConsoleMessage::Nodes { nodes } if nodes.len() == 1),
    )
    .await;
    login(&mut alice, "alice", "alice-pass").await;
    con.wait("ALICE at the menu", |m| {
        matches!(m, ConsoleMessage::Nodes { nodes }
            if nodes[0].user.as_deref() == Some("ALICE") && nodes[0].activity == "main_menu")
    })
    .await;

    // Watch node 1: Alice's screen comes through.
    con.send(ConsoleRequest::Watch { node: Some(1) }).await;
    con.wait("watch ok", |m| matches!(m, ConsoleMessage::Ok { .. }))
        .await;
    alice.send("t\r").await;
    alice.expect("Time Check").await;
    con.wait_output("Time Check").await;

    // A one-line message shows at her prompt.
    con.send(ConsoleRequest::Notice {
        node: 1,
        text: "Backup at midnight".into(),
    })
    .await;
    alice.expect("Message from the sysop").await;
    alice.expect("Backup at midnight").await;
    alice.expect("to go on").await;
    alice.send("\r").await;
    alice.expect("Command:").await;

    // Break in to chat.
    con.send(ConsoleRequest::ChatStart { node: 1 }).await;
    con.wait("chat opened", |m| {
        matches!(m, ConsoleMessage::ChatOpened { node: 1, .. })
    })
    .await;
    alice.expect("Chat time:").await;
    con.send(ConsoleRequest::ChatText {
        text: "Hello from the sysop".into(),
    })
    .await;
    alice.expect("Hello from the sysop").await;
    alice.send("hi").await;
    con.wait(
        "chat text",
        |m| matches!(m, ConsoleMessage::ChatText { text } if text == "i"),
    )
    .await;
    con.send(ConsoleRequest::ChatEnd).await;
    alice.expect("Sysop has left the chat").await;
    alice.expect("Command:").await;

    // Alice pages the sysop; the console hears about it.
    alice.send("c\r").await;
    alice.expect("Node to chat with").await;
    alice.send("0\r").await;
    alice.expect("Paging").await;
    con.wait(
        "page",
        |m| matches!(m, ConsoleMessage::Page { node: 1, name } if name == "ALICE"),
    )
    .await;
    // Answer by breaking in.
    con.send(ConsoleRequest::ChatStart { node: 1 }).await;
    alice.expect("Chat time:").await;
    con.send(ConsoleRequest::ChatEnd).await;
    alice.expect("Command:").await;

    // Users: list and change access.
    con.send(ConsoleRequest::Users).await;
    let users = con
        .wait("users", |m| matches!(m, ConsoleMessage::Users { .. }))
        .await;
    let ConsoleMessage::Users { users } = users else {
        unreachable!()
    };
    let a = users.iter().find(|u| u.name == "ALICE").unwrap();
    con.send(ConsoleRequest::UserSet {
        id: a.id,
        bbs_access: 255,
        files_access: 255,
        time_limit_minutes: 120,
        password: None,
    })
    .await;
    con.wait(
        "user updated",
        |m| matches!(m, ConsoleMessage::Ok { message } if message == "user updated"),
    )
    .await;

    // Kick.
    con.send(ConsoleRequest::Kick {
        node: 1,
        message: "Maintenance".into(),
    })
    .await;
    alice
        .expect("The sysop has ended your call: Maintenance")
        .await;
    alice.expect_closed(Duration::from_secs(5)).await;
    con.wait(
        "node freed",
        |m| matches!(m, ConsoleMessage::Nodes { nodes } if nodes.is_empty()),
    )
    .await;
}

#[tokio::test]
async fn bad_requests_get_errors_not_disconnects() {
    let server = Server::start("");
    let mut con = Console::connect(&server).await;
    con.wait("welcome", |m| matches!(m, ConsoleMessage::Welcome { .. }))
        .await;
    con.w.write_all(b"this is not json\n").await.unwrap();
    con.wait("error", |m| matches!(m, ConsoleMessage::Error { .. }))
        .await;
    con.send(ConsoleRequest::Kick {
        node: 9,
        message: String::new(),
    })
    .await;
    con.wait(
        "error",
        |m| matches!(m, ConsoleMessage::Error { message } if message.contains("isn't in use")),
    )
    .await;
}
