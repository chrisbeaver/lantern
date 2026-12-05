//! The new-user application: a full-screen form in the style of the options editor.

use lantern_core::{validate_user_name, AccessLevel, AnsiCompat, NewUser, User};
use lantern_store::StoreError;
use lantern_term::widgets::{self, FieldKind, FormField, FormText};

use super::{Caller, FlowResult};

const FORM_TOP: u16 = 5;
const MIN_PASSWORD: usize = 4;

enum Field {
    Name = 0,
    Location,
    System,
    Phone,
    Password,
    Password2,
    Terminal,
}

/// Run the form until the caller creates an account or gives up. `None` = gave up.
pub async fn run(c: &mut Caller, name: Option<String>) -> FlowResult<Option<User>> {
    let theme = c.app.theme.clone();
    let terminals = vec![
        c.s("register.terminal_full"),
        c.s("register.terminal_generic"),
        c.s("register.terminal_none"),
    ];
    let field = |label: String, max_len: usize, kind: FieldKind| FormField {
        label,
        value: String::new(),
        max_len,
        kind,
    };
    let mut fields = vec![
        field(
            c.s("register.field_name"),
            lantern_core::MAX_NAME_LEN,
            FieldKind::Text,
        ),
        field(c.s("register.field_location"), 30, FieldKind::Text),
        field(c.s("register.field_system"), 25, FieldKind::Text),
        field(c.s("register.field_phone"), 16, FieldKind::Text),
        field(c.s("register.field_password"), 20, FieldKind::Password),
        field(c.s("register.field_password2"), 20, FieldKind::Password),
        field(
            c.s("register.field_terminal"),
            12,
            FieldKind::Choice(terminals.clone()),
        ),
    ];
    fields[Field::Name as usize].value = name.unwrap_or_default();
    fields[Field::Terminal as usize].value = if c.term.ansi() {
        terminals[0].clone()
    } else {
        terminals[2].clone()
    };
    let text = FormText {
        help_bar: c.s("register.help_bar"),
        hidden: c.s("register.hidden"),
    };

    loop {
        let area = c.app.main_menu().area.clone();
        let title = c.s("register.title");
        c.header(&title, &area);
        c.term.newline();
        let intro = c.s("register.intro");
        c.sayln(&intro);
        widgets::form(&mut c.term, &theme, FORM_TOP, &mut fields, &text).await?;
        c.term.goto(FORM_TOP + fields.len() as u16 + 1, 1);

        let error = match validate(c, &fields) {
            Err(msg) => Some(msg),
            Ok(new) => match c.app.store.create_user(&new).await {
                Ok(user) => {
                    let msg = c.s("register.created");
                    c.sayln(&msg);
                    c.term.newline();
                    c.press_enter().await?;
                    return Ok(Some(user));
                }
                Err(StoreError::NameTaken) => Some(c.s("register.name_taken")),
                Err(e) => return Err(e.into()),
            },
        };
        if let Some(msg) = error {
            c.sayln(&msg);
            let q = c.s("register.retry");
            let labels = c.yes_no_labels();
            if !widgets::yes_no(&mut c.term, &theme, &q, theme.normal, &labels, true, false).await?
            {
                return Ok(None);
            }
        }
    }
}

fn validate(c: &Caller, f: &[FormField]) -> Result<NewUser, String> {
    let name = validate_user_name(&f[Field::Name as usize].value).map_err(|e| {
        let reason = c.s(match e {
            lantern_core::NameError::Empty => "login.reason_empty",
            lantern_core::NameError::TooLong => "login.reason_too_long",
            lantern_core::NameError::BadCharacter => "login.reason_characters",
            lantern_core::NameError::Reserved => "login.reason_reserved",
        });
        c.f("login.bad_name", &[("reason", &reason)])
    })?;
    if c.app.is_guest(&name) {
        return Err(c.s("register.name_taken"));
    }
    let password = &f[Field::Password as usize].value;
    if password.is_empty() {
        return Err(c.s("register.password_empty"));
    }
    if password.chars().count() < MIN_PASSWORD {
        return Err(c.s("register.password_short"));
    }
    if *password != f[Field::Password2 as usize].value {
        return Err(c.s("register.password_mismatch"));
    }
    let terminal = &f[Field::Terminal as usize].value;
    let ansi = if *terminal == c.s("register.terminal_none") {
        AnsiCompat::None
    } else if *terminal == c.s("register.terminal_generic") {
        AnsiCompat::Generic
    } else {
        AnsiCompat::Full
    };
    let nu = &c.app.config.new_users;
    Ok(NewUser {
        name,
        password: password.clone(),
        location: f[Field::Location as usize].value.trim().to_owned(),
        system_type: f[Field::System as usize].value.trim().to_owned(),
        phone: f[Field::Phone as usize].value.trim().to_owned(),
        ansi,
        access: AccessLevel {
            bbs: nu.bbs_access,
            files: nu.files_access,
        },
        time_limit_minutes: nu.time_limit_minutes,
    })
}
