//! Phase 2 acceptance: messages, mail and files end to end over telnet.

#![allow(clippy::unwrap_used, clippy::expect_used)] // test code may panic

mod common;

use std::time::Duration;

use common::{Caller, Server};

const AREAS: &str = r#"
[[message_area]]
name = "GENERAL"
description = "General Messages"

[[message_area]]
name = "TECHTALK"
description = "Technical Discussion"

[[file_area]]
name = "UPLOADS"
description = "New Uploads"
path = "files"
"#;

fn server() -> Server {
    let s = Server::start(AREAS);
    for (name, pw) in [("ALICE", "alice-pass"), ("BOB", "bob-pass")] {
        s.adduser(name, pw, false);
    }
    s
}

/// Log in, declining the mail and new-scan offers, and stop at the command prompt.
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

async fn logoff(c: &mut Caller) {
    c.send("g\r").await;
    c.expect("Log off now?").await;
    c.send("y").await;
    c.expect("next caller").await;
    c.send("\r").await;
    c.expect_closed(Duration::from_secs(5)).await;
}

/// Post in the current area: To defaults to All.
async fn post(c: &mut Caller, subject: &str, body: &str) {
    c.send("p\r").await;
    c.expect("To :").await;
    c.send("\r").await;
    c.expect("Subject :").await;
    c.send(&format!("{subject}\r")).await;
    c.expect("Ins").await;
    c.send(body).await;
    c.send("\x1b").await;
    c.expect("Editor:").await;
    c.send("s").await;
    c.expect("Saving your message").await;
    c.expect("Command:").await;
}

#[tokio::test]
async fn post_reply_and_read_across_two_nodes() {
    let server = server();
    let mut alice = Caller::connect(server.telnet).await;
    alice.expect("node 1").await;
    let mut bob = Caller::connect(server.telnet).await;
    bob.expect("node 2").await;
    login(&mut alice, "alice", "alice-pass").await;
    login(&mut bob, "bob", "bob-pass").await;

    post(&mut alice, "Hello from node one", "Is anybody out there?").await;

    // Bob, on node 2, reads it straight away.
    bob.send("r\r").await;
    bob.expect("Start at message [1-1]").await;
    bob.send("\r").await;
    bob.expect("Stop after each message?").await;
    bob.send("\r").await;
    bob.expect("Hello from node one").await;
    bob.expect("Is anybody out there?").await;
    // Reply with the original quoted.
    bob.send("r").await;
    bob.expect("To :").await;
    bob.send("\r").await;
    bob.expect("Re: Hello from node one").await;
    bob.send("\r").await;
    bob.expect("Ins").await;
    bob.send("\x1bOS").await; // F4: quote picker
    bob.expect("Mark the lines").await;
    bob.send(" \r").await;
    bob.send("Loud and clear.").await;
    bob.send("\x1b").await;
    bob.expect("Editor:").await;
    bob.send("s").await;
    bob.expect("Saving your message").await;
    bob.expect("to go on").await;
    bob.send("\r").await;
    bob.expect("[1 reply]").await;

    // Alice sees Bob's reply, with the quote.
    alice.send("r\r").await;
    alice.expect("Start at message [1-2]").await;
    alice.send("2\r").await;
    alice.expect("Stop after each message?").await;
    alice.send("\r").await;
    alice.expect("From: BOB").await;
    alice.expect("Re: Hello from node one").await;
    alice.expect(">Is anybody out there?").await;
    alice.expect("Loud and clear.").await;
}

#[tokio::test]
async fn new_scan_is_correct_after_relogin() {
    let server = server();
    let mut alice = Caller::connect(server.telnet).await;
    login(&mut alice, "alice", "alice-pass").await;
    for i in 1..=3 {
        post(&mut alice, &format!("Note {i}"), &format!("Body {i}")).await;
    }
    logoff(&mut alice).await;

    // Bob is offered a scan, reads one message, quits.
    let mut bob = Caller::connect(server.telnet).await;
    bob.expect("to sign up").await;
    bob.send("bob\r").await;
    bob.expect("Password:").await;
    bob.send("bob-pass\r").await;
    bob.expect("to go on").await;
    bob.send("\r").await;
    bob.expect("Look for new messages now?").await;
    bob.send("y").await;
    bob.expect("3 new").await;
    bob.send("r").await;
    bob.expect("Note 1").await;
    bob.send("q").await;
    bob.expect("Then:").await;
    bob.send("\r").await; // continue, counting what was read
    bob.expect("Command:").await;
    logoff(&mut bob).await;

    // Next time only the two unread messages count.
    let mut bob = Caller::connect(server.telnet).await;
    bob.expect("to sign up").await;
    bob.send("bob\r").await;
    bob.expect("Password:").await;
    bob.send("bob-pass\r").await;
    bob.expect("to go on").await;
    bob.send("\r").await;
    bob.expect("Look for new messages now?").await;
    bob.send("y").await;
    bob.expect("2 new").await;
    bob.send("r").await;
    bob.expect("Note 2").await;
    bob.send("n").await;
    bob.expect("Note 3").await;
    bob.send("n").await;
    bob.expect("Then:").await;
    bob.send("\r").await;
    bob.expect("Command:").await;
    // All caught up.
    bob.send("n\r").await;
    bob.expect("Every area").await;
    bob.send("a").await;
    bob.expect("Nothing new since your last visit").await;
}

#[tokio::test]
async fn unmark_leaves_messages_new() {
    let server = server();
    let mut alice = Caller::connect(server.telnet).await;
    login(&mut alice, "alice", "alice-pass").await;
    post(&mut alice, "Keep me new", "x").await;
    logoff(&mut alice).await;

    let mut bob = Caller::connect(server.telnet).await;
    login(&mut bob, "bob", "bob-pass").await;
    bob.send("r\r").await;
    bob.expect("Start at message").await;
    bob.send("\r").await;
    bob.expect("Stop after each").await;
    bob.send("\r").await;
    bob.expect("Keep me new").await;
    bob.send("q").await;
    bob.expect("Then:").await;
    bob.send("u").await;
    bob.expect("Command:").await;
    bob.send("n\r").await;
    bob.expect("Every area").await;
    bob.send("a").await;
    bob.expect("1 new").await;
}

#[tokio::test]
async fn private_mail_is_delivered_and_reported_at_logon() {
    let server = server();
    let mut alice = Caller::connect(server.telnet).await;
    login(&mut alice, "alice", "alice-pass").await;
    alice.send("m\r").await;
    alice.expect("Read the mail sent to you").await;
    alice.send("s").await;
    alice.expect("To :").await;
    alice.send("bob\r").await;
    alice.expect("Subject :").await;
    alice.send("Just between us\r").await;
    alice.expect("Ins").await;
    alice.send("A private word.\x1b").await;
    alice.expect("Editor:").await;
    alice.send("s").await;
    alice.expect("Saving your message").await;
    logoff(&mut alice).await;

    let mut bob = Caller::connect(server.telnet).await;
    bob.expect("to sign up").await;
    bob.send("bob\r").await;
    bob.expect("Password:").await;
    bob.send("bob-pass\r").await;
    bob.expect("to go on").await;
    bob.send("\r").await;
    bob.expect("1 letter(s), 1 unread").await;
    bob.expect("Read your new mail now?").await;
    bob.send("y").await;
    bob.expect("From: ALICE").await;
    bob.expect("Just between us").await;
    bob.expect("A private word.").await;
    bob.send("q").await;
    bob.expect("Command:").await;
    logoff(&mut bob).await;

    // Read now; Alice's own mailbox stays empty.
    let mut bob = Caller::connect(server.telnet).await;
    login(&mut bob, "bob", "bob-pass").await;
    assert!(bob.text().contains("1 letter(s), 0 unread"));
    let mut alice = Caller::connect(server.telnet).await;
    login(&mut alice, "alice", "alice-pass").await;
    assert!(alice.text().contains("Your mailbox is empty"));
}

#[tokio::test]
async fn read_access_hides_areas() {
    let extra = format!("{AREAS}\n[[message_area]]\nname = \"SYSOPS\"\ndescription = \"Sysops only\"\nread_access = 200\npost_access = 200\n");
    let server = Server::start(&extra);
    server.adduser("ALICE", "alice-pass", false);
    let mut alice = Caller::connect(server.telnet).await;
    login(&mut alice, "alice", "alice-pass").await;
    alice.send("l\r").await;
    alice.expect("TECHTALK").await;
    assert!(!alice.text().contains("SYSOPS"));
    alice.send("SYSOPS\r").await;
    alice.expect("no area by that name").await;
}

#[tokio::test]
async fn file_listing_and_search() {
    let server = server();
    let dir = server.dir.path().join("files");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("README.TXT"), b"hello").unwrap();
    std::fs::write(dir.join("GAME.ZIP"), vec![0u8; 3000]).unwrap();
    std::fs::write(
        dir.join("FILES.BBS"),
        b"README.TXT Read me first\nGAME.ZIP A space trading game\n",
    )
    .unwrap();
    let mut c = Caller::connect(server.telnet).await;
    login(&mut c, "alice", "alice-pass").await;
    c.send("f\r").await;
    c.expect("Current library: New Uploads").await;
    c.expect("2 files").await;
    c.send("f\r").await;
    c.expect("First file name").await;
    c.send("\r").await;
    c.expect("GAME.ZIP").await;
    c.expect("A space trading game").await;
    c.expect("README.TXT").await;
    c.expect("More...").await;
    c.send("t").await;
    c.expect("Tag which").await;
    c.send("a\r").await;
    c.expect("More...").await;
    c.send("s").await;
    c.send("z\r").await;
    c.expect("Text to look for").await;
    c.send("trading\r").await;
    c.expect("every library").await;
    c.send("y").await;
    c.expect("3k tagged").await;
    c.expect("GAME.ZIP").await;
    c.expect("More...").await;
    c.send("s").await;
    c.send("d\r").await;
    c.expect("Download the 1 file(s) you tagged?").await;
    c.send("n").await;
    c.expect("Name up to 40 files").await;
    c.send("\r").await;
    c.expect("Nothing to send.").await;
    c.send("q\r").await;
    c.expect("[GENERAL] Command:").await;
}
