//! Helpers for running a real lantern-server and talking to it as a caller.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)] // shared test helpers may panic

use std::net::TcpListener as StdListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

/// Any byte stream a test caller can use.
pub trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

pub fn free_port() -> u16 {
    StdListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

pub struct Server {
    pub child: Child,
    pub telnet: u16,
    pub ssh: u16,
    pub dir: tempfile::TempDir,
}

impl Server {
    /// Start a server with a fresh data directory. `extra` is appended to the config.
    pub fn start(extra: &str) -> Server {
        Server::start_with(extra, |_| {})
    }

    /// Like [`Server::start`], first running `setup` on the data directory (for files
    /// the server reads at startup, such as door configs).
    pub fn start_with(extra: &str, setup: impl FnOnce(&Path)) -> Server {
        Server::launch("", extra, setup)
    }

    /// Start a server whose listeners expect a PROXY protocol header, logging to
    /// [`Server::log`].
    pub fn start_proxied() -> Server {
        Server::launch("proxy_protocol = true\n", "", |_| {})
    }

    /// `listener` is added to both the telnet and ssh sections of the config.
    fn launch(listener: &str, extra: &str, setup: impl FnOnce(&Path)) -> Server {
        let dir = tempfile::tempdir().unwrap();
        setup(dir.path());
        // Making an RSA key is slow in a debug build, so only tests that bring one use it.
        let rsa_host_key = if dir.path().join("rsa_key").exists() {
            "rsa_key"
        } else {
            ""
        };
        let telnet = free_port();
        let ssh = free_port();
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let config = format!(
            "[bbs]\nname = \"Test BBS\"\n\n[telnet]\nlisten = \"127.0.0.1:{telnet}\"\n{listener}\n\
             [ssh]\nlisten = \"127.0.0.1:{ssh}\"\nrsa_host_key = \"{rsa_host_key}\"\n{listener}\n[paths]\ndata_dir = \"{}\"\nassets_dir = \"{}\"\nsysop_socket = \"sysop.sock\"\nrun_dir = \"run\"\ndoors_dir = \"doors\"\n\n{extra}",
            dir.path().display(),
            assets.display()
        );
        let cfg_path = dir.path().join("lantern.toml");
        std::fs::write(&cfg_path, config).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_lantern-server"))
            .arg("--config")
            .arg(&cfg_path)
            .env("RUST_LOG", "info")
            .stdout(std::fs::File::create(dir.path().join("server.log")).unwrap())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let server = Server {
            child,
            telnet,
            ssh,
            dir,
        };
        server.wait_listening();
        server
    }

    /// What the server has logged so far.
    pub fn log(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("server.log")).unwrap()
    }

    pub fn socket_path(&self) -> PathBuf {
        self.dir.path().join("sysop.sock")
    }

    pub fn config_path(&self) -> PathBuf {
        self.dir.path().join("lantern.toml")
    }

    fn wait_listening(&self) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            // Ready once telnet answers and the console socket exists.
            if std::net::TcpStream::connect(("127.0.0.1", self.telnet)).is_ok()
                && self.socket_path().exists()
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("server didn't start listening");
    }

    /// Create an account with the CLI (as a sysop would).
    pub fn adduser(&self, name: &str, password: &str, sysop: bool) {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_lantern-server"));
        cmd.arg("--config")
            .arg(self.config_path())
            .arg("adduser")
            .arg(name);
        if sysop {
            cmd.arg("--sysop");
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        {
            use std::io::Write;
            let mut stdin = child.stdin.take().unwrap();
            writeln!(stdin, "{password}").unwrap();
        }
        assert!(child.wait().unwrap().success(), "adduser failed");
    }

    pub fn sigterm(&self) {
        let _ = Command::new("kill")
            .arg("-TERM")
            .arg(self.child.id().to_string())
            .status();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A caller on a raw TCP connection that answers the server's ANSI probe like a real
/// terminal and strips telnet negotiation from what it sees.
pub struct Caller {
    stream: Box<dyn Stream>,
    /// Everything received so far (telnet commands removed).
    pub seen: Vec<u8>,
    /// Where the next `expect` starts looking, in the ANSI-stripped text.
    cursor: usize,
    pub closed: bool,
    probes_answered: usize,
}

impl Caller {
    pub async fn connect(port: u16) -> Caller {
        let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        Caller::over(Box::new(stream))
    }

    /// Connect the way a TCP proxy does, opening with `header`.
    pub async fn connect_proxied(port: u16, header: &str) -> Caller {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        stream.write_all(header.as_bytes()).await.unwrap();
        Caller::over(Box::new(stream))
    }

    /// Connect like a real telnet terminal program: agree to BINARY, SGA and ECHO,
    /// report 80x24 and an ANSI terminal type, and handle IAC escaping, so the caller
    /// sees an 8-bit clean stream (needed for file transfers).
    pub async fn connect_telnet(port: u16) -> Caller {
        let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let (app, proxy) = tokio::io::duplex(64 * 1024);
        tokio::spawn(telnet_client(stream, proxy));
        Caller::over(Box::new(app))
    }

    fn over(stream: Box<dyn Stream>) -> Caller {
        Caller {
            stream,
            seen: Vec::new(),
            cursor: 0,
            closed: false,
            probes_answered: 0,
        }
    }

    async fn pump(&mut self, until: Instant) {
        let mut buf = [0u8; 4096];
        let left = until.saturating_duration_since(Instant::now());
        match tokio::time::timeout(left, self.stream.read(&mut buf)).await {
            Ok(Ok(0)) | Ok(Err(_)) => self.closed = true,
            Ok(Ok(n)) => {
                let mut i = 0;
                while i < n {
                    if buf[i] == 255 && i + 2 < n && (251..=254).contains(&buf[i + 1]) {
                        i += 3; // ignore negotiation; the server copes with raw clients
                        continue;
                    }
                    self.seen.push(buf[i]);
                    i += 1;
                }
                // Answer each cursor-position probe once, like a real ANSI terminal.
                while self.probes_answered < count(&self.seen, b"\x1b[6n") {
                    self.stream.write_all(b"\x1b[24;80R").await.unwrap();
                    self.probes_answered += 1;
                }
            }
            Err(_) => {}
        }
    }

    /// Wait for `text` to appear after the previous match. Panics with what was seen.
    pub async fn expect(&mut self, text: &str) {
        self.expect_within(text, Duration::from_secs(10)).await;
    }

    pub async fn expect_within(&mut self, text: &str, wait: Duration) {
        let needle = text.as_bytes();
        let deadline = Instant::now() + wait;
        loop {
            // Match against visible text: colour codes can sit inside a phrase.
            let plain = strip_ansi(&self.seen);
            let from = self.cursor.min(plain.len());
            if let Some(pos) = find(&plain[from..], needle) {
                self.cursor = from + pos + needle.len();
                return;
            }
            if self.closed || Instant::now() >= deadline {
                panic!(
                    "expected {text:?}; got (after last match):\n{}",
                    String::from_utf8_lossy(&plain[from..])
                );
            }
            self.pump(deadline).await;
        }
    }

    /// Wait for whichever of `texts` appears first; returns its index.
    pub async fn expect_any(&mut self, texts: &[&str]) -> usize {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let plain = strip_ansi(&self.seen);
            let from = self.cursor.min(plain.len());
            let hits: Vec<(usize, usize)> = texts
                .iter()
                .enumerate()
                .filter_map(|(i, t)| find(&plain[from..], t.as_bytes()).map(|p| (p, i)))
                .collect();
            if let Some(&(pos, i)) = hits.iter().min() {
                self.cursor = from + pos + texts[i].len();
                return i;
            }
            if self.closed || Instant::now() >= deadline {
                panic!(
                    "expected one of {texts:?}; got:\n{}",
                    String::from_utf8_lossy(&plain[from..])
                );
            }
            self.pump(deadline).await;
        }
    }

    pub async fn send(&mut self, s: &str) {
        self.stream.write_all(s.as_bytes()).await.unwrap();
    }

    /// Wait until the server hangs up.
    pub async fn expect_closed(&mut self, wait: Duration) {
        let deadline = Instant::now() + wait;
        while !self.closed {
            if Instant::now() >= deadline {
                panic!("server didn't hang up");
            }
            self.pump(deadline).await;
        }
    }

    /// The raw stream, for running a transfer program over it.
    pub fn raw(&mut self) -> &mut Box<dyn Stream> {
        &mut self.stream
    }

    /// Text seen so far with escape sequences removed.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&strip_ansi(&self.seen)).into_owned()
    }
}

/// Client side of telnet for [`Caller::connect_telnet`].
async fn telnet_client(net: TcpStream, app: tokio::io::DuplexStream) {
    const IAC: u8 = 255;
    const WILL: u8 = 251;
    const WONT: u8 = 252;
    const DO: u8 = 253;
    const DONT: u8 = 254;
    const SB: u8 = 250;
    const SE: u8 = 240;
    const BINARY: u8 = 0;
    const ECHO: u8 = 1;
    const SGA: u8 = 3;
    const TTYPE: u8 = 24;
    const NAWS: u8 = 31;

    let (mut nr, mut nw) = tokio::io::split(net);
    let (mut ar, mut aw) = tokio::io::split(app);
    let (reply_tx, mut reply_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();

    // App -> network (IAC doubled), plus negotiation replies.
    let writer = tokio::spawn(async move {
        let mut buf = [0u8; 4096];
        loop {
            let out = tokio::select! {
                r = ar.read(&mut buf) => match r {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut out = Vec::with_capacity(n + 8);
                        for &b in &buf[..n] {
                            out.push(b);
                            if b == IAC {
                                out.push(IAC);
                            }
                        }
                        out
                    }
                },
                Some(reply) = reply_rx.recv() => reply,
            };
            if nw.write_all(&out).await.is_err() {
                break;
            }
        }
        let _ = nw.shutdown().await;
    });

    // Network -> app, answering negotiation.
    let mut buf = [0u8; 4096];
    let mut state = 0u8; // 0 data, 1 IAC, 2 negotiate, 3 SB, 4 SB IAC
    let mut cmd = 0u8;
    let mut sb: Vec<u8> = Vec::new();
    let mut agreed: std::collections::HashSet<(u8, u8)> = Default::default();
    'outer: loop {
        let n = match nr.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let mut data = Vec::with_capacity(n);
        for &b in &buf[..n] {
            match state {
                0 if b == IAC => state = 1,
                0 => data.push(b),
                1 => match b {
                    IAC => {
                        data.push(IAC);
                        state = 0;
                    }
                    WILL | WONT | DO | DONT => {
                        cmd = b;
                        state = 2;
                    }
                    SB => {
                        sb.clear();
                        state = 3;
                    }
                    _ => state = 0,
                },
                2 => {
                    state = 0;
                    if !agreed.insert((cmd, b)) {
                        continue;
                    }
                    let reply: Vec<u8> = match (cmd, b) {
                        (WILL, BINARY | ECHO | SGA) => vec![IAC, DO, b],
                        (WILL, _) => vec![IAC, DONT, b],
                        (DO, BINARY | SGA | TTYPE) => vec![IAC, WILL, b],
                        (DO, NAWS) => vec![IAC, WILL, NAWS, IAC, SB, NAWS, 0, 80, 0, 24, IAC, SE],
                        (DO, _) => vec![IAC, WONT, b],
                        _ => Vec::new(),
                    };
                    if !reply.is_empty() && reply_tx.send(reply).is_err() {
                        break 'outer;
                    }
                }
                3 if b == IAC => state = 4,
                3 => sb.push(b),
                _ => {
                    // SB IAC
                    if b == SE {
                        state = 0;
                        if sb.first() == Some(&TTYPE) && sb.get(1) == Some(&1) {
                            let mut r = vec![IAC, SB, TTYPE, 0];
                            r.extend_from_slice(b"ANSI");
                            r.extend_from_slice(&[IAC, SE]);
                            if reply_tx.send(r).is_err() {
                                break 'outer;
                            }
                        }
                    } else {
                        sb.push(b);
                        state = 3;
                    }
                }
            }
        }
        if !data.is_empty() && aw.write_all(&data).await.is_err() {
            break;
        }
    }
    let _ = aw.shutdown().await;
    drop(reply_tx);
    let _ = writer.await;
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn count(hay: &[u8], needle: &[u8]) -> usize {
    hay.windows(needle.len()).filter(|w| *w == needle).count()
}

pub fn strip_ansi(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == 0x1b && i + 1 < b.len() && b[i + 1] == b'[' {
            i += 2;
            while i < b.len() && !(0x40..=0x7e).contains(&b[i]) {
                i += 1;
            }
            i += 1;
        } else {
            if b[i] != 0 {
                out.push(b[i]);
            }
            i += 1;
        }
    }
    out
}
