//! SSH transport (russh). Produces the same [`Session`] as telnet.
//!
//! Authentication:
//! - A password that matches a BBS account logs the caller straight in.
//! - The configured anonymous user names (`new`, `bbs`, `guest` by default) need no
//!   password and get the normal BBS login prompt, so new callers can sign up.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use lantern_store::Login;
use lantern_term::session::{charset_for_term, Session, TermInfo};
use russh::keys::ssh_key::private::RsaKeypair;
use russh::keys::ssh_key::LineEnding;
use russh::keys::{Algorithm, PrivateKey};
use russh::server::{Auth, Handler, Msg, Session as SshSession};
use russh::{Channel, ChannelId, MethodKind, MethodSet};
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::app::App;
use crate::session;

pub struct Server {
    app: Arc<App>,
    config: Arc<russh::server::Config>,
}

const RSA_BITS: usize = 3072;

fn new_ed25519_key() -> anyhow::Result<PrivateKey> {
    Ok(PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?)
}

/// Takes a few seconds, but only on first run.
fn new_rsa_key() -> anyhow::Result<PrivateKey> {
    Ok(RsaKeypair::random(&mut rand::rng(), RSA_BITS)?.into())
}

/// Load a host key, making one with `generate` and saving it on first run.
fn host_key(
    path: &Path,
    generate: fn() -> anyhow::Result<PrivateKey>,
) -> anyhow::Result<PrivateKey> {
    if path.exists() {
        return russh::keys::load_secret_key(path, None)
            .with_context(|| format!("loading ssh host key {}", path.display()));
    }
    let key = generate().context("generating ssh host key")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    key.write_openssh_file(path, LineEnding::LF)
        .with_context(|| format!("writing ssh host key {}", path.display()))?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    tracing::info!(path = %path.display(), "generated new ssh host key");
    Ok(key)
}

impl Server {
    pub async fn new(app: Arc<App>) -> anyhow::Result<Server> {
        let mut keys = vec![host_key(&app.config.host_key_path(), new_ed25519_key)?];
        if let Some(path) = app.config.rsa_host_key_path() {
            keys.push(host_key(&path, new_rsa_key)?);
        }
        let mut methods = MethodSet::empty();
        methods.push(MethodKind::None);
        methods.push(MethodKind::Password);
        let config = russh::server::Config {
            keys,
            methods,
            // Idle time is enforced by the session layer; this only catches dead links.
            inactivity_timeout: Some(Duration::from_secs(
                app.config.limits.idle_timeout_secs + 60,
            )),
            auth_rejection_time: Duration::from_secs(1),
            auth_rejection_time_initial: Some(Duration::from_millis(0)),
            server_id: russh::SshId::Standard(
                format!("SSH-2.0-Lantern_{}", crate::app::VERSION).into(),
            ),
            ..Default::default()
        };
        Ok(Server {
            app,
            config: Arc::new(config),
        })
    }

    pub async fn run(self, listener: TcpListener) {
        use russh::server::Server as _;
        let mut factory = Factory {
            app: self.app.clone(),
        };
        if self.app.config.ssh.proxy_protocol {
            return run_proxied(factory, self.config, listener).await;
        }
        if let Err(e) = factory.run_on_socket(self.config, &listener).await {
            tracing::error!(error = %e, "ssh listener stopped");
        }
    }
}

/// Accept connections that start with a PROXY protocol header (see [`crate::proxy`]).
/// russh's own accept loop would take the header for a broken SSH greeting.
async fn run_proxied(factory: Factory, config: Arc<russh::server::Config>, listener: TcpListener) {
    use russh::server::Server as _;
    loop {
        let (mut stream, addr) = match listener.accept().await {
            Ok(x) => x,
            Err(e) => {
                tracing::warn!(error = %e, "ssh accept failed");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let _ = stream.set_nodelay(true);
        let mut factory = factory.clone();
        let config = config.clone();
        tokio::spawn(async move {
            let caller = match crate::proxy::read_header(&mut stream, addr).await {
                Ok(caller) => caller,
                Err(e) => {
                    tracing::debug!(%addr, error = %e, "ssh: no usable PROXY header");
                    return;
                }
            };
            let conn = factory.new_client(Some(caller));
            let result = match russh::server::run_stream(config, stream, conn).await {
                Ok(session) => session.await,
                Err(e) => Err(e),
            };
            if let Err(e) = result {
                factory.handle_session_error(e);
            }
        });
    }
}

#[derive(Clone)]
struct Factory {
    app: Arc<App>,
}

impl russh::server::Server for Factory {
    type Handler = Conn;

    fn new_client(&mut self, peer: Option<std::net::SocketAddr>) -> Conn {
        Conn {
            app: self.app.clone(),
            peer: peer.map(|p| p.to_string()).unwrap_or_else(|| "ssh".into()),
            preauth_user: None,
            channel: None,
            info: TermInfo::default(),
            info_tx: None,
        }
    }

    fn handle_session_error(&mut self, error: russh::Error) {
        tracing::debug!(%error, "ssh session ended with error");
    }
}

pub struct Conn {
    app: Arc<App>,
    peer: String,
    /// Set when the caller authenticated with a BBS password.
    preauth_user: Option<String>,
    channel: Option<Channel<Msg>>,
    info: TermInfo,
    info_tx: Option<watch::Sender<TermInfo>>,
}

impl Conn {
    fn is_anonymous(&self, user: &str) -> bool {
        self.app
            .config
            .ssh
            .anonymous_users
            .iter()
            .any(|u| u.eq_ignore_ascii_case(user))
    }

    fn set_size(&mut self, cols: u32, rows: u32) {
        if cols > 0 && rows > 0 {
            self.info.width = cols.min(u32::from(u16::MAX)) as u16;
            self.info.height = rows.min(u32::from(u16::MAX)) as u16;
        }
        if let Some(tx) = &self.info_tx {
            tx.send_replace(self.info.clone());
        }
    }
}

impl Handler for Conn {
    type Error = russh::Error;

    async fn auth_none(&mut self, user: &str) -> Result<Auth, Self::Error> {
        if self.is_anonymous(user) {
            tracing::debug!(peer = %self.peer, user, "anonymous ssh login");
            return Ok(Auth::Accept);
        }
        Ok(Auth::reject())
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        if self.is_anonymous(user) {
            return Ok(Auth::Accept);
        }
        // Reserved names (SYSOP) can log in; only registration refuses them.
        let Ok(name) = lantern_core::normalize_user_name(user) else {
            return Ok(Auth::reject());
        };
        if self.app.is_guest(&name) {
            return Ok(Auth::reject());
        }
        match self.app.store.login(&name, password).await {
            Ok(Login::Ok(u)) => {
                tracing::info!(peer = %self.peer, user = %u.name, "ssh password login");
                self.preauth_user = Some(u.name);
                Ok(Auth::Accept)
            }
            Ok(_) => {
                tracing::info!(peer = %self.peer, user = %name, "ssh bad password");
                Ok(Auth::reject())
            }
            Err(e) => {
                tracing::error!(error = %e, "ssh login lookup failed");
                Ok(Auth::reject())
            }
        }
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: russh::server::ChannelOpenHandle,
        _session: &mut SshSession,
    ) -> Result<(), Self::Error> {
        if self.channel.is_some() || self.info_tx.is_some() {
            // One BBS session per connection.
            reply
                .reject(russh::ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        }
        self.channel = Some(channel);
        reply.accept().await;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn pty_request(
        &mut self,
        channel: ChannelId,
        term: &str,
        col_width: u32,
        row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(russh::Pty, u32)],
        session: &mut SshSession,
    ) -> Result<(), Self::Error> {
        self.info.term_type = term.to_ascii_lowercase();
        self.info.charset = charset_for_term(term);
        self.set_size(col_width, row_height);
        session.channel_success(channel)?;
        Ok(())
    }

    async fn window_change_request(
        &mut self,
        _channel: ChannelId,
        col_width: u32,
        row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _session: &mut SshSession,
    ) -> Result<(), Self::Error> {
        self.set_size(col_width, row_height);
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut SshSession,
    ) -> Result<(), Self::Error> {
        let Some(ch) = self.channel.take() else {
            session.channel_failure(channel)?;
            return Ok(());
        };
        session.channel_success(channel)?;
        let (info_tx, info_rx) = watch::channel(self.info.clone());
        self.info_tx = Some(info_tx);
        let stream = ch.into_stream();
        let (r, w) = tokio::io::split(stream);
        let mut bbs = Session::new(Box::new(r), Box::new(w), info_rx, self.peer.clone());
        bbs.preauth_user = self.preauth_user.clone();
        let app = self.app.clone();
        let handle = session.handle();
        tokio::spawn(async move {
            session::run(app, bbs, "ssh").await;
            let _ = handle.exit_status_request(channel, 0).await;
            let _ = handle.eof(channel).await;
            let _ = handle.close(channel).await;
        });
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        _data: &[u8],
        session: &mut SshSession,
    ) -> Result<(), Self::Error> {
        // Commands aren't supported; this is an interactive service.
        session.channel_failure(channel)?;
        Ok(())
    }
}
