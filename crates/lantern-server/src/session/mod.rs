//! One caller's session, from connect to hang-up.

mod chat;
mod doors;
mod files;
mod login;
mod mail;
mod main_menu;
mod messages;
mod register;
mod transfer;
mod ui;

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use lantern_core::{FileArea, FileEntry, MessageArea, NodeActivity, User};
use lantern_store::{CallId, StoreError};
use lantern_term::widgets::{self, YesNoLabels};
use lantern_term::{markup, Interrupt, Session, TermError, Terminal};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::app::App;
use crate::nodes::{ConsoleEvent, NodeEvent, NodeLease};

/// Why a session flow stopped early.
#[derive(Debug, thiserror::Error)]
pub enum Flow {
    #[error(transparent)]
    Term(#[from] TermError),
    /// We decided to hang up (too many bad passwords, caller chose Disconnect, logoff).
    #[error("hang up")]
    Hangup,
    #[error("internal error: {0}")]
    Internal(String),
}

impl From<StoreError> for Flow {
    fn from(e: StoreError) -> Flow {
        Flow::Internal(e.to_string())
    }
}

pub type FlowResult<T> = Result<T, Flow>;

/// Everything a screen needs about the current caller.
pub struct Caller {
    pub app: Arc<App>,
    pub term: Terminal,
    pub lease: NodeLease,
    pub transport: &'static str,
    pub user: Option<User>,
    pub call: Option<CallId>,
    pub logged_in_at: Option<(Instant, DateTime<Utc>)>,
    /// Current message area.
    pub area: Option<MessageArea>,
    /// Current file library.
    pub file_area: Option<FileArea>,
    /// Files tagged for download this call.
    pub tagged: Vec<FileEntry>,
    /// Transfer protocol picked this call (asked once, then reused).
    pub protocol: Option<lantern_xfer::Protocol>,
    /// Pages and chat requests for this node.
    pub inbox: tokio::sync::mpsc::UnboundedReceiver<NodeEvent>,
    /// When the current call must end.
    deadline: watch::Sender<Instant>,
}

impl Caller {
    pub fn s(&self, key: &str) -> String {
        self.app.strings.get(key).to_owned()
    }

    pub fn f(&self, key: &str, args: &[(&str, &str)]) -> String {
        self.app.strings.fmt(key, args)
    }

    /// Print a strings-table entry (with markup), starting in the normal colour.
    pub fn say(&mut self, text: &str) {
        let theme = self.app.theme.clone();
        markup::render(&mut self.term, &theme, theme.normal, text);
    }

    pub fn sayln(&mut self, text: &str) {
        self.say(text);
        self.term.newline();
    }

    pub fn yes_no_labels(&self) -> YesNoLabels {
        YesNoLabels {
            yes: self.s("common.yes"),
            no: self.s("common.no"),
        }
    }

    pub async fn press_enter(&mut self) -> FlowResult<()> {
        let theme = self.app.theme.clone();
        let prompt = self.s("common.press_enter");
        widgets::press_enter(&mut self.term, &theme, &prompt).await?;
        Ok(())
    }

    /// Clear the screen and draw the standard header: title top-left, area name
    /// right-aligned on row 1.
    pub fn header(&mut self, title: &str, area: &str) {
        let theme = self.app.theme.clone();
        self.term.clear_screen();
        let width = usize::from(self.term.info().width.clamp(40, 80));
        let title_len = markup::visible_len(&theme, title);
        let area_len = area.chars().count();
        markup::render(&mut self.term, &theme, theme.heading, title);
        if title_len + area_len < width {
            self.term
                .put(theme.normal, &" ".repeat(width - title_len - area_len));
            self.term.put(theme.alternate, area);
        }
        self.term.newline();
    }

    pub fn fmt_time(&self, t: DateTime<Utc>, key: &str) -> String {
        t.with_timezone(&Local)
            .format(self.app.strings.get(key))
            .to_string()
    }

    pub fn minutes_online(&self) -> u64 {
        self.logged_in_at
            .map(|(i, _)| i.elapsed().as_secs() / 60)
            .unwrap_or(0)
    }

    pub fn time_left(&self) -> Duration {
        self.deadline
            .borrow()
            .saturating_duration_since(Instant::now())
    }

    pub fn minutes_left(&self) -> u64 {
        self.deadline
            .borrow()
            .saturating_duration_since(Instant::now())
            .as_secs()
            / 60
    }

    pub fn set_deadline(&self, from_now: Duration) {
        self.deadline.send_replace(Instant::now() + from_now);
    }

    /// Completes when the server interrupts this call (shutdown, kick, time up): the
    /// cancel signal for work done in raw mode (transfers, doors).
    pub fn interrupted(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        let mut interrupts = self.term.interrupt_watch();
        async move {
            if interrupts.wait_for(|i| i.is_some()).await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }

    /// The error that ends the call after raw-mode work stopped early because the
    /// caller hung up or the server interrupted it; `None` if the call goes on.
    pub fn raw_end_error(&self, end: lantern_xfer::End) -> Option<Flow> {
        match end {
            lantern_xfer::End::Disconnected => Some(Flow::Term(TermError::Disconnected)),
            lantern_xfer::End::Cancelled => self
                .term
                .interrupt_watch()
                .borrow()
                .clone()
                .map(|i| Flow::Term(TermError::Interrupted(i))),
            _ => None,
        }
    }

    pub fn set_activity(&self, activity: NodeActivity) {
        self.lease
            .update(self.user.as_ref().map(|u| u.name.clone()), activity);
    }
}

/// Watches for server shutdown and the call's deadline, and interrupts the terminal.
fn spawn_limiter(
    mut shutdown: watch::Receiver<Option<Interrupt>>,
    mut deadline: watch::Receiver<Instant>,
    mut kick: tokio::sync::mpsc::UnboundedReceiver<String>,
    interrupt: watch::Sender<Option<Interrupt>>,
) {
    tokio::spawn(async move {
        loop {
            if let Some(i) = shutdown.borrow_and_update().clone() {
                interrupt.send_replace(Some(i));
                return;
            }
            let when = *deadline.borrow_and_update();
            tokio::select! {
                r = shutdown.changed() => if r.is_err() { return },
                r = deadline.changed() => if r.is_err() { return },
                Some(msg) = kick.recv() => {
                    interrupt.send_replace(Some(Interrupt::Kicked(msg)));
                    return;
                }
                _ = tokio::time::sleep_until(when) => {
                    interrupt.send_replace(Some(Interrupt::TimeUp));
                    return;
                }
                _ = interrupt.closed() => return,
            }
        }
    });
}

/// Run a caller's session to completion. Never panics; errors end only this session.
pub async fn run(app: Arc<App>, session: Session, transport: &'static str) {
    let peer = session.peer.clone();
    let Some((lease, channels)) = app.nodes.acquire(transport).await else {
        tracing::info!(%peer, transport, "all nodes busy");
        let (_tx, rx) = watch::channel(None);
        let mut term = Terminal::new(session, rx);
        let msg = app.strings.get("connect.all_busy").to_owned();
        term.println(&markup::plain(&app.theme, &msg));
        term.close().await;
        return;
    };
    let node = lease.number();
    tracing::info!(%peer, %node, transport, "caller connected");

    let (interrupt_tx, interrupt_rx) = watch::channel(None);
    let login_limit = Duration::from_secs(app.config.limits.login_time_limit_secs);
    let (deadline_tx, deadline_rx) = watch::channel(Instant::now() + login_limit);
    spawn_limiter(
        app.shutdown.clone(),
        deadline_rx,
        channels.kick,
        interrupt_tx,
    );

    let preauth = session.preauth_user.clone();
    let mut term = Terminal::new(session, interrupt_rx);
    term.set_attention(channels.attention);
    // Mirror output to the sysop console while one is watching.
    // The console always gets UTF-8, whatever the caller's charset.
    let nodes = app.nodes.clone();
    let info = term.info_watch();
    term.set_output_tap(Box::new(move |bytes: &[u8]| {
        if nodes.console_connected() {
            let data = match info.borrow().charset {
                lantern_term::Charset::Cp437 => lantern_term::cp437::stream_to_utf8(bytes),
                lantern_term::Charset::Utf8 => bytes.to_vec(),
            };
            nodes.to_console(ConsoleEvent::Output {
                node,
                data: Arc::new(data),
            });
        }
    }));
    term.set_idle_timeout(Some(Duration::from_secs(
        app.config.limits.idle_timeout_secs,
    )));
    let mut caller = Caller {
        app: app.clone(),
        term,
        lease,
        transport,
        user: None,
        call: None,
        logged_in_at: None,
        area: None,
        file_area: None,
        tagged: Vec::new(),
        protocol: None,
        inbox: channels.inbox,
        deadline: deadline_tx,
    };

    let result = flow(&mut caller, preauth).await;
    let farewell = match &result {
        Ok(()) | Err(Flow::Hangup) | Err(Flow::Term(TermError::Disconnected)) => None,
        Err(Flow::Term(TermError::Idle)) => {
            let mins = (app.config.limits.idle_timeout_secs / 60)
                .max(1)
                .to_string();
            Some(caller.f("session.idle", &[("minutes", &mins)]))
        }
        Err(Flow::Term(TermError::Interrupted(Interrupt::TimeUp))) => {
            Some(if caller.user.is_some() {
                caller.s("session.time_up")
            } else {
                caller.s("session.login_time_up")
            })
        }
        Err(Flow::Term(TermError::Interrupted(Interrupt::Shutdown(_)))) => {
            Some(caller.s("session.shutdown"))
        }
        Err(Flow::Term(TermError::Interrupted(Interrupt::Kicked(msg)))) => {
            tracing::info!(%peer, %node, "caller disconnected by the sysop");
            Some(caller.f("session.kicked", &[("message", msg)]))
        }
        // An attention signal that escaped a screen: not fatal, but the flow is over.
        Err(Flow::Term(TermError::Attention)) => None,
        Err(Flow::Term(TermError::Io(e))) => {
            tracing::warn!(%peer, %node, error = %e, "session i/o error");
            None
        }
        Err(Flow::Internal(e)) => {
            tracing::error!(%peer, %node, error = %e, "session failed");
            Some(caller.s("error.internal"))
        }
    };
    if let Some(msg) = farewell {
        caller.term.newline();
        caller.term.newline();
        caller.sayln(&msg);
        let _ = caller.term.flush().await;
    }
    if let Some(call) = caller.call.take() {
        if let Err(e) = app.store.end_call(call, None).await {
            tracing::warn!(error = %e, "couldn't record end of call");
        }
    }
    caller.term.close().await;
    tracing::info!(%peer, %node, user = caller.user.as_ref().map(|u| u.name.as_str()), "caller disconnected");
}

async fn flow(caller: &mut Caller, preauth: Option<String>) -> FlowResult<()> {
    login::answer(caller).await?;
    let user = login::identify(caller, preauth).await?;
    login::logon(caller, user).await?;
    main_menu::run(caller).await
}
