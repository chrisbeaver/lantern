//! Public message areas: list/jump, scan, read, post/reply, new-message scan, kill.

use lantern_core::{reply_subject, Message, MessageArea, NewMessage, User, TO_ALL};
use lantern_editor::{EditorText, Header, Options, Outcome};
use lantern_term::widgets::{self, BarOpts};

use super::ui::{self, item, More, Pager};
use super::{Caller, Flow, FlowResult};

/// Column where the message header's second field ("Date:", "Read:") starts.
const HEADER_COL2: usize = 33;

pub fn user(c: &Caller) -> FlowResult<User> {
    c.user
        .clone()
        .ok_or_else(|| Flow::Internal("no user on a logged-in screen".into()))
}

/// The caller's current area, choosing the first readable one if none is set yet.
pub async fn current_area(c: &mut Caller) -> FlowResult<Option<MessageArea>> {
    if let Some(a) = &c.area {
        return Ok(Some(a.clone()));
    }
    let access = user(c)?.access.bbs;
    let first = c
        .app
        .store
        .message_areas(access)
        .await?
        .into_iter()
        .next()
        .map(|s| s.area);
    c.area = first.clone();
    Ok(first)
}

/// Name for prompts and headers: the current area, or the menu's fallback.
pub fn area_name(c: &Caller, fallback: &str) -> String {
    c.area
        .as_ref()
        .map(|a| a.name.clone())
        .unwrap_or_else(|| fallback.to_owned())
}

// ---- list and jump -------------------------------------------------------------------

async fn print_area_table(c: &mut Caller) -> FlowResult<()> {
    let theme = c.app.theme.clone();
    let access = user(c)?.access.bbs;
    let areas = c.app.store.message_areas(access).await?;
    let header = c.s("area.list_header");
    ui::inverse_bar(c, &header, false);
    let mut total = 0;
    for s in &areas {
        total += s.count;
        c.term.put(theme.normal, &ui::fit(&s.area.name, 10));
        c.term
            .put(theme.command, &ui::dotted(&s.area.description, 41));
        c.term.put(theme.normal, &format!("{:>6}", s.count));
        c.term.newline();
    }
    c.term.put(theme.normal, &" ".repeat(45));
    let label = c.s("area.total");
    c.term.put(theme.command, &ui::fit(&label, 9));
    c.term.put(theme.normal, &format!("{total:>6}"));
    c.term.newline();
    Ok(())
}

/// Ask for an area name (`?` lists them) and switch to it.
pub async fn jump(c: &mut Caller) -> FlowResult<()> {
    loop {
        let prompt = c.s("area.prompt");
        let name = ui::ask(c, &prompt, 12).await?;
        if name.is_empty() {
            return Ok(());
        }
        if name == "?" {
            c.term.newline();
            print_area_table(c).await?;
            c.term.newline();
            continue;
        }
        let access = user(c)?.access.bbs;
        match c.app.store.message_area(&name).await? {
            Some(a) if a.can_read(access) => {
                enter_area(c, a).await?;
                return Ok(());
            }
            _ => {
                let msg = c.s("area.not_found");
                c.sayln(&msg);
            }
        }
    }
}

/// List areas, then offer to jump (as the reference's List does).
pub async fn list(c: &mut Caller) -> FlowResult<()> {
    let title = c.s("area.list_title");
    let area = area_name(c, "");
    c.header(&title, &area);
    c.term.newline();
    print_area_table(c).await?;
    c.term.newline();
    jump(c).await
}

async fn enter_area(c: &mut Caller, area: MessageArea) -> FlowResult<()> {
    let u = user(c)?;
    let last = c.app.store.last_read(u.id, area.id).await?;
    let summary = c
        .app
        .store
        .message_areas(u.access.bbs)
        .await?
        .into_iter()
        .find(|s| s.area.id == area.id);
    let (count, high) = summary.map(|s| (s.count, s.high)).unwrap_or((0, 0));
    let new = if high > last {
        c.app
            .store
            .messages_from(area.id, last + 1, u32::MAX)
            .await?
            .len()
    } else {
        0
    };
    c.term.newline();
    let line = c.f("area.entered", &[("desc", &area.description)]);
    c.sayln(&line);
    let line = c.f(
        "area.counts",
        &[("count", &count.to_string()), ("new", &new.to_string())],
    );
    c.sayln(&line);
    c.area = Some(area);
    Ok(())
}

// ---- scan ----------------------------------------------------------------------------

fn scan_line(c: &mut Caller, m: &Message) {
    let theme = c.app.theme.clone();
    let date = c.fmt_time(m.posted_at, "format.short_date");
    c.term.put(theme.heading, &format!("{:>6}. ", m.number));
    c.term.put(theme.alternate, &format!("{date} "));
    c.term.put(theme.command, &ui::dotted(&m.from_name, 24));
    c.term.put(
        theme.heading,
        &format!(" {}", m.subject.chars().take(36).collect::<String>()),
    );
    c.term.newline();
}

pub async fn scan(c: &mut Caller) -> FlowResult<()> {
    let Some(area) = current_area(c).await? else {
        let msg = c.s("area.none");
        c.sayln(&msg);
        return Ok(());
    };
    let theme = c.app.theme.clone();
    let title = c.s("scan.title");
    c.header(&title, &area.name);
    c.term.newline();
    let items = vec![
        item(c, "scan.forward", "scan.forward_desc"),
        item(c, "scan.reverse", "scan.reverse_desc"),
        item(c, "scan.search", "scan.search_desc"),
        item(c, "scan.personal", "scan.personal_desc"),
        item(c, "scan.quit", "scan.quit_desc"),
    ];
    let opts = BarOpts {
        prompt: "",
        prompt_attr: theme.normal,
        show_desc: true,
    };
    let choice = widgets::lightbar(&mut c.term, &theme, &items, 0, &opts).await?;
    let mut msgs = c.app.store.messages_from(area.id, 1, u32::MAX).await?;
    match choice {
        Some(0) => {}
        Some(1) => msgs.reverse(),
        Some(2) => {
            c.term.newline();
            let prompt = c.s("scan.search_prompt");
            let text = ui::ask(c, &prompt, 40).await?.to_lowercase();
            if text.is_empty() {
                return Ok(());
            }
            msgs.retain(|m| {
                m.subject.to_lowercase().contains(&text)
                    || m.body.to_lowercase().contains(&text)
                    || m.from_name.to_lowercase().contains(&text)
            });
        }
        Some(3) => {
            let u = user(c)?;
            msgs.retain(|m| m.to_user == Some(u.id) || m.to_name.eq_ignore_ascii_case(&u.name));
        }
        _ => return Ok(()),
    }
    c.term.newline();
    c.term.newline();
    c.term.put(theme.normal, &area.description);
    c.term.newline();
    c.term.newline();
    if msgs.is_empty() {
        let msg = c.s("scan.none");
        c.sayln(&msg);
        return Ok(());
    }
    let mut pager = Pager::new(c, 8, false);
    for m in &msgs {
        if pager.line(c).await? == More::Stop {
            break;
        }
        scan_line(c, m);
    }
    c.term.newline();
    Ok(())
}

// ---- reading -------------------------------------------------------------------------

/// Draw one message on a cleared screen (pause mode) or continuing the listing.
async fn show_message(
    c: &mut Caller,
    m: &Message,
    high: u32,
    area: &str,
    clear: bool,
) -> FlowResult<()> {
    let theme = c.app.theme.clone();
    let replies = c.app.store.reply_count(m.id).await?;
    if clear {
        c.term.clear_screen();
    } else {
        c.term.newline();
    }
    let width = usize::from(c.term.info().width.clamp(40, 80));
    // Row 1: "Msg # n of m" ... "Date: ..." ... area
    let left1 = format!("{} {} ", c.s("read.label_msg"), m.number);
    let of = format!("{} {}", c.s("read.label_of"), high);
    c.term.put(theme.highlight, &left1);
    c.term.put(
        theme.heading,
        &ui::fit(&of, HEADER_COL2.saturating_sub(left1.chars().count())),
    );
    let date_label = format!("{} ", c.s("read.label_date"));
    let date = c.fmt_time(m.posted_at, "format.msg_date");
    c.term.put(theme.highlight, &date_label);
    c.term.put(theme.heading, &date);
    let used = HEADER_COL2 + date_label.chars().count() + date.chars().count();
    if clear && used + area.len() < width {
        c.term
            .put(theme.normal, &" ".repeat(width - used - area.len()));
        c.term.put(theme.alternate, area);
    }
    c.term.newline();
    // Row 2: "From: name" ... "Read: n times [k replies]"
    let from_label = format!("{} ", c.s("read.label_from"));
    c.term.put(theme.highlight, &from_label);
    c.term.put(
        theme.heading,
        &ui::fit(&m.from_name, HEADER_COL2 - from_label.chars().count()),
    );
    let read_label = format!("{} ", c.s("read.label_read"));
    c.term.put(theme.highlight, &read_label);
    let times = c.f("read.times", &[("count", &m.times_read.to_string())]);
    c.term.put(theme.heading, &format!("{times}  "));
    match replies {
        0 => {}
        1 => {
            let r = c.s("read.one_reply");
            c.term.put(theme.highlight, &r);
        }
        n => {
            let r = c.f("read.replies", &[("count", &n.to_string())]);
            c.term.put(theme.highlight, &r);
        }
    }
    c.term.newline();
    c.term.newline();
    let to_label = c.s("read.label_to");
    c.term.put(
        theme.normal,
        &" ".repeat(9usize.saturating_sub(to_label.chars().count() + 1)),
    );
    c.term.put(theme.highlight, &format!("{to_label} "));
    c.term.put(theme.heading, &m.to_name);
    c.term.newline();
    let subj_label = c.s("read.label_subject");
    c.term.put(theme.highlight, &format!("{subj_label} "));
    c.term.put(theme.heading, &m.subject);
    c.term.newline();
    c.term.newline();
    let mut pager = Pager::new(c, 6, false);
    for line in m.body.lines() {
        if pager.line(c).await? == More::Stop {
            break;
        }
        // Searchlight-style embedded colour codes (\LR ... \NO), as in imported messages.
        for (attr, text) in lantern_term::embedded::segments(line, theme.normal) {
            c.term.put(attr, &text);
        }
        c.term.newline();
    }
    c.term.newline();
    Ok(())
}

/// Read through `msgs` starting at index `start`. Pointers move forward as messages are
/// shown; `area` is `None` for mail. Returns when the caller quits or runs out.
pub async fn reader(
    c: &mut Caller,
    area: &MessageArea,
    mut msgs: Vec<Message>,
    start: usize,
    pause: bool,
) -> FlowResult<()> {
    if msgs.is_empty() {
        let msg = c.s("read.empty");
        c.sayln(&msg);
        return Ok(());
    }
    let theme = c.app.theme.clone();
    let u = user(c)?;
    let before = c.app.store.last_read(u.id, area.id).await?;
    let mut i = start.min(msgs.len() - 1);
    loop {
        let high = msgs.last().map(|m| m.number).unwrap_or(0);
        let m = msgs[i].clone();
        c.app.store.mark_read(m.id).await?;
        c.app
            .store
            .advance_last_read(u.id, area.id, m.number)
            .await?;
        let mut shown = m.clone();
        shown.times_read += 1;
        show_message(c, &shown, high, &area.name, pause).await?;
        if !pause {
            if i + 1 < msgs.len() {
                i += 1;
                continue;
            }
            break;
        }
        let can_kill = shown.from_user == Some(u.id) || u.access.is_sysop();
        let mut items = vec![
            item(c, "read.again", "read.again_desc"),
            item(c, "read.reply", "read.reply_desc"),
        ];
        if !area.is_mail {
            items.push(item(c, "read.mail", "read.mail_desc"));
        }
        items.push(item(c, "read.prev", "read.prev_desc"));
        let next_idx = items.len();
        items.push(item(c, "read.next", "read.next_desc"));
        items.push(item(c, "read.goto", "read.goto_desc"));
        if can_kill || area.is_mail {
            items.push(item(c, "read.kill", "read.kill_desc"));
        }
        items.push(item(c, "read.quit", "read.quit_desc"));
        let opts = BarOpts {
            prompt: "",
            prompt_attr: theme.normal,
            show_desc: true,
        };
        let pick = widgets::lightbar(&mut c.term, &theme, &items, next_idx, &opts).await?;
        let key = pick.map(|p| items[p].key);
        let keys = [
            hotkey(c, "read.again"),
            hotkey(c, "read.reply"),
            hotkey(c, "read.mail"),
            hotkey(c, "read.prev"),
            hotkey(c, "read.next"),
            hotkey(c, "read.goto"),
            hotkey(c, "read.kill"),
        ];
        let [again, reply, mail, prev, next, goto, kill] = keys;
        match key {
            Some(x) if x == again => {}
            Some(x) if x == reply => {
                if area.is_mail {
                    send_private_reply(c, &shown).await?;
                } else {
                    post(c, area, Some(&shown)).await?;
                    // The reply may be a new message in this sequence.
                    msgs = c.app.store.messages_from(area.id, 1, u32::MAX).await?;
                }
                c.press_enter().await?;
            }
            Some(x) if x == mail => {
                send_private_reply(c, &shown).await?;
                c.press_enter().await?;
            }
            Some(x) if x == prev => i = i.saturating_sub(1),
            Some(x) if x == next => {
                if i + 1 < msgs.len() {
                    i += 1;
                } else {
                    break;
                }
            }
            Some(x) if x == goto => {
                let prompt = c.s("read.goto_prompt");
                let n = ui::ask(c, &prompt, 6).await?;
                if let Ok(n) = n.parse::<u32>() {
                    if let Some(j) = msgs.iter().position(|m| m.number >= n) {
                        i = j;
                    }
                }
            }
            Some(x) if x == kill => {
                let prompt = c.s("read.kill_confirm");
                if ui::yes_no(c, &prompt, theme.prompt, false).await? {
                    c.app.store.delete_message(shown.id).await?;
                    msgs.remove(i);
                    let msg = c.s("read.killed");
                    c.sayln(&msg);
                    if msgs.is_empty() {
                        return Ok(());
                    }
                    i = i.min(msgs.len() - 1);
                    c.press_enter().await?;
                }
            }
            _ => break,
        }
    }
    if !area.is_mail {
        end_of_area(c, area, before).await?;
    }
    Ok(())
}

/// "No more messages" and what to do next: carry on, post, or leave them marked new.
async fn end_of_area(c: &mut Caller, area: &MessageArea, before: u32) -> FlowResult<()> {
    let theme = c.app.theme.clone();
    let end = c.s("read.end");
    c.sayln(&end);
    c.term.newline();
    let items = vec![
        item(c, "read.continue", "read.continue_desc"),
        item(c, "read.post", "read.post_desc"),
        item(c, "read.unmark", "read.unmark_desc"),
    ];
    let prompt = c.s("read.next_step");
    let opts = BarOpts {
        prompt: &prompt,
        prompt_attr: theme.normal,
        show_desc: true,
    };
    match widgets::lightbar(&mut c.term, &theme, &items, 0, &opts).await? {
        Some(1) => post(c, area, None).await?,
        Some(2) => {
            let u = user(c)?;
            c.app.store.set_last_read(u.id, area.id, before).await?;
        }
        _ => {}
    }
    Ok(())
}

/// The Read command: pick a starting number, choose pause mode, read.
pub async fn read(c: &mut Caller) -> FlowResult<()> {
    let Some(area) = current_area(c).await? else {
        let msg = c.s("area.none");
        c.sayln(&msg);
        return Ok(());
    };
    let title = c.s("read.title");
    c.header(&title, &area.name);
    c.term.newline();
    let msgs = c.app.store.messages_from(area.id, 1, u32::MAX).await?;
    let (Some(first), Some(last)) = (msgs.first(), msgs.last()) else {
        let msg = c.s("read.empty");
        c.sayln(&msg);
        return Ok(());
    };
    let (low, high) = (first.number, last.number);
    let prompt = c.f(
        "read.number_prompt",
        &[("low", &low.to_string()), ("high", &high.to_string())],
    );
    let answer = ui::ask(c, &prompt, 6).await?;
    let start_no = answer.parse::<u32>().unwrap_or(low);
    let Some(start) = msgs.iter().position(|m| m.number >= start_no) else {
        let msg = c.s("read.empty");
        c.sayln(&msg);
        return Ok(());
    };
    let theme = c.app.theme.clone();
    let prompt = c.s("read.pause_prompt");
    let pause = ui::yes_no(c, &prompt, theme.normal, true).await?;
    reader(c, &area, msgs, start, pause).await
}

// ---- posting -------------------------------------------------------------------------

pub fn editor_text(c: &Caller) -> EditorText {
    let ed = |k: &str| c.s(&format!("editor.{k}"));
    EditorText {
        key_bar: ed("key_bar"),
        insert: ed("insert"),
        overwrite: ed("overwrite"),
        help_pages: vec![ed("help1"), ed("help2")],
        help_next: ed("help_next"),
        command_prompt: ed("command_prompt"),
        commands: [
            item(c, "editor.continue", "editor.continue_desc"),
            item(c, "editor.abort", "editor.abort_desc"),
            item(c, "editor.save", "editor.save_desc"),
        ],
        abort_confirm: ed("abort_confirm"),
        yes_no: c.yes_no_labels(),
        quote_title: ed("quote_title"),
        quote_bar: ed("quote_bar"),
        end_of_listing: ed("end_of_listing"),
        no_quote: ed("no_quote"),
        not_available: ed("not_available"),
        line_intro: c.f(
            "editor.line_intro",
            &[("lines", &c.app.config.messages.max_lines.to_string())],
        ),
        line_prompt: ed("line_prompt"),
    }
}

/// Collect To and Subject, then run the editor. Returns the finished message or `None`
/// if the caller gave up.
async fn compose(
    c: &mut Caller,
    area: &MessageArea,
    title_key: &str,
    to: Option<String>,
    subject: String,
    reply: Option<&Message>,
    private: bool,
) -> FlowResult<Option<NewMessage>> {
    let theme = c.app.theme.clone();
    let title = c.s(title_key);
    c.header(&title, &area.name);
    c.term.newline();
    let to_label = c.s("post.to_label");
    c.say(&to_label);
    let to_default = to.clone().unwrap_or_else(|| {
        if private {
            String::new()
        } else {
            c.s("post.to_all")
        }
    });
    let opts = widgets::LineOpts::text(&theme, lantern_core::MAX_NAME_LEN)
        .with_initial(to_default.clone());
    let to_input = widgets::read_line(&mut c.term, &opts).await?;
    c.term.newline();
    let to_input = to_input.trim();
    let to_input = if to_input.is_empty() {
        to_default.as_str()
    } else {
        to_input
    };
    let all = c.s("post.to_all");
    let (to_name, to_user) = if !private
        && (to_input.is_empty()
            || to_input.eq_ignore_ascii_case(&all)
            || to_input.eq_ignore_ascii_case(TO_ALL))
    {
        (all.clone(), None)
    } else {
        match lantern_core::normalize_user_name(to_input).ok() {
            Some(n) => match c.app.store.user_by_name(&n).await? {
                Some(u) => (u.name, Some(u.id)),
                None if !private => (n, None),
                None => {
                    let msg = c.f("post.unknown_user", &[("name", &n)]);
                    c.sayln(&msg);
                    return Ok(None);
                }
            },
            None => {
                let msg = c.f("post.unknown_user", &[("name", to_input)]);
                c.sayln(&msg);
                return Ok(None);
            }
        }
    };
    let subject_label = c.s("post.subject_label");
    c.say(&subject_label);
    let opts = widgets::LineOpts::text(&theme, 60).with_initial(subject);
    let subject = widgets::read_line(&mut c.term, &opts)
        .await?
        .trim()
        .to_owned();
    c.term.newline();
    if subject.is_empty() {
        let msg = c.s("post.no_subject");
        c.sayln(&msg);
        return Ok(None);
    }
    let header = Header {
        area: area.name.clone(),
        lines: vec![
            format!(
                "{to_label}{{input}}{}",
                lantern_term::markup::escape(&to_name)
            ),
            format!(
                "{subject_label}{{input}}{}",
                lantern_term::markup::escape(&subject)
            ),
        ],
    };
    let quote: Option<Vec<String>> = reply.map(|m| m.body.lines().map(str::to_owned).collect());
    let text = editor_text(c);
    let opts = Options {
        max_lines: c.app.config.messages.max_lines,
    };
    let outcome = lantern_editor::edit(
        &mut c.term,
        &theme,
        &header,
        Vec::new(),
        quote.as_deref(),
        &text,
        &opts,
    )
    .await?;
    // Leave the editor screen: put the cursor below the text area.
    let h = c.term.info().height;
    c.term.goto(h, 1);
    c.term.newline();
    match outcome {
        Outcome::Save(body) => Ok(Some(NewMessage {
            area: area.id,
            to_name,
            to_user,
            subject,
            body,
            reply_to: reply.map(|m| m.id),
        })),
        Outcome::Abort => {
            let msg = c.s("post.aborted");
            c.sayln(&msg);
            Ok(None)
        }
    }
}

/// Post in an area (or reply to `reply` there).
pub async fn post(c: &mut Caller, area: &MessageArea, reply: Option<&Message>) -> FlowResult<()> {
    let u = user(c)?;
    if !area.can_post(u.access.bbs) {
        let msg = c.s("post.no_access");
        c.sayln(&msg);
        return Ok(());
    }
    let (title, to, subject) = match reply {
        Some(m) => (
            "post.reply_title",
            Some(m.from_name.clone()),
            reply_subject(&m.subject),
        ),
        None => ("post.title", None, String::new()),
    };
    if let Some(new) = compose(c, area, title, to, subject, reply, false).await? {
        let saving = c.s("post.saving");
        c.sayln(&saving);
        let posted = c.app.store.post_message(&u, &new).await?;
        // Your own message doesn't count as new to you.
        c.app
            .store
            .advance_last_read(u.id, area.id, posted.number)
            .await?;
    }
    Ok(())
}

/// Reply privately (to the mailbox of the message's writer).
pub async fn send_private_reply(c: &mut Caller, to: &Message) -> FlowResult<()> {
    let mail = c.app.store.mail_area().await?;
    let u = user(c)?;
    if let Some(new) = compose(
        c,
        &mail,
        "post.private_title",
        Some(to.from_name.clone()),
        reply_subject(&to.subject),
        Some(to),
        true,
    )
    .await?
    {
        let saving = c.s("post.saving");
        c.sayln(&saving);
        c.app.store.post_message(&u, &new).await?;
    }
    Ok(())
}

/// Write a new private letter.
pub async fn send_mail(c: &mut Caller) -> FlowResult<()> {
    let mail = c.app.store.mail_area().await?;
    let u = user(c)?;
    if let Some(new) = compose(
        c,
        &mail,
        "post.title",
        Some(String::new()),
        String::new(),
        None,
        true,
    )
    .await?
    {
        let saving = c.s("post.saving");
        c.sayln(&saving);
        c.app.store.post_message(&u, &new).await?;
    }
    Ok(())
}

/// The Post command.
pub async fn post_command(c: &mut Caller) -> FlowResult<()> {
    match current_area(c).await? {
        Some(area) => post(c, &area, None).await,
        None => {
            let msg = c.s("area.none");
            c.sayln(&msg);
            Ok(())
        }
    }
}

// ---- new-message scan ------------------------------------------------------------------

/// Scan for new messages. With `ask_scope` the caller chooses All or Current first.
pub async fn new_scan(c: &mut Caller, ask_scope: bool) -> FlowResult<()> {
    let theme = c.app.theme.clone();
    let u = user(c)?;
    let current = current_area(c).await?;
    let mut only_current = false;
    if ask_scope {
        let title = c.s("newscan.title");
        let area = area_name(c, "");
        c.header(&title, &area);
        c.term.newline();
        let items = vec![
            item(c, "newscan.all", "newscan.all_desc"),
            item(c, "newscan.current", "newscan.current_desc"),
            item(c, "newscan.quit", "newscan.quit_desc"),
        ];
        let opts = BarOpts {
            prompt: "",
            prompt_attr: theme.normal,
            show_desc: true,
        };
        match widgets::lightbar(&mut c.term, &theme, &items, 0, &opts).await? {
            Some(0) => {}
            Some(1) => only_current = true,
            _ => return Ok(()),
        }
    }
    let counts: Vec<_> = c
        .app
        .store
        .new_counts(u.id, u.access.bbs)
        .await?
        .into_iter()
        .filter(|n| n.new > 0)
        .filter(|n| !only_current || current.as_ref().is_some_and(|a| a.id == n.area.id))
        .collect();
    if counts.is_empty() {
        let msg = c.s("newscan.none");
        c.term.newline();
        c.sayln(&msg);
        return Ok(());
    }
    let width = usize::from(c.term.info().width.clamp(40, 80));
    for n in counts {
        c.term.clear_screen();
        let count = c.f("newscan.area_count", &[("count", &n.new.to_string())]);
        c.term.put(theme.normal, &ui::fit(&n.area.description, 51));
        c.say(&count);
        let used = 51 + lantern_term::markup::visible_len(&theme, &count);
        if used + n.area.name.len() < width {
            c.term
                .put(theme.normal, &" ".repeat(width - used - n.area.name.len()));
            c.term.put(theme.alternate, &n.area.name);
        }
        c.term.newline();
        c.term.newline();
        let items = vec![
            item(c, "newscan.read", "newscan.read_desc"),
            item(c, "newscan.skip", "newscan.skip_desc"),
            item(c, "newscan.quit", "newscan.quit_desc"),
        ];
        let opts = BarOpts {
            prompt: "",
            prompt_attr: theme.normal,
            show_desc: true,
        };
        match widgets::lightbar(&mut c.term, &theme, &items, 0, &opts).await? {
            Some(0) => {
                c.area = Some(n.area.clone());
                let msgs = c.app.store.messages_from(n.area.id, 1, u32::MAX).await?;
                let start = msgs
                    .iter()
                    .position(|m| m.number > n.last_read)
                    .unwrap_or(0);
                reader(c, &n.area, msgs, start, true).await?;
            }
            Some(1) => continue,
            _ => break,
        }
    }
    Ok(())
}

/// The Kill command: remove one of your messages by number.
pub async fn kill(c: &mut Caller) -> FlowResult<()> {
    let Some(area) = current_area(c).await? else {
        return Ok(());
    };
    let theme = c.app.theme.clone();
    let prompt = c.s("read.goto_prompt");
    let n = ui::ask(c, &prompt, 6).await?;
    let Ok(n) = n.parse::<u32>() else {
        return Ok(());
    };
    let Some(m) = c
        .app
        .store
        .message_at_or(area.id, n, true)
        .await?
        .filter(|m| m.number == n)
    else {
        let msg = c.s("scan.none");
        c.sayln(&msg);
        return Ok(());
    };
    let u = user(c)?;
    if m.from_user != Some(u.id) && !u.access.is_sysop() {
        let msg = c.s("read.cant_kill");
        c.sayln(&msg);
        return Ok(());
    }
    let prompt = c.s("read.kill_confirm");
    if ui::yes_no(c, &prompt, theme.prompt, false).await? {
        c.app.store.delete_message(m.id).await?;
        let msg = c.s("read.killed");
        c.sayln(&msg);
    }
    Ok(())
}

/// The hotkey `item()` would give a strings-table label.
fn hotkey(c: &Caller, label_key: &str) -> char {
    item(c, label_key, label_key).key
}
