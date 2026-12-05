//! The main command prompt and the commands Phase 1 implements.

use chrono::Utc;
use lantern_core::NodeActivity;
use lantern_term::markup;
use lantern_term::widgets::{self, CommandAction, LineOpts};

use super::{Caller, Flow, FlowResult};
use crate::app::VERSION;
use crate::menu::{layout, Menu, MenuCommand};

/// Width of the menu's title and footer rules.
const RULE_WIDTH: usize = 69;

enum Next {
    Continue,
    LogOff,
}

pub async fn run(c: &mut Caller) -> FlowResult<()> {
    let app = c.app.clone();
    let theme = app.theme.clone();
    let menu = app.main_menu();
    let user = c
        .user
        .clone()
        .ok_or_else(|| Flow::Internal("main menu without a user".into()))?;
    let commands: Vec<&MenuCommand> = menu.visible(user.access.bbs);
    let items = Menu::bar_items(&commands);
    c.set_activity(NodeActivity::MainMenu);

    c.term.newline();
    if menu.auto_display(user.help_level) {
        show_menu(c, menu, &commands);
    }
    let prompt = c.f("menu.prompt", &[("area_name", &menu.area)]);
    let mut sel = 0;
    loop {
        c.term.newline();
        match widgets::command_line(&mut c.term, &theme, &prompt, &items, sel).await? {
            CommandAction::Help(i) => {
                sel = i;
                show_command_help(c, &prompt, commands[i]);
            }
            CommandAction::Run(i) => {
                sel = i;
                match dispatch(c, menu, &commands, commands[i]).await? {
                    Next::Continue => {}
                    Next::LogOff => return Ok(()),
                }
            }
        }
    }
}

async fn dispatch(
    c: &mut Caller,
    menu: &Menu,
    commands: &[&MenuCommand],
    cmd: &MenuCommand,
) -> FlowResult<Next> {
    tracing::debug!(action = %cmd.action, node = %c.lease.number(), "command");
    match cmd.action.as_str() {
        "menu.show" => show_menu(c, menu, commands),
        "time" => time_info(c, &menu.area),
        "who" => who(c, &menu.area).await,
        "version" => version(c),
        "logoff" => {
            if goodbye(c, &menu.area).await? {
                return Ok(Next::LogOff);
            }
        }
        _ => {
            let msg = c.s("common.not_available");
            c.sayln(&msg);
        }
    }
    Ok(Next::Continue)
}

/// Two-column menu between dashed rules, printed below the prompt (no screen clear).
fn show_menu(c: &mut Caller, menu: &Menu, commands: &[&MenuCommand]) {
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

async fn who(c: &mut Caller, area: &str) {
    let title = c.s("who.title");
    c.header(&title, area);
    c.term.newline();
    let nodes = c.app.nodes.list().await;
    let line = c.f("who.active", &[("count", &nodes.len().to_string())]);
    c.sayln(&line);
    c.term.newline();
    for n in nodes {
        let activity = c.s(&format!("activity.{}", n.activity.key()));
        let name = n.user.unwrap_or_else(|| c.s("who.no_name"));
        let line = c.f(
            "who.line",
            &[
                ("node", &format!("{:>2}", n.node)),
                ("name", &name),
                ("activity", &activity),
            ],
        );
        c.sayln(&line);
    }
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
