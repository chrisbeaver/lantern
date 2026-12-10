//! End-to-end SSH tests using russh's client.

#![allow(clippy::unwrap_used, clippy::expect_used)] // test code may panic

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{strip_ansi, Server};
use russh::client::{self, Handle};
use russh::keys::{Algorithm, HashAlg, PublicKeyOrCertificate};
use russh::ChannelStream;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Client;

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        _key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

async fn connect(port: u16) -> Handle<Client> {
    let config = Arc::new(client::Config {
        inactivity_timeout: Some(Duration::from_secs(20)),
        ..Default::default()
    });
    client::connect(config, ("127.0.0.1", port), Client)
        .await
        .unwrap()
}

struct Shell {
    stream: ChannelStream<client::Msg>,
    seen: Vec<u8>,
    cursor: usize,
    probes: usize,
}

impl Shell {
    async fn open(session: &Handle<Client>, term: &str) -> Shell {
        let channel = session.channel_open_session().await.unwrap();
        channel
            .request_pty(false, term, 80, 24, 0, 0, &[])
            .await
            .unwrap();
        channel.request_shell(false).await.unwrap();
        Shell {
            stream: channel.into_stream(),
            seen: Vec::new(),
            cursor: 0,
            probes: 0,
        }
    }

    async fn expect(&mut self, text: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let plain = strip_ansi(&self.seen);
            let from = self.cursor.min(plain.len());
            if let Some(pos) = plain[from..]
                .windows(text.len())
                .position(|w| w == text.as_bytes())
            {
                self.cursor = from + pos + text.len();
                return;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "expected {text:?}; got:\n{}",
                String::from_utf8_lossy(&plain[from..])
            );
            let mut buf = [0u8; 4096];
            match tokio::time::timeout(left, self.stream.read(&mut buf)).await {
                Ok(Ok(0)) => panic!("closed while waiting for {text:?}"),
                Ok(Ok(n)) => self.seen.extend_from_slice(&buf[..n]),
                Ok(Err(e)) => panic!("read error: {e}"),
                Err(_) => {}
            }
            let probes = self.seen.windows(4).filter(|w| *w == b"\x1b[6n").count();
            while self.probes < probes {
                self.stream.write_all(b"\x1b[24;80R").await.unwrap();
                self.probes += 1;
            }
        }
    }

    async fn send(&mut self, s: &str) {
        self.stream.write_all(s.as_bytes()).await.unwrap();
        self.stream.flush().await.unwrap();
    }
}

#[tokio::test]
async fn anonymous_ssh_user_gets_the_bbs_login_prompt() {
    let server = Server::start("");
    server.adduser("CAROL", "carol-pass", false);
    let mut session = connect(server.ssh).await;
    assert!(session.authenticate_none("new").await.unwrap().success());
    let mut sh = Shell::open(&session, "xterm-256color").await;
    sh.expect("node 1").await;
    sh.expect("to sign up").await;
    // UTF-8 terminal: box drawing arrives as UTF-8, not CP437 bytes.
    assert!(String::from_utf8_lossy(&sh.seen).contains('═'));
    sh.send("carol\r").await;
    sh.expect("Password:").await;
    sh.send("carol-pass\r").await;
    sh.expect("to go on").await;
    sh.send("\r").await;
    sh.expect("Command:").await;
    sh.send("w\r").await;
    sh.expect("CAROL").await;
}

#[tokio::test]
async fn ssh_password_logs_straight_in_and_bad_password_is_refused() {
    let server = Server::start("");
    server.adduser("DAVE", "dave-pass", false);

    let mut session = connect(server.ssh).await;
    assert!(!session
        .authenticate_password("dave", "nope")
        .await
        .unwrap()
        .success());

    let mut session = connect(server.ssh).await;
    assert!(session
        .authenticate_password("dave", "dave-pass")
        .await
        .unwrap()
        .success());
    let mut sh = Shell::open(&session, "ansi").await;
    // No name/password prompts: straight to the logon sequence.
    sh.expect("glad to see you, DAVE").await;
    sh.expect("to go on").await;
    sh.send("\r").await;
    sh.expect("Command:").await;
    sh.send("g\r").await;
    sh.expect("Log off now?").await;
    sh.send("y").await;
    sh.expect("next caller").await;
    sh.send("\r").await;
    sh.expect("Call again").await;
}

#[tokio::test]
async fn ssh_and_telnet_callers_share_the_node_table() {
    let server = Server::start("");
    server.adduser("ERIN", "erin-pass", false);
    let mut t = common::Caller::connect(server.telnet).await;
    t.expect("node 1").await;
    let mut session = connect(server.ssh).await;
    assert!(session
        .authenticate_password("erin", "erin-pass")
        .await
        .unwrap()
        .success());
    let mut sh = Shell::open(&session, "ansi").await;
    sh.expect("node 2").await;
    sh.expect("to go on").await;
    sh.send("\r").await;
    sh.expect("Command:").await;
    sh.send("w\r").await;
    sh.expect("Nodes in use: 2").await;
    sh.expect("(signing in)").await;
    sh.expect("ERIN").await;
}

#[tokio::test]
async fn proxied_ssh_caller_is_logged_by_real_address() {
    let server = Server::start_proxied();
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", server.ssh))
        .await
        .unwrap();
    stream
        .write_all(b"PROXY TCP6 2001:db8::7 2001:db8::1 50123 22\r\n")
        .await
        .unwrap();
    let mut session = client::connect_stream(Arc::new(client::Config::default()), stream, Client)
        .await
        .unwrap();
    assert!(session.authenticate_none("new").await.unwrap().success());
    let mut sh = Shell::open(&session, "ansi").await;
    sh.expect("to sign up").await;
    assert!(
        server.log().contains("[2001:db8::7]:50123"),
        "{}",
        server.log()
    );
}

#[tokio::test]
async fn proxied_ssh_refuses_a_caller_without_a_header() {
    let server = Server::start_proxied();
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", server.ssh))
        .await
        .unwrap();
    stream.write_all(b"SSH-2.0-test\r\n").await.unwrap();
    let mut got = Vec::new();
    let read = stream.read_to_end(&mut got);
    let _ = tokio::time::timeout(Duration::from_secs(5), read)
        .await
        .expect("server didn't hang up");
    assert!(got.is_empty(), "{}", String::from_utf8_lossy(&got));
}

#[tokio::test]
async fn client_that_only_knows_rsa_can_connect() {
    let server = Server::start_with("", |dir| {
        let made = std::process::Command::new("ssh-keygen")
            .args(["-q", "-t", "rsa", "-b", "2048", "-N", "", "-f"])
            .arg(dir.join("rsa_key"))
            .status()
            .unwrap();
        assert!(made.success());
    });
    // What SyncTERM's SSH library settles on.
    let preferred = russh::Preferred {
        kex: vec![russh::kex::DH_GEX_SHA256].into(),
        key: vec![Algorithm::Rsa {
            hash: Some(HashAlg::Sha256),
        }]
        .into(),
        cipher: vec![russh::cipher::AES_128_CTR].into(),
        mac: vec![russh::mac::HMAC_SHA256].into(),
        ..Default::default()
    };
    let config = Arc::new(client::Config {
        preferred,
        ..Default::default()
    });
    let mut session = client::connect(config, ("127.0.0.1", server.ssh), Client)
        .await
        .unwrap();
    assert!(session
        .authenticate_password("new", "")
        .await
        .unwrap()
        .success());
    let mut sh = Shell::open(&session, "syncterm").await;
    sh.expect("to sign up").await;
}

#[tokio::test]
async fn sysop_logs_in_with_an_ssh_password() {
    let server = Server::start("");
    server.adduser("SYSOP", "sysop-pass", true);
    let mut session = connect(server.ssh).await;
    assert!(session
        .authenticate_password("sysop", "sysop-pass")
        .await
        .unwrap()
        .success());
    let mut sh = Shell::open(&session, "ansi").await;
    sh.expect("glad to see you, SYSOP").await;
}
