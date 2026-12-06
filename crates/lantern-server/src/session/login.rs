//! Answering the call: ANSI detection, welcome screen, login, new-user menu, logon.

use std::time::Duration;

use chrono::Utc;
use lantern_core::{normalize_user_name, NameError, NodeActivity, User};
use lantern_store::Login;
use lantern_term::widgets::{self, LineOpts};
use lantern_term::{Key, Theme};
use tokio::time::Instant;

use super::{register, Caller, Flow, FlowResult};
use crate::app::VERSION;

/// Row the name prompt sits on below the welcome art (as in the reference layout).
const NAME_PROMPT_ROW: u16 = 19;
/// How long to wait for a reply to the ANSI cursor-position probe.
const ANSI_PROBE_WAIT: Duration = Duration::from_millis(1500);

/// Greet the caller and work out whether their terminal does ANSI.
pub async fn answer(c: &mut Caller) -> FlowResult<()> {
    c.term.set_ansi(false);
    let node = c.lease.number().to_string();
    let banner = c.f(
        "connect.banner",
        &[
            ("bbs", &c.app.config.bbs.name),
            ("version", VERSION),
            ("node", &node),
        ],
    );
    c.term.newline();
    let plain = lantern_term::markup::plain(&c.app.theme, &banner);
    c.term.println(&plain);
    c.term.newline();

    // Ask the terminal where its cursor is; only ANSI terminals answer.
    c.term.request_cursor_position();
    let deadline = Instant::now() + ANSI_PROBE_WAIT;
    let mut ansi = false;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match c.term.read_key_timeout(left).await? {
            Some(Key::CursorReport(..)) => {
                ansi = true;
                break;
            }
            Some(_) => continue, // typed ahead; ignore
            None => break,
        }
    }
    if !ansi {
        let prompt = lantern_term::markup::plain(&c.app.theme, &c.s("connect.graphics_prompt"));
        c.term.print(&prompt);
        loop {
            match c.term.read_key().await? {
                Key::Char('c' | 'C') | Key::Enter => {
                    c.term.println("C");
                    ansi = true;
                    break;
                }
                Key::Char('n' | 'N') => {
                    c.term.println("N");
                    break;
                }
                _ => {}
            }
        }
    }
    c.term.set_ansi(ansi);
    tracing::debug!(ansi, info = ?c.term.info(), "terminal detected");
    Ok(())
}

fn draw_welcome(c: &mut Caller) {
    c.term.clear_screen();
    if c.term.ansi() {
        if let Some(art) = c.app.welcome_ans.clone() {
            c.term.write_ans(&art);
        }
        c.term.goto(NAME_PROMPT_ROW, 1);
    } else {
        c.term.println(&c.app.config.bbs.name);
        c.term.newline();
    }
}

fn name_error_reason(c: &Caller, e: &NameError) -> String {
    c.s(match e {
        NameError::Empty => "login.reason_empty",
        NameError::TooLong => "login.reason_too_long",
        NameError::BadCharacter => "login.reason_characters",
        NameError::Reserved => "login.reason_reserved",
    })
}

async fn read_input(c: &mut Caller, opts: &LineOpts) -> FlowResult<String> {
    let marker = c.s("common.input_marker");
    c.say(&marker);
    let s = widgets::read_line(&mut c.term, opts).await?;
    c.term.newline();
    Ok(s)
}

/// Find out who is calling: log in, register, or come in as a guest.
pub async fn identify(c: &mut Caller, preauth: Option<String>) -> FlowResult<User> {
    if let Some(name) = preauth {
        if let Some(user) = c.app.store.user_by_name(&name).await? {
            return Ok(user);
        }
    }
    let theme: Theme = c.app.theme.clone();
    draw_welcome(c);
    let mut bad_passwords = 0;
    loop {
        let prompt = c.s("login.name_prompt");
        c.sayln(&prompt);
        let raw = read_input(c, &LineOpts::text(&theme, lantern_core::MAX_NAME_LEN)).await?;
        if raw.trim().is_empty() {
            continue;
        }
        if raw.trim().eq_ignore_ascii_case("NEW") {
            match new_user_menu(c, None).await? {
                Some(user) => return Ok(user),
                None => {
                    c.term.newline();
                    continue;
                }
            }
        }
        // Reserved names (SYSOP) can log in; only registration refuses them.
        let name = match normalize_user_name(&raw) {
            Ok(n) => n,
            Err(e) => {
                let reason = name_error_reason(c, &e);
                let msg = c.f("login.bad_name", &[("reason", &reason)]);
                c.sayln(&msg);
                c.term.newline();
                continue;
            }
        };
        if c.app.is_guest(&name) {
            let msg = c.s("login.guest_by_name");
            c.sayln(&msg);
            c.term.newline();
            continue;
        }
        if c.app.store.user_by_name(&name).await?.is_none() {
            let q = c.f("login.not_on_file", &[("name", &name)]);
            let labels = c.yes_no_labels();
            if widgets::yes_no(&mut c.term, &theme, &q, theme.normal, &labels, true, false).await? {
                if let Some(user) = new_user_menu(c, Some(name)).await? {
                    return Ok(user);
                }
            }
            c.term.newline();
            continue;
        }
        let prompt = c.s("login.password_prompt");
        c.say(&prompt);
        let password = widgets::read_line(&mut c.term, &LineOpts::password(&theme, 40)).await?;
        c.term.newline();
        match c.app.store.login(&name, &password).await? {
            Login::Ok(user) => return Ok(user),
            Login::Locked => {
                tracing::info!(user = %name, node = %c.lease.number(), "locked account");
                let msg = c.s("login.locked");
                c.sayln(&msg);
                c.term.newline();
                c.term.newline();
            }
            Login::BadPassword | Login::NoSuchUser => {
                tracing::info!(user = %name, node = %c.lease.number(), "bad password");
                bad_passwords += 1;
                let msg = c.s("login.bad_password");
                c.sayln(&msg);
                if bad_passwords >= c.app.config.limits.login_attempts {
                    let msg = c.s("login.too_many_tries");
                    c.sayln(&msg);
                    return Err(Flow::Hangup);
                }
                c.term.newline();
                c.term.newline();
            }
        }
    }
}

/// The new-caller menu. With `name`, the caller already typed a name that isn't on file
/// and agreed to register, so go straight to registration; giving up there lands on this
/// menu, as giving up after `R` does.
async fn new_user_menu(c: &mut Caller, name: Option<String>) -> FlowResult<Option<User>> {
    if let Some(name) = name {
        if let Some(user) = register_or_refuse(c, Some(name)).await? {
            return Ok(Some(user));
        }
    }
    loop {
        c.term.clear_screen();
        c.term.newline();
        let title = c.f("newuser.title", &[("bbs", &c.app.config.bbs.name)]);
        c.sayln(&title);
        c.term.newline();
        let choose = c.s("newuser.choose");
        c.sayln(&choose);
        c.term.newline();
        for key in [
            "newuser.register",
            "newuser.guest",
            "newuser.chat",
            "newuser.reenter",
            "newuser.disconnect",
        ] {
            let s = c.s(key);
            c.sayln(&s);
        }
        c.term.newline();
        let prompt = c.s("newuser.prompt");
        c.say(&prompt);
        let choice = loop {
            if let Key::Char(ch) = c.term.read_key().await? {
                let ch = ch.to_ascii_uppercase();
                if "RGCED".contains(ch) {
                    let theme = c.app.theme.clone();
                    c.term.put(theme.input, &ch.to_string());
                    c.term.newline();
                    break ch;
                }
            }
        };
        c.term.newline();
        match choice {
            'R' => {
                if let Some(user) = register_or_refuse(c, None).await? {
                    return Ok(Some(user));
                }
            }
            'G' => {
                let g = &c.app.config.guest;
                if g.enabled {
                    if let Some(user) = c.app.store.user_by_name(&g.name).await? {
                        return Ok(Some(user));
                    }
                }
                let msg = c.s("newuser.guest_closed");
                c.sayln(&msg);
                c.press_enter().await?;
            }
            'C' => {
                // Paging the sysop arrives with node chat (Phase 3).
                let msg = c.s("newuser.chat_unavailable");
                c.sayln(&msg);
                c.press_enter().await?;
            }
            'E' => {
                draw_welcome(c);
                return Ok(None);
            }
            _ => return Err(Flow::Hangup),
        }
    }
}

async fn register_or_refuse(c: &mut Caller, name: Option<String>) -> FlowResult<Option<User>> {
    if !c.app.config.new_users.allow {
        let msg = c.s("newuser.closed");
        c.term.newline();
        c.sayln(&msg);
        c.press_enter().await?;
        return Ok(None);
    }
    register::run(c, name).await
}

/// Record the call and show the logon sequence.
pub async fn logon(c: &mut Caller, user: User) -> FlowResult<()> {
    let app = c.app.clone();
    let theme = app.theme.clone();
    let previous_call = user.last_call;
    let (call, number) = app
        .store
        .start_call(&user, c.lease.number(), c.transport)
        .await?;
    let user = app.store.user_by_id(user.id).await?.unwrap_or(user);
    c.call = Some(call);
    c.logged_in_at = Some((Instant::now(), Utc::now()));
    c.set_deadline(Duration::from_secs(u64::from(user.time_limit_minutes) * 60));
    c.user = Some(user.clone());
    c.set_activity(NodeActivity::LoggingIn);
    tracing::info!(user = %user.name, node = %c.lease.number(), call = call.0, "logged in");

    let area = super::messages::current_area(c)
        .await?
        .map(|a| a.name)
        .unwrap_or_else(|| app.main_menu().area.clone());
    c.header("", &area);
    let now = c.fmt_time(Utc::now(), "format.datetime");
    let welcome = c.f(
        "logon.welcome",
        &[
            ("bbs", &app.config.bbs.name),
            ("name", &user.name),
            ("date", now.trim()),
        ],
    );
    c.sayln(&welcome);
    match previous_call {
        Some(t) => {
            let d = c.fmt_time(t, "format.date");
            let line = c.f("logon.last_call", &[("date", d.trim())]);
            c.sayln(&line);
        }
        None => {
            let line = c.s("logon.first_call");
            c.sayln(&line);
        }
    }
    let line = c.f(
        "logon.caller_number",
        &[
            ("number", &number.to_string()),
            ("count", &user.total_calls.to_string()),
        ],
    );
    c.sayln(&line);
    let line = c.s("logon.signing_in");
    c.sayln(&line);
    c.term.newline();
    if let Some(last) = app.store.last_caller(Some(call)).await? {
        match last.quote {
            Some(q) => {
                let line = c.f("logon.last_caller_quote", &[("name", &last.name)]);
                c.sayln(&line);
                let line = c.f("logon.quote_line", &[("quote", &q)]);
                c.sayln(&line);
            }
            None => {
                let line = c.f("logon.last_caller", &[("name", &last.name)]);
                c.sayln(&line);
            }
        }
        c.term.newline();
    }
    let mins = c.minutes_left().to_string();
    let line = c.f("logon.time_left", &[("minutes", &mins)]);
    c.sayln(&line);
    c.term.newline();
    c.term.newline();
    c.press_enter().await?;
    c.term.color(theme.normal);

    // Mailbox check, then (if anything is new) offer a new-message scan.
    super::mail::logon_check(c).await?;
    let u = c
        .user
        .clone()
        .ok_or_else(|| Flow::Internal("logon without user".into()))?;
    let new_total: u32 = app
        .store
        .new_counts(u.id, u.access.bbs)
        .await?
        .iter()
        .map(|n| n.new)
        .sum();
    if new_total > 0 {
        c.term.newline();
        let prompt = c.s("newscan.offer");
        if super::ui::yes_no(c, &prompt, theme.normal, true).await? {
            super::messages::new_scan(c, false).await?;
        }
    }
    Ok(())
}
