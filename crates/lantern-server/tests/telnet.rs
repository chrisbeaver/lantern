//! End-to-end tests against a real lantern-server over telnet (raw TCP).

#![allow(clippy::unwrap_used, clippy::expect_used)] // test code may panic

mod common;

use std::time::Duration;

use common::{Caller, Server};

async fn login(c: &mut Caller, name: &str, password: &str) {
    c.expect("to sign up").await;
    c.send(&format!("{name}\r")).await;
    c.expect("Password:").await;
    c.send(&format!("{password}\r")).await;
    c.expect("to go on").await;
    c.send("\r").await;
    c.expect("Command:").await;
}

async fn logoff(c: &mut Caller, quote: &str) {
    c.send("g\r").await;
    c.expect("Log off now?").await;
    c.send("y").await;
    c.expect("next caller").await;
    c.send(&format!("{quote}\r")).await;
    c.expect("Call again").await;
    c.expect_closed(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn new_user_registers_logs_off_and_logs_back_in() {
    let server = Server::start("");
    let mut c = Caller::connect(server.telnet).await;
    c.expect("to sign up").await;
    c.send("NEW\r").await;
    c.expect("Your choice").await;
    c.send("r").await;
    c.expect("New Caller Application").await;
    // Fill the form: Enter moves to the next field and finishes on the last (password).
    c.send("Test Caller\rSpringfield\rPC\r555-0100\rsecret1\r")
        .await;
    c.expect("same password again").await;
    c.send("secret1\r").await;
    c.expect("Terminal type [1-2]").await;
    c.send("2\r").await;
    c.expect("account has been saved").await;
    c.send("\r").await;
    c.expect("TEST CALLER").await; // logon welcome uses the stored, upper-case name
    c.expect("first visit").await;
    c.expect("to go on").await;
    c.send("\r").await;
    c.expect("Command:").await;
    // Novice callers get the menu drawn automatically.
    assert!(c.text().contains("Lantern Main Menu"));
    logoff(&mut c, "See you all tomorrow").await;

    let mut c = Caller::connect(server.telnet).await;
    c.expect("to sign up").await;
    c.send("test caller\r").await;
    c.expect("Password:").await;
    c.send("wrong\r").await;
    c.expect("isn't right").await;
    c.send("test caller\r").await;
    c.expect("Password:").await;
    c.send("secret1\r").await;
    c.expect("Your last visit was").await;
    c.expect("Last caller: TEST CALLER, who left this note")
        .await;
    c.expect("See you all tomorrow").await;
    c.expect("to go on").await;
    // The password never travels back to the caller.
    assert!(!c.text().contains("secret1"));
}

#[tokio::test]
async fn registration_problems_go_back_to_the_form_or_the_menu() {
    let server = Server::start("");
    server.adduser("ALICE", "alice-pass", false);
    let mut c = Caller::connect(server.telnet).await;
    c.expect("to sign up").await;
    // An unknown name offers the application with the name filled in.
    c.send("new caller\r").await;
    c.expect("No account named NEW CALLER").await;
    c.send("y").await;
    c.expect("New Caller Application").await;
    c.expect("NEW CALLER").await;
    // Finishing without a password: complaint, then the choice to go back.
    tokio::time::sleep(Duration::from_millis(300)).await;
    c.send("\x1b").await;
    c.expect("needs a password").await;
    c.expect("Go back and change").await;
    c.send("y").await;
    c.expect("New Caller Application").await;
    // Answers are kept; walk to the password, then retype it wrongly and give up.
    c.send("\r\r\r\rpw1234\r").await;
    c.expect("same password again").await;
    c.send("nope\r").await;
    c.expect("didn't match").await;
    c.send("\r").await;
    c.expect("Go back and change").await;
    // Giving up lands on the new-caller menu, not the name prompt.
    c.send("n").await;
    c.expect("Your choice").await;
    // A name already on file is refused before the password is asked again.
    c.send("r").await;
    c.expect("New Caller Application").await;
    c.send("alice\r\r\r\rpw1234\r").await;
    c.expect("already taken").await;
    let text = c.text();
    let last_form = text.rfind("New Caller Application").unwrap();
    assert!(!text[last_form..].contains("same password again"));
}

#[tokio::test]
async fn unknown_name_offers_registration_and_sysop_logs_in() {
    let server = Server::start("");
    server.adduser("SYSOP", "sysop-pass", true);
    let mut c = Caller::connect(server.telnet).await;
    c.expect("to sign up").await;
    c.send("nobody here\r").await;
    c.expect("No account named NOBODY HERE").await;
    c.send("n").await;
    login(&mut c, "sysop", "sysop-pass").await;
    // Sysop sees the sysop command.
    c.send("h\r").await;
    c.expect("2-Sysop").await;
    c.send("t\r").await;
    c.expect("Time left").await;
    c.send("v\r").await;
    c.expect("Lantern BBS").await;
    logoff(&mut c, "").await;
}

#[tokio::test]
async fn two_callers_get_nodes_1_and_2_and_see_each_other() {
    let server = Server::start("");
    server.adduser("ALICE", "alice-pass", false);
    server.adduser("BOB", "bob-pass", false);
    let mut a = Caller::connect(server.telnet).await;
    a.expect("node 1").await;
    let mut b = Caller::connect(server.telnet).await;
    b.expect("node 2").await;
    login(&mut a, "alice", "alice-pass").await;
    login(&mut b, "bob", "bob-pass").await;
    a.send("w\r").await;
    a.expect("Nodes in use: 2").await;
    a.expect("ALICE").await;
    a.expect("BOB").await;
    // Node 1 is reused after its caller leaves.
    logoff(&mut a, "").await;
    let mut c = Caller::connect(server.telnet).await;
    c.expect("node 1").await;
}

#[tokio::test]
async fn all_nodes_busy_is_refused_politely() {
    let server = Server::start("[nodes]\nmax = 1\n");
    let mut a = Caller::connect(server.telnet).await;
    a.expect("node 1").await;
    let mut b = Caller::connect(server.telnet).await;
    b.expect("Every line is busy").await;
    b.expect_closed(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn idle_caller_is_disconnected() {
    let server = Server::start("[limits]\nidle_timeout_secs = 2\n");
    let mut c = Caller::connect(server.telnet).await;
    c.expect("to sign up").await;
    c.expect_within("No keys for", Duration::from_secs(8)).await;
    c.expect_closed(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn sigterm_tells_callers_and_exits() {
    let mut server = Server::start("");
    let mut c = Caller::connect(server.telnet).await;
    c.expect("to sign up").await;
    server.sigterm();
    c.expect("shutting down").await;
    c.expect_closed(Duration::from_secs(5)).await;
    let status = tokio::task::spawn_blocking(move || {
        let s = server.child.wait();
        (s, server)
    })
    .await
    .unwrap();
    assert!(status.0.unwrap().success());
}

#[tokio::test]
async fn hostile_input_doesnt_crash_the_server() {
    let server = Server::start("");
    let mut c = Caller::connect(server.telnet).await;
    c.expect("to sign up").await;
    // Telnet garbage, a huge line, escape soup, invalid UTF-8.
    let mut junk = vec![255, 250, 24];
    junk.extend(std::iter::repeat_n(b'x', 5000));
    junk.extend_from_slice(b"\x1b[999999999;999999999H\x1b[\x1b[\x1bO\xff\xfe\xfd\r\n");
    c.send(&String::from_utf8_lossy(&junk)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    drop(c);
    // A new caller still gets through.
    let mut c = Caller::connect(server.telnet).await;
    c.expect("to sign up").await;
}

#[tokio::test]
async fn proxied_caller_is_logged_by_real_address() {
    let server = Server::start_proxied();
    let header = "PROXY TCP4 203.0.113.7 198.51.100.1 50123 23\r\n";
    let mut c = Caller::connect_proxied(server.telnet, header).await;
    c.expect("to sign up").await;
    assert!(
        server.log().contains("203.0.113.7:50123"),
        "{}",
        server.log()
    );
}

#[tokio::test]
async fn proxied_telnet_refuses_a_caller_without_a_header() {
    let server = Server::start_proxied();
    let mut c = Caller::connect_proxied(server.telnet, "hello\r\n").await;
    c.expect_closed(Duration::from_secs(5)).await;
    assert!(c.seen.is_empty());
}
