//! Menu command prompts (main and files) and the general commands.

use chrono::Utc;
use lantern_core::NodeActivity;
use lantern_term::widgets::{self, CommandAction, LineOpts};
use lantern_term::{markup, TermError};

use super::{chat, doors, files, mail, messages, transfer, Caller, Flow, FlowResult};
use crate::app::VERSION;
use crate::menu::{layout, Menu, MenuCommand};

/// Width of the menu's title and footer rules.
const RULE_WIDTH: usize = 69;

enum Next {
    Continue,
    /// Leave this menu (back to the one that called it).
    Back,
    LogOff,
}

pub async fn run(c: &mut Caller) -> FlowResult<()> {
    c.set_activity(NodeActivity::MainMenu);
    run_menu(c, "main").await?;
    Ok(())
}

/// Name shown in a menu's prompt and screen headers: the current message area for the
/// main menu, the current library for the files menu.
fn area_for(c: &Caller, menu_name: &str, menu: &Menu) -> String {
    match menu_name {
        "files" => files::area_name(c, &menu.area),
        _ => messages::area_name(c, &menu.area),
    }
}

/// Run a menu's command prompt until the caller leaves it. Returns true if they logged off.
async fn run_menu(c: &mut Caller, name: &str) -> FlowResult<bool> {
    let app = c.app.clone();
    let theme = app.theme.clone();
    let menu = app
        .menu(name)
        .ok_or_else(|| Flow::Internal(format!("menu {name} missing")))?;
    let user = c
        .user
        .clone()
        .ok_or_else(|| Flow::Internal("menu without a user".into()))?;
    let commands: Vec<&MenuCommand> = menu.visible(user.access.bbs);
    let items = Menu::bar_items(&commands);
    if name == "main" {
        // Make sure there's a current area for the prompt.
        messages::current_area(c).await?;
    }
    c.term.newline();
    if menu.auto_display(user.help_level) {
        show_menu(c, menu, &commands);
    }
    let mut sel = 0;
    loop {
        // Pages and chat requests show up at the prompt.
        chat::handle_events(c).await?;
        let area = area_for(c, name, menu);
        let prompt = c.f("menu.prompt", &[("area_name", &area)]);
        c.term.newline();
        let was = c.term.arm_attention(true);
        let action = widgets::command_line(&mut c.term, &theme, &prompt, &items, sel).await;
        c.term.arm_attention(was);
        let action = match action {
            Err(TermError::Attention) => {
                // Something arrived while waiting: show it, then redraw the prompt.
                c.term.newline();
                c.term.newline();
                continue;
            }
            other => other?,
        };
        match action {
            CommandAction::Help(i) => {
                sel = i;
                show_command_help(c, &prompt, commands[i]);
            }
            CommandAction::Run(i) => {
                sel = i;
                match dispatch(c, name, menu, &commands, commands[i]).await? {
                    Next::Continue => {}
                    Next::Back => return Ok(false),
                    Next::LogOff => return Ok(true),
                }
            }
        }
    }
}

async fn dispatch(
    c: &mut Caller,
    menu_name: &str,
    menu: &Menu,
    commands: &[&MenuCommand],
    cmd: &MenuCommand,
) -> FlowResult<Next> {
    tracing::debug!(action = %cmd.action, node = %c.lease.number(), "command");
    let area = area_for(c, menu_name, menu);
    match cmd.action.as_str() {
        "menu.show" => show_menu(c, menu, commands),
        "menu.back" => return Ok(Next::Back),
        "time" => time_info(c, &area),
        "who" => who(c).await,
        "version" => version(c),
        "logoff" => {
            if goodbye(c, &area).await? {
                return Ok(Next::LogOff);
            }
        }
        "messages.list" => messages::list(c).await?,
        "messages.jump" => {
            c.term.newline();
            messages::jump(c).await?
        }
        "messages.scan" => messages::scan(c).await?,
        "messages.read" => messages::read(c).await?,
        "messages.post" => messages::post_command(c).await?,
        "messages.new" => messages::new_scan(c, true).await?,
        "messages.kill" => {
            c.term.newline();
            messages::kill(c).await?
        }
        "mail" => mail::command(c).await?,
        "chat" => chat::command(c).await?,
        "doors" => {
            c.term.newline();
            doors::run(c, &area).await?
        }
        "files" => {
            if files::enter(c).await? && Box::pin(run_menu(c, "files")).await? {
                return Ok(Next::LogOff);
            }
        }
        "files.list" => files::list(c).await?,
        "files.search" => files::search(c).await?,
        "files.areas" => files::areas(c).await?,
        "files.jump" => {
            c.term.newline();
            files::jump(c).await?
        }
        "files.download" => {
            c.term.newline();
            transfer::download(c).await?
        }
        "files.upload" => {
            c.term.newline();
            transfer::upload(c).await?
        }
        "files.protocol" => transfer::choose_protocol_command(c).await?,
        _ => {
            let msg = c.s("common.not_available");
            c.sayln(&msg);
        }
    }
    Ok(Next::Continue)
}

/// Two-column menu between dashed rules, printed below the prompt (no screen clear).
pub(super) fn show_menu(c: &mut Caller, menu: &Menu, commands: &[&MenuCommand]) {
    let theme = c.app.theme.clone();
    c.term.newline();
    print_rule(c, &format!("[ {} ]", menu.title));
    c.term.newline();
    for (left, right) in layout(commands) {
        let mut col = 0;
        for (i, entry) in [left, right].into_iter().enumerate() {
            let Some((key, text)) = entry else { continue };
            if i == 1 {
                c.term
                    .put(theme.normal, &" ".repeat(39usize.saturating_sub(col)));
            }
            // Hotkey letter in the command colour, the rest normal.
            let mut chars = text.chars();
            if let Some(first) = chars.next() {
                let attr = if first.to_ascii_uppercase() == key {
                    theme.command
                } else {
                    theme.normal
                };
                c.term.put(attr, &first.to_string());
            }
            c.term.put(theme.normal, chars.as_str());
            col = text.chars().count();
        }
        c.term.newline();
    }
    c.term.newline();
    let footer = c.s("menu.footer");
    print_rule(c, footer.trim());
}

/// A dashed rule with bracketed text centred in it: `-----[ Title ]-----`.
fn print_rule(c: &mut Caller, text: &str) {
    let theme = c.app.theme.clone();
    let dashes = RULE_WIDTH.saturating_sub(text.chars().count());
    c.term.put(theme.normal, &"-".repeat(dashes / 2));
    c.term.put(theme.heading, text);
    c.term.put(theme.normal, &"-".repeat(dashes - dashes / 2));
    c.term.newline();
}

/// `?` on a command: the prompt line again with a help tag, the description, then the
/// command's help text.
fn show_command_help(c: &mut Caller, prompt: &str, cmd: &MenuCommand) {
    let theme = c.app.theme.clone();
    // The command line left us two rows below the bar; redraw it as a static line.
    c.term.cursor_up(2);
    c.term.print("\r");
    markup::render(&mut c.term, &theme, theme.normal, prompt);
    c.term.put(theme.inverse, &format!("↓│↑ {} ", cmd.label));
    let tag = c.s("menu.help_tag");
    c.say(&tag);
    c.term.clear_eol();
    c.term.newline();
    c.term.put(theme.command, &cmd.desc);
    c.term.clear_eol();
    c.term.newline();
    c.term.newline();
    c.sayln(&cmd.help);
}

fn time_info(c: &mut Caller, area: &str) {
    let title = c.s("time.title");
    c.header(&title, area);
    c.term.newline();
    let now = Utc::now();
    let t = c.fmt_time(now, "format.time");
    let line = c.f("time.now", &[("time", &t)]);
    c.sayln(&line);
    if let Some((_, at)) = c.logged_in_at {
        let t = c.fmt_time(at, "format.time");
        let line = c.f("time.logged_on", &[("time", &t)]);
        c.sayln(&line);
    }
    let used = c.minutes_online().to_string();
    let line = c.f("time.elapsed", &[("minutes", &format!("{used:>3}"))]);
    c.sayln(&line);
    let left = c.minutes_left().to_string();
    let line = c.f("time.left", &[("minutes", &format!("{left:>3}"))]);
    c.sayln(&line);
    let d = c.fmt_time(now, "format.date");
    let line = c.f("time.date", &[("date", &d)]);
    c.sayln(&line);
}

/// Who's on: printed below the prompt (no screen clear), as in the reference.
async fn who(c: &mut Caller) {
    chat::print_nodes(c).await;
}

fn version(c: &mut Caller) {
    c.term.newline();
    let l1 = c.f("version.line1", &[("version", VERSION)]);
    c.sayln(&l1);
    let l2 = c.s("version.line2");
    c.sayln(&l2);
}

/// Returns true if the caller logged off.
async fn goodbye(c: &mut Caller, area: &str) -> FlowResult<bool> {
    let theme = c.app.theme.clone();
    let title = c.s("goodbye.title");
    c.header(&title, area);
    c.term.newline();
    let q = c.s("goodbye.confirm");
    let labels = c.yes_no_labels();
    if !widgets::yes_no(
        &mut c.term,
        &theme,
        &format!("{q} "),
        theme.prompt,
        &labels,
        false,
        true,
    )
    .await?
    {
        return Ok(false);
    }
    c.set_activity(NodeActivity::LoggingOff);
    c.term.newline();
    let p = c.s("goodbye.quote_prompt");
    c.sayln(&p);
    let marker = c.s("common.input_marker");
    c.say(&marker);
    let quote = widgets::read_line(&mut c.term, &LineOpts::text(&theme, 70)).await?;
    c.term.newline();
    c.term.newline();

    let now = c.fmt_time(Utc::now(), "format.datetime");
    let line = c.f("goodbye.logged_off", &[("date", now.trim())]);
    c.sayln(&line);
    let mins = c.minutes_online().to_string();
    let line = c.f("goodbye.elapsed", &[("minutes", &mins)]);
    c.sayln(&line);
    c.term.newline();
    let line = c.f("goodbye.thanks", &[("bbs", &c.app.config.bbs.name)]);
    c.sayln(&line);
    c.term.color(theme.normal);
    c.term.flush().await?;

    if let Some(call) = c.call.take() {
        let q = quote.trim();
        c.app
            .store
            .end_call(call, (!q.is_empty()).then_some(q))
            .await?;
    }
    if let Some(u) = &c.user {
        tracing::info!(user = %u.name, node = %c.lease.number(), "logged off");
    }
    Ok(true)
}
