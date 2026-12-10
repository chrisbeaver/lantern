//! Lantern BBS server.

mod app;
mod config;
mod console;
mod doorcmd;
mod filescan;
mod import;
mod menu;
mod nodes;
mod proxy;
mod session;
mod ssh;
mod strings;

use std::io::BufRead;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context};
use clap::{Parser, Subcommand};
use lantern_core::{normalize_user_name, AccessLevel, AnsiCompat, NewUser};
use lantern_term::Interrupt;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinSet;

use crate::app::App;
use crate::config::Config;

#[derive(Parser)]
#[command(name = "lantern-server", version, about = "Lantern BBS server")]
struct Cli {
    /// Configuration file.
    #[arg(long, default_value = "/etc/lantern/lantern.toml")]
    config: PathBuf,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the BBS (default).
    Serve,
    /// Create a user account. The password is read from standard input.
    Adduser {
        name: String,
        /// Give the account full sysop access.
        #[arg(long)]
        sysop: bool,
    },
    /// Set a user's password (read from standard input). Imported accounts need this
    /// before their owners can sign in.
    Passwd { name: String },
    /// Bring users and messages over from another BBS.
    #[command(subcommand)]
    Import(ImportCommand),
    /// Door games: browse the catalog, install, check and remove doors.
    #[command(
        subcommand,
        after_help = "Run door commands as the lantern user, so downloads and DOS setup \
programs never run as root and files belong to the BBS:\n\n  \
sudo -u lantern lantern-server door install lord\n  \
sudo -u lantern lantern-server door add ~/Downloads/mygame.zip\n\n\
Restart the BBS afterwards (sudo systemctl restart lantern) to put new doors on the menu."
    )]
    Door(doorcmd::DoorCommand),
}

#[derive(Subcommand)]
enum ImportCommand {
    /// An original Searchlight BBS (4.5 or 5.1): users, message areas and messages.
    /// Imported users keep their settings but need a new password (`passwd`); new areas
    /// are printed as [[message_area]] entries to add to the config. Safe to run again:
    /// users and messages already here are skipped.
    Searchlight {
        /// The board's directory (the one holding USER.SL2 and SUBBOARD.SL2).
        dir: PathBuf,
        /// Only show what would be imported.
        #[arg(long)]
        dry_run: bool,
    },
}

fn init_logging() {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    // journald adds its own timestamps; keep lines short.
    let ansi = std::io::IsTerminal::is_terminal(&std::io::stdout());
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .without_time()
        .with_target(false)
        .with_ansi(ansi)
        .init();
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_logging();
    let cli = Cli::parse();
    let config = Config::load(&cli.config)?;
    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => serve(config).await,
        Command::Adduser { name, sysop } => adduser(config, &name, sysop).await,
        Command::Passwd { name } => passwd(config, &name).await,
        Command::Import(ImportCommand::Searchlight { dir, dry_run }) => {
            import::searchlight(config, &cli.config, &dir, dry_run).await
        }
        Command::Door(cmd) => doorcmd::run(config, cmd).await,
    }
}

/// Read a password from standard input (one line).
fn read_password(name: &str) -> anyhow::Result<String> {
    eprintln!("Password for {name} (read from standard input):");
    let mut password = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut password)
        .context("reading password")?;
    let password = password.trim_end_matches(['\r', '\n']).to_owned();
    if password.len() < 4 {
        bail!("password must be at least 4 characters");
    }
    Ok(password)
}

async fn passwd(config: Config, name: &str) -> anyhow::Result<()> {
    let name = normalize_user_name(name).map_err(|e| anyhow::anyhow!("bad name: {e}"))?;
    let (_tx, rx) = watch::channel(None);
    let app = App::load(config, rx).await?;
    let Some(user) = app.store.user_by_name(&name).await? else {
        bail!("no user named {name}");
    };
    let password = read_password(&user.name)?;
    app.store.set_password(user.id, &password).await?;
    println!("password set for {}", user.name);
    Ok(())
}

async fn adduser(config: Config, name: &str, sysop: bool) -> anyhow::Result<()> {
    let name = normalize_user_name(name).map_err(|e| anyhow::anyhow!("bad name: {e}"))?;
    let (_tx, rx) = watch::channel(None);
    let app = App::load(config, rx).await?;
    let password = read_password(&name)?;
    let nu = &app.config.new_users;
    let (access, minutes) = if sysop {
        (AccessLevel::SYSOP, 1440)
    } else {
        (
            AccessLevel {
                bbs: nu.bbs_access,
                files: nu.files_access,
            },
            nu.time_limit_minutes,
        )
    };
    let user = app
        .store
        .create_user(&NewUser {
            name,
            password,
            location: String::new(),
            system_type: String::new(),
            phone: String::new(),
            ansi: AnsiCompat::Full,
            access,
            time_limit_minutes: minutes,
        })
        .await?;
    println!("created {} (id {})", user.name, user.id.0);
    Ok(())
}

async fn serve(config: Config) -> anyhow::Result<()> {
    let (shutdown_tx, shutdown_rx) = watch::channel(None);
    let app = App::load(config, shutdown_rx).await?;
    let mut listeners = JoinSet::new();

    if app.config.telnet.enabled {
        let listener = TcpListener::bind(app.config.telnet.listen)
            .await
            .with_context(|| format!("binding telnet to {}", app.config.telnet.listen))?;
        tracing::info!(addr = %app.config.telnet.listen, "telnet listening");
        listeners.spawn(telnet_loop(app.clone(), listener));
    }
    if app.config.ssh.enabled {
        let server = ssh::Server::new(app.clone()).await?;
        let listener = TcpListener::bind(app.config.ssh.listen)
            .await
            .with_context(|| format!("binding ssh to {}", app.config.ssh.listen))?;
        tracing::info!(addr = %app.config.ssh.listen, "ssh listening");
        listeners.spawn(async move { server.run(listener).await });
    }
    let socket_path = app.config.resolve(&app.config.paths.sysop_socket);
    match console::bind(&socket_path) {
        Ok(listener) => {
            tracing::info!(path = %socket_path.display(), "sysop console socket ready");
            listeners.spawn(console::serve(app.clone(), listener));
        }
        // The BBS still runs without a console; say why.
        Err(e) => tracing::error!(error = %format!("{e:#}"), "sysop console unavailable"),
    }
    tracing::info!(bbs = %app.config.bbs.name, nodes = app.config.nodes.max, "lantern ready");

    wait_for_signal().await;
    tracing::info!("shutting down");
    listeners.abort_all();
    // Every session's limiter sees this and interrupts its terminal; sessions then tell
    // the caller and hang up. Wait (briefly) for the nodes to empty.
    shutdown_tx.send_replace(Some(Interrupt::Shutdown("shutdown".into())));
    let grace = Duration::from_secs(app.config.limits.shutdown_grace_secs);
    let deadline = tokio::time::Instant::now() + grace;
    while !app.nodes.list().await.is_empty() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let left = app.nodes.list().await.len();
    if left > 0 {
        tracing::warn!(left, "sessions still open at shutdown");
    }
    app.store.close().await;
    let _ = std::fs::remove_file(&socket_path);
    tracing::info!("stopped");
    Ok(())
}

async fn wait_for_signal() {
    use tokio::signal::unix::{signal, SignalKind};
    match (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
    ) {
        (Ok(mut term), Ok(mut int)) => {
            tokio::select! {
                _ = term.recv() => {}
                _ = int.recv() => {}
            }
        }
        _ => {
            tracing::error!("can't install signal handlers; stop with Ctrl-C");
            let _ = tokio::signal::ctrl_c().await;
        }
    }
}

async fn telnet_loop(app: Arc<App>, listener: TcpListener) {
    loop {
        let (mut stream, addr) = match listener.accept().await {
            Ok(x) => x,
            Err(e) => {
                tracing::warn!(error = %e, "telnet accept failed");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let _ = stream.set_nodelay(true);
        let app = app.clone();
        tokio::spawn(async move {
            let addr = if app.config.telnet.proxy_protocol {
                match proxy::read_header(&mut stream, addr).await {
                    Ok(caller) => caller,
                    Err(e) => {
                        tracing::debug!(%addr, error = %e, "telnet: no usable PROXY header");
                        return;
                    }
                }
            } else {
                addr
            };
            match lantern_telnet::accept(stream, addr.to_string()).await {
                Ok(session) => session::run(app, session, "telnet").await,
                Err(e) => tracing::debug!(%addr, error = %e, "telnet negotiation failed"),
            }
        });
    }
}
