//! The new-user application, laid out like Searchlight's (see docs/reference
//! `newuser45-*` captures and behavior.md §5a):
//!
//! 1. Cleared screen: centred title (row 2), two-line notice (rows 4-5), the form from
//!    row 7 (name, location, system type, phone, password) with help bars on the bottom row.
//! 2. When the form is finished: name and password checks; on success the password is
//!    asked again on a `>` line under the form, with a retry if it doesn't match.
//! 3. Any problem prints under the form and asks whether to go back to the form (answers
//!    kept) or give up (back to the new-caller menu).
//! 4. A separate terminal-type page, then the "account saved" notice and Press ENTER.

use lantern_core::{validate_user_name, AccessLevel, AnsiCompat, NewUser, User};
use lantern_store::StoreError;
use lantern_term::widgets::{self, FormField, FormText, LineOpts};

use super::{Caller, FlowResult};

/// Screen row of the first form field.
const FORM_TOP: u16 = 7;
const MIN_PASSWORD: usize = 4;
const MAX_PASSWORD: usize = 20;

#[derive(Clone, Copy)]
enum Field {
    Name = 0,
    Location,
    System,
    Phone,
    Password,
}

/// What happened after the form was finished.
enum Check {
    /// Everything is in order; create this account.
    Ready(NewUser),
    /// Something is wrong: this message (if any) is already on screen; ask about going back.
    Problem,
}

/// Run the application until the caller creates an account or gives up. `name` pre-fills
/// the name field (the caller typed it at the login prompt). `None` = gave up.
pub async fn run(c: &mut Caller, name: Option<String>) -> FlowResult<Option<User>> {
    let theme = c.app.theme.clone();
    let mut fields = vec![
        FormField::text(c.s("register.field_name"), lantern_core::MAX_NAME_LEN).upper(),
        FormField::text(c.s("register.field_location"), 25),
        FormField::text(c.s("register.field_system"), 25),
        FormField::text(c.s("register.field_phone"), 16),
        FormField::password(c.s("register.field_password"), MAX_PASSWORD),
    ];
    fields[Field::Name as usize].value = name.unwrap_or_default().to_uppercase();
    let text = FormText {
        done_bar: c.s("register.done_bar"),
        restore_bar: c.s("register.restore_bar"),
        hidden: c.s("register.hidden"),
    };

    let new = loop {
        draw_heading(c);
        widgets::form(&mut c.term, &theme, FORM_TOP, &mut fields, &text).await?;
        c.term.goto(FORM_TOP + fields.len() as u16 + 1, 1);
        plain_newline(c);
        match check(c, &fields).await? {
            Check::Ready(new) => break new,
            Check::Problem => {
                let q = c.s("register.retry");
                let labels = c.yes_no_labels();
                let again =
                    widgets::yes_no(&mut c.term, &theme, &q, theme.normal, &labels, true, false)
                        .await?;
                if !again {
                    return Ok(None);
                }
            }
        }
    };

    let ansi = terminal_page(c).await?;
    let new = NewUser { ansi, ..new };
    match c.app.store.create_user(&new).await {
        Ok(user) => {
            c.term.newline();
            c.term.newline();
            c.term.newline();
            let msg = c.s("register.created");
            c.sayln(&msg);
            c.term.newline();
            c.press_enter().await?;
            Ok(Some(user))
        }
        // Someone else took the name since the check; rare enough to just start over.
        Err(StoreError::NameTaken) => {
            c.term.newline();
            let msg = c.s("register.name_taken");
            c.sayln(&msg);
            c.press_enter().await?;
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

/// Clear the screen and draw the title and notice above the form.
fn draw_heading(c: &mut Caller) {
    let theme = c.app.theme.clone();
    c.term.clear_screen();
    let title = c.f("register.title", &[("bbs", &c.app.config.bbs.name)]);
    let width = usize::from(c.term.info().width.clamp(40, 80));
    let len = lantern_term::markup::visible_len(&theme, &title);
    c.term.goto(2, (width.saturating_sub(len) / 2 + 1) as u16);
    lantern_term::markup::render(&mut c.term, &theme, theme.heading, &title);
    c.term.newline();
    c.term.goto(4, 1);
    let intro = c.s("register.intro");
    c.sayln(&intro);
    plain_newline(c);
}

/// Check the finished form; on success ask for the password again.
async fn check(c: &mut Caller, f: &[FormField]) -> FlowResult<Check> {
    let name = match validate_user_name(&f[Field::Name as usize].value) {
        Ok(name) => name,
        Err(_) => return problem(c, "register.name_taken"),
    };
    if c.app.is_guest(&name) || c.app.store.user_by_name(&name).await?.is_some() {
        return problem(c, "register.name_taken");
    }
    let password = f[Field::Password as usize].value.clone();
    if password.is_empty() {
        return problem(c, "register.password_empty");
    }
    if password.chars().count() < MIN_PASSWORD {
        return problem(c, "register.password_short");
    }
    if !retype_matches(c, &password).await? {
        return Ok(Check::Problem);
    }
    let nu = &c.app.config.new_users;
    Ok(Check::Ready(NewUser {
        name,
        password,
        location: f[Field::Location as usize].value.trim().to_owned(),
        system_type: f[Field::System as usize].value.trim().to_owned(),
        phone: f[Field::Phone as usize].value.trim().to_owned(),
        ansi: AnsiCompat::Full,
        access: AccessLevel {
            bbs: nu.bbs_access,
            files: nu.files_access,
        },
        time_limit_minutes: nu.time_limit_minutes,
    }))
}

/// Without ANSI, `goto` does nothing: start a fresh line instead.
fn plain_newline(c: &mut Caller) {
    if !c.term.ansi() {
        c.term.newline();
    }
}

fn problem(c: &mut Caller, key: &str) -> FlowResult<Check> {
    let msg = c.s(key);
    c.sayln(&msg);
    Ok(Check::Problem)
}

/// `Retype your password:` / `>....`; a mismatch offers another try. ENTER on an empty
/// line gives up. Returns whether the caller confirmed the password.
async fn retype_matches(c: &mut Caller, password: &str) -> FlowResult<bool> {
    let theme = c.app.theme.clone();
    let opts = LineOpts::password(&theme, MAX_PASSWORD);
    let prompt = c.s("register.retype");
    c.sayln(&prompt);
    loop {
        c.say(">");
        let typed = widgets::read_line(&mut c.term, &opts).await?;
        c.term.newline();
        if typed.is_empty() {
            return Ok(false);
        }
        if typed == password {
            return Ok(true);
        }
        c.term.newline();
        let again = c.s("register.retype_again");
        c.sayln(&again);
    }
}

/// The terminal-type page. Callers without ANSI skip it.
async fn terminal_page(c: &mut Caller) -> FlowResult<AnsiCompat> {
    if !c.term.ansi() {
        return Ok(AnsiCompat::None);
    }
    let theme = c.app.theme.clone();
    c.term.clear_screen();
    let title = c.s("register.terminal_title");
    let width = usize::from(c.term.info().width.clamp(40, 80));
    let len = lantern_term::markup::visible_len(&theme, &title);
    c.term.goto(1, (width.saturating_sub(len) / 2 + 1) as u16);
    lantern_term::markup::render(&mut c.term, &theme, theme.heading, &title);
    for (row, key) in [
        (4, "register.terminal_intro"),
        (6, "register.terminal_generic"),
        (7, "register.terminal_full"),
        (10, "register.terminal_help"),
    ] {
        c.term.goto(row, 1);
        let s = c.s(key);
        c.sayln(&s);
    }
    let prompt = c.s("register.terminal_prompt");
    loop {
        c.term.goto(15, 1);
        c.term.clear_eol();
        c.say(&prompt);
        let typed = widgets::read_line(&mut c.term, &LineOpts::text(&theme, 1)).await?;
        match typed.trim() {
            "1" => return Ok(AnsiCompat::Generic),
            "2" => return Ok(AnsiCompat::Full),
            _ => {}
        }
    }
}
