//! Phase 3: node-to-node chat end to end over telnet.

#![allow(clippy::unwrap_used, clippy::expect_used)] // test code may panic

mod common;

use common::{Caller, Server};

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
async fn two_nodes_chat_in_split_screen() {
    let server = Server::start("");
    server.adduser("ALICE", "alice-pass", false);
    server.adduser("BOB", "bob-pass", false);
    let mut alice = Caller::connect(server.telnet).await;
    alice.expect("node 1").await;
    let mut bob = Caller::connect(server.telnet).await;
    bob.expect("node 2").await;
    login(&mut alice, "alice", "alice-pass").await;
    login(&mut bob, "bob", "bob-pass").await;

    alice.send("c\r").await;
    alice.expect("Node to chat with").await;
    alice.send("2\r").await;
    alice.expect("Paging").await;

    // Bob is sitting at his prompt; the invitation interrupts it.
    bob.expect("ALICE on node 1 would like to chat").await;
    bob.send("y").await;
    // Divider: "↑ me ↑ │ ↓ them ↓" (arrows arrive as CP437 bytes) and the chat clock.
    bob.expect(" BOB ").await;
    bob.expect(" ALICE ").await;
    bob.expect("Chat time:").await;
    alice.expect(" ALICE ").await;
    alice.expect(" BOB ").await;
    alice.expect("Chat time:").await;

    alice.send("hello bob").await;
    bob.expect("hello bob").await;
    bob.send("hi alice").await;
    alice.expect("hi alice").await;

    // Bob leaves; Alice is told and gets her prompt back.
    bob.send("\x1b").await;
    alice.expect("BOB has left the chat").await;
    alice.expect("Command:").await;
    bob.expect("Command:").await;
}

#[tokio::test]
async fn declined_invitation_and_bad_targets() {
    let server = Server::start("");
    server.adduser("ALICE", "alice-pass", false);
    server.adduser("BOB", "bob-pass", false);
    let mut alice = Caller::connect(server.telnet).await;
    alice.expect("node 1").await;
    let mut bob = Caller::connect(server.telnet).await;
    bob.expect("node 2").await;
    login(&mut alice, "alice", "alice-pass").await;
    login(&mut bob, "bob", "bob-pass").await;

    alice.send("c\r").await;
    alice.expect("Node to chat with").await;
    alice.send("1\r").await;
    alice.expect("That's your own node").await;
    alice.send("c\r").await;
    alice.expect("Node to chat with").await;
    alice.send("3\r").await;
    alice.expect("Nobody is signed in on node 3").await;
    alice.send("c\r").await;
    alice.expect("Node to chat with").await;
    alice.send("0\r").await;
    alice.expect("sysop isn't around").await;

    alice.send("c\r").await;
    alice.expect("Node to chat with").await;
    alice.send("2\r").await;
    alice.expect("Paging").await;
    bob.expect("would like to chat").await;
    bob.send("n").await;
    alice.expect("BOB can't chat right now").await;
}
