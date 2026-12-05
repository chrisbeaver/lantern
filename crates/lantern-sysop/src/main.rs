//! lantern-sysop: local console for a running Lantern BBS.
//!
//! Connects to the server's sysop socket (see `paths.sysop_socket` in lantern.toml) and
//! shows the node table, a live view of one node's screen, split-screen chat, and a user
//! editor. Access is controlled by the socket's permissions (group `lantern`).

mod app;
mod ui;

use std::path::PathBuf;

use anyhow::Context;
use clap::Parser;
use crossterm::event::{Event, EventStream, KeyEventKind};
use futures::StreamExt;
use lantern_core::console::{ConsoleMessage, ConsoleRequest};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

use crate::app::App;

#[derive(Parser)]
#[command(
    name = "lantern-sysop",
    version,
    about = "Sysop console for Lantern BBS"
)]
struct Cli {
    /// The server's sysop socket.
    #[arg(long, default_value = "/run/lantern/sysop.sock")]
    socket: PathBuf,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let stream = UnixStream::connect(&cli.socket).await.with_context(|| {
        format!(
            "can't connect to {} - is lantern-server running, and are you in its group?",
            cli.socket.display()
        )
    })?;
    let mut terminal = ratatui::init();
    let result = run(&mut terminal, stream).await;
    ratatui::restore();
    result
}

async fn run(terminal: &mut ratatui::DefaultTerminal, stream: UnixStream) -> anyhow::Result<()> {
    let (r, mut w) = stream.into_split();
    let mut lines = BufReader::new(r).lines();
    let mut keys = EventStream::new();
    let mut app = App::new();
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(250));

    loop {
        terminal.draw(|f| ui::draw(f, &app))?;
        let requests: Vec<ConsoleRequest> = tokio::select! {
            line = lines.next_line() => match line? {
                Some(line) => {
                    match serde_json::from_str::<ConsoleMessage>(&line) {
                        Ok(msg) => app.on_message(msg),
                        Err(e) => app.status = format!("Error: unreadable message from server: {e}"),
                    }
                    Vec::new()
                }
                None => anyhow::bail!("the server closed the console connection"),
            },
            ev = keys.next() => match ev {
                Some(Ok(Event::Key(k))) if k.kind == KeyEventKind::Press => app.on_key(k),
                Some(Ok(_)) => Vec::new(),
                Some(Err(e)) => return Err(e.into()),
                None => return Ok(()),
            },
            _ = tick.tick() => Vec::new(),
        };
        for req in requests {
            let mut line = serde_json::to_vec(&req)?;
            line.push(b'\n');
            w.write_all(&line).await?;
        }
        if app.quit {
            return Ok(());
        }
    }
}
