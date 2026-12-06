//! `lantern-server import searchlight <dir>`: bring an original Searchlight board's
//! users and messages into Lantern (see `docs/sl-formats.md`).

use std::collections::HashMap;
use std::path::Path;

use anyhow::Context;
use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use lantern_core::{normalize_user_name, HelpLevel, UserId};
use lantern_import::{Board, Message};
use lantern_store::{ImportMessage, ImportUser, Store, UserImport};
use tokio::sync::watch;

use crate::app::App;
use crate::config::Config;

/// Import the Searchlight board in `dir`. With `dry_run`, only report what's there.
pub async fn searchlight(
    config: Config,
    config_path: &Path,
    dir: &Path,
    dry_run: bool,
) -> anyhow::Result<()> {
    let board = {
        let dir = dir.to_owned();
        tokio::task::spawn_blocking(move || lantern_import::read_board(&dir))
            .await
            .context("reading the board")??
    };
    let messages: usize = board.subboards.iter().map(|s| s.messages.len()).sum();
    println!(
        "Searchlight board in {}: {} users, {} subboards, {} messages",
        dir.display(),
        board.users.len(),
        board.subboards.len(),
        messages
    );
    for w in &board.warnings {
        println!("  warning: {w}");
    }
    if dry_run {
        for s in &board.subboards {
            println!(
                "  {:<8} {:>5} messages  {}",
                s.name,
                s.messages.len(),
                s.description
            );
        }
        return Ok(());
    }

    let configured: Vec<String> = config
        .message_areas
        .iter()
        .map(|a| a.name.to_uppercase())
        .collect();
    let (_tx, rx) = watch::channel(None);
    let app = App::load(config, rx).await?;
    let store = &app.store;

    let users = import_users(store, &board).await?;
    let mut new_areas = Vec::new();
    let mail = store.mail_area().await?;
    for sub in &board.subboards {
        let area = if sub.is_mail {
            mail.id
        } else {
            let name = sub.name.to_uppercase();
            let (id, _) = store
                .import_area(&name, &sub.description, sub.access)
                .await?;
            if !configured.contains(&name) {
                new_areas.push(sub);
            }
            id
        };
        let mut added = 0;
        for m in &sub.messages {
            if store
                .import_message(area, &message(store, &users, m).await?)
                .await?
            {
                added += 1;
            }
        }
        println!(
            "  {:<8} {added} of {} messages added",
            sub.name,
            sub.messages.len()
        );
    }

    let created = users
        .values()
        .filter(|u| matches!(u, UserImport::Created(_)))
        .count();
    println!(
        "Users: {created} added, {} already here. Added users can't sign in until you set \
         a password:\n  lantern-server passwd <name>",
        users.len() - created
    );
    if !new_areas.is_empty() {
        println!(
            "\nThese message areas are imported but hidden until you add them to {}:\n",
            config_path.display()
        );
        for s in new_areas {
            println!(
                "[[message_area]]\nname = {:?}\ndescription = {:?}\nread_access = {}\npost_access = {}\n",
                s.name.to_uppercase(),
                s.description,
                s.access,
                s.access
            );
        }
        println!("Then restart Lantern.");
    }
    Ok(())
}

/// Import every user; returns their ids by Searchlight record number.
async fn import_users(store: &Store, board: &Board) -> anyhow::Result<HashMap<u32, UserImport>> {
    let mut ids = HashMap::new();
    for u in &board.users {
        let name = match normalize_user_name(&u.name) {
            Ok(n) => n,
            Err(e) => {
                println!(
                    "  warning: user {:?} skipped ({e}); their messages keep the name",
                    u.name
                );
                continue;
            }
        };
        let imported = store
            .import_user(&ImportUser {
                name,
                location: u.location.clone(),
                system_type: u.system_type.clone(),
                phone: u.phone.clone(),
                bbs_access: u.message_access,
                files_access: u.file_access,
                time_limit_minutes: u32::from(u.time_limit),
                help: match u.help {
                    lantern_import::HelpLevel::Expert => HelpLevel::Expert,
                    lantern_import::HelpLevel::Intermediate => HelpLevel::Intermediate,
                    lantern_import::HelpLevel::Novice => HelpLevel::Novice,
                },
                // Searchlight's 0 means continuous scroll; Lantern pages by length.
                screen_length: if u.screen_length == 0 {
                    24
                } else {
                    u.screen_length
                },
                first_call: u.first_call.map(local),
                last_call: u.last_call.map(local),
                total_calls: u.calls,
                legacy_password: format!(
                    "searchlight:{:02x}{:02x}{:02x}",
                    u.password_hash[0], u.password_hash[1], u.password_hash[2]
                ),
            })
            .await?;
        ids.insert(u.record, imported);
    }
    Ok(ids)
}

async fn message(
    store: &Store,
    users: &HashMap<u32, UserImport>,
    m: &Message,
) -> anyhow::Result<ImportMessage> {
    // By record number when the message has one, else by name ("All" matches nobody).
    let find = |record: Option<u32>, name: &str| {
        let by_record = record.and_then(|r| users.get(&r)).map(|u| u.id());
        let name = name.to_owned();
        async move {
            if by_record.is_some() {
                return Ok::<Option<UserId>, anyhow::Error>(by_record);
            }
            Ok(store.user_by_name(&name).await?.map(|u| u.id))
        }
    };
    Ok(ImportMessage {
        from_user: find(m.from_user, &m.from).await?,
        to_user: find(m.to_user, &m.to).await?,
        from_name: m.from.clone(),
        to_name: m.to.clone(),
        subject: m.subject.clone(),
        body: m.body.clone(),
        // Undated messages get a fixed date, so a re-run still recognises them.
        posted_at: m.posted.map(local).unwrap_or(DateTime::UNIX_EPOCH),
        times_read: m.times_read,
    })
}

/// Searchlight stored local wall-clock times; read them in this machine's time zone.
fn local(t: NaiveDateTime) -> DateTime<Utc> {
    Local
        .from_local_datetime(&t)
        .earliest()
        .map(|t| t.with_timezone(&Utc))
        .unwrap_or_else(|| Utc.from_utc_datetime(&t))
}
