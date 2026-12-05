//! Private mail: the mailbox check at logon and the Mail command.

use lantern_term::widgets::{self, BarOpts};

use super::messages::{self, user};
use super::ui::{self, item, More, Pager};
use super::{Caller, FlowResult};

/// At logon: report the mailbox and offer to read new mail.
pub async fn logon_check(c: &mut Caller) -> FlowResult<()> {
    let theme = c.app.theme.clone();
    let u = user(c)?;
    let mail = c.app.store.mail_area().await?;
    c.term.clear_screen();
    let width = usize::from(c.term.info().width.clamp(40, 80));
    c.term
        .put(theme.normal, &" ".repeat(width - mail.name.len()));
    c.term.put(theme.alternate, &mail.name);
    c.term.newline();
    let checking = c.s("mail.checking");
    c.sayln(&checking);
    let boxed = c.app.store.mailbox(u.id).await?;
    let new = boxed.iter().filter(|(_, unread)| *unread).count();
    if boxed.is_empty() {
        let msg = c.s("mail.empty");
        c.sayln(&msg);
        return Ok(());
    }
    let line = c.f(
        "mail.count",
        &[
            ("total", &boxed.len().to_string()),
            ("new", &new.to_string()),
        ],
    );
    c.sayln(&line);
    c.term.newline();
    if new > 0 {
        let prompt = c.s("mail.read_now");
        if ui::yes_no(c, &prompt, theme.normal, true).await? {
            read(c, true).await?;
        }
    }
    Ok(())
}

/// Read mail: unread letters, or all of them if `only_new` and there are none new
/// (after asking).
async fn read(c: &mut Caller, only_new: bool) -> FlowResult<()> {
    let theme = c.app.theme.clone();
    let u = user(c)?;
    let mail = c.app.store.mail_area().await?;
    let boxed = c.app.store.mailbox(u.id).await?;
    if boxed.is_empty() {
        let msg = c.s("mail.empty");
        c.sayln(&msg);
        return Ok(());
    }
    let first_new = boxed.iter().position(|(_, unread)| *unread);
    let start = match (only_new, first_new) {
        (_, Some(i)) => i,
        (true, None) | (false, None) => {
            let prompt = c.s("mail.no_new");
            if !ui::yes_no(c, &prompt, theme.normal, true).await? {
                return Ok(());
            }
            0
        }
    };
    let msgs = boxed.into_iter().map(|(m, _)| m).collect();
    messages::reader(c, &mail, msgs, start, true).await
}

async fn list(c: &mut Caller) -> FlowResult<()> {
    let theme = c.app.theme.clone();
    let u = user(c)?;
    let boxed = c.app.store.mailbox(u.id).await?;
    c.term.newline();
    if boxed.is_empty() {
        let msg = c.s("mail.empty");
        c.sayln(&msg);
        return Ok(());
    }
    let mark = c.s("mail.unread_mark");
    let mut pager = Pager::new(c, 6, false);
    for (m, unread) in &boxed {
        if pager.line(c).await? == More::Stop {
            break;
        }
        let date = c.fmt_time(m.posted_at, "format.short_date");
        c.term.put(theme.command, if *unread { &mark } else { " " });
        c.term.put(theme.heading, &format!("{:>5}. ", m.number));
        c.term.put(theme.alternate, &format!("{date} "));
        c.term.put(theme.command, &ui::dotted(&m.from_name, 24));
        c.term.put(
            theme.heading,
            &format!(" {}", m.subject.chars().take(36).collect::<String>()),
        );
        c.term.newline();
    }
    Ok(())
}

/// The Mail command.
pub async fn command(c: &mut Caller) -> FlowResult<()> {
    let theme = c.app.theme.clone();
    let mail = c.app.store.mail_area().await?;
    let title = c.s("mail.title");
    c.header(&title, &mail.name);
    c.term.newline();
    let items = vec![
        item(c, "mail.read", "mail.read_desc"),
        item(c, "mail.send", "mail.send_desc"),
        item(c, "mail.list", "mail.list_desc"),
        item(c, "mail.quit", "mail.quit_desc"),
    ];
    let opts = BarOpts {
        prompt: "",
        prompt_attr: theme.normal,
        show_desc: true,
    };
    match widgets::lightbar(&mut c.term, &theme, &items, 0, &opts).await? {
        Some(0) => read(c, false).await,
        Some(1) => messages::send_mail(c).await,
        Some(2) => list(c).await,
        _ => Ok(()),
    }
}
