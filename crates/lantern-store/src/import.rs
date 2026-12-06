//! Writing data imported from another BBS (see `lantern-import`). Every step is
//! idempotent, so an import can be run again after fixing a problem.

use chrono::{DateTime, Utc};
use lantern_core::{AreaId, HelpLevel, UserId};

use crate::{fmt_time, Store, StoreResult};

/// `password_hash` of an imported account: never a valid argon2 hash, so nobody can sign
/// in until the sysop sets a password.
pub const LOCKED_PASSWORD: &str = "!locked";

/// A user from another system.
#[derive(Debug, Clone)]
pub struct ImportUser {
    pub name: String,
    pub location: String,
    pub system_type: String,
    pub phone: String,
    pub bbs_access: u8,
    pub files_access: u8,
    pub time_limit_minutes: u32,
    pub help: HelpLevel,
    pub screen_length: u8,
    pub first_call: Option<DateTime<Utc>>,
    pub last_call: Option<DateTime<Utc>>,
    pub total_calls: u32,
    /// The old system's password hash, tagged with its kind (`searchlight:521ca6`).
    pub legacy_password: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserImport {
    Created(UserId),
    /// A user with this name was already here; nothing changed.
    Existing(UserId),
}

impl UserImport {
    pub fn id(self) -> UserId {
        match self {
            UserImport::Created(id) | UserImport::Existing(id) => id,
        }
    }
}

/// A message from another system.
#[derive(Debug, Clone)]
pub struct ImportMessage {
    pub from_name: String,
    pub from_user: Option<UserId>,
    pub to_name: String,
    pub to_user: Option<UserId>,
    pub subject: String,
    pub body: String,
    pub posted_at: DateTime<Utc>,
    pub times_read: u32,
}

impl Store {
    /// Add an imported user, locked until a password is set. A name already on file
    /// (any case) is left alone and its id returned.
    pub async fn import_user(&self, u: &ImportUser) -> StoreResult<UserImport> {
        if let Some(existing) = self.user_by_name(&u.name).await? {
            return Ok(UserImport::Existing(existing.id));
        }
        let first = fmt_time(u.first_call.or(u.last_call).unwrap_or_else(Utc::now));
        let last = u.last_call.map(fmt_time);
        let bbs = i64::from(u.bbs_access);
        let files = i64::from(u.files_access);
        let limit = i64::from(u.time_limit_minutes);
        let help = u.help.as_str();
        let screen = i64::from(u.screen_length);
        let calls = i64::from(u.total_calls);
        let id = sqlx::query!(
            "INSERT INTO users (name, password_hash, location, system_type, phone, bbs_access,
                                files_access, time_limit_minutes, help_level, screen_length,
                                first_call, last_call, total_calls, legacy_password)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            u.name,
            LOCKED_PASSWORD,
            u.location,
            u.system_type,
            u.phone,
            bbs,
            files,
            limit,
            help,
            screen,
            first,
            last,
            calls,
            u.legacy_password,
        )
        .execute(&self.pool)
        .await?
        .last_insert_rowid();
        tracing::info!(user = %u.name, id, "user imported");
        Ok(UserImport::Created(UserId(id)))
    }

    /// The public area `name`, creating it if needed. New areas start hidden: the
    /// sysop adds them to the config (`[[message_area]]`) to put them on the board.
    /// Returns the area and whether it was created.
    pub async fn import_area(
        &self,
        name: &str,
        description: &str,
        access: u8,
    ) -> StoreResult<(AreaId, bool)> {
        let access = i64::from(access);
        let created = sqlx::query!(
            "INSERT INTO message_areas (name, description, read_access, post_access, active)
             VALUES (?, ?, ?, ?, 0)
             ON CONFLICT(name) DO NOTHING",
            name,
            description,
            access,
            access
        )
        .execute(&self.pool)
        .await?
        .rows_affected()
            > 0;
        let id = sqlx::query_scalar!(
            r#"SELECT id AS "id!: i64" FROM message_areas WHERE name = ?"#,
            name
        )
        .fetch_one(&self.pool)
        .await?;
        Ok((AreaId(id), created))
    }

    /// Append an imported message to `area`, numbered after what is already there.
    /// Returns false (and adds nothing) if the same message is already in the area:
    /// same sender, subject and time.
    pub async fn import_message(&self, area: AreaId, m: &ImportMessage) -> StoreResult<bool> {
        let posted = fmt_time(m.posted_at);
        let mut tx = self.pool.begin().await?;
        let dup = sqlx::query_scalar!(
            r#"SELECT COUNT(*) AS "n!: i64" FROM messages
               WHERE area_id = ? AND from_name = ? AND subject = ? AND posted_at = ?"#,
            area.0,
            m.from_name,
            m.subject,
            posted
        )
        .fetch_one(&mut *tx)
        .await?;
        if dup > 0 {
            return Ok(false);
        }
        let next = sqlx::query_scalar!(
            r#"SELECT COALESCE(MAX(number), 0) + 1 AS "n!: i64" FROM messages WHERE area_id = ?"#,
            area.0
        )
        .fetch_one(&mut *tx)
        .await?;
        let from = m.from_user.map(|u| u.0);
        let to = m.to_user.map(|u| u.0);
        let read = i64::from(m.times_read);
        sqlx::query!(
            "INSERT INTO messages (area_id, number, from_user_id, from_name, to_name, to_user_id,
                                   subject, body, posted_at, times_read)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            area.0,
            next,
            from,
            m.from_name,
            m.to_name,
            to,
            m.subject,
            m.body,
            posted,
            read
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Login;
    use chrono::TimeZone;

    fn user(name: &str) -> ImportUser {
        ImportUser {
            name: name.into(),
            location: "Anytown, USA".into(),
            system_type: String::new(),
            phone: String::new(),
            bbs_access: 20,
            files_access: 10,
            time_limit_minutes: 90,
            help: HelpLevel::Expert,
            screen_length: 24,
            first_call: Some(Utc.with_ymd_and_hms(1994, 3, 1, 0, 0, 0).unwrap()),
            last_call: Some(Utc.with_ymd_and_hms(1999, 1, 25, 21, 31, 0).unwrap()),
            total_calls: 17,
            legacy_password: "searchlight:521ca6".into(),
        }
    }

    fn message(subject: &str) -> ImportMessage {
        ImportMessage {
            from_name: "JANE CALLER".into(),
            from_user: None,
            to_name: "All".into(),
            to_user: None,
            subject: subject.into(),
            body: "Hello\n\\lrthere\\no".into(),
            posted_at: Utc.with_ymd_and_hms(1995, 1, 20, 9, 55, 0).unwrap(),
            times_read: 4,
        }
    }

    #[tokio::test]
    async fn imported_users_are_locked_until_a_password_is_set() {
        let store = Store::open_memory().await.unwrap();
        let id = match store.import_user(&user("JANE CALLER")).await.unwrap() {
            UserImport::Created(id) => id,
            other => panic!("{other:?}"),
        };
        // Second run: same user, nothing new.
        assert_eq!(
            store.import_user(&user("jane caller")).await.unwrap(),
            UserImport::Existing(id)
        );
        let u = store.user_by_id(id).await.unwrap().unwrap();
        assert_eq!((u.access.bbs, u.access.files, u.total_calls), (20, 10, 17));
        assert!(matches!(
            store.login("JANE CALLER", "anything").await.unwrap(),
            Login::Locked
        ));
        assert!(matches!(
            store.login("JANE CALLER", "").await.unwrap(),
            Login::Locked
        ));
        store.set_password(id, "newpass1").await.unwrap();
        assert!(matches!(
            store.login("JANE CALLER", "newpass1").await.unwrap(),
            Login::Ok(_)
        ));
    }

    #[tokio::test]
    async fn imported_areas_start_hidden_and_messages_append_once() {
        let store = Store::open_memory().await.unwrap();
        let (area, created) = store.import_area("ABOUT", "About us", 10).await.unwrap();
        assert!(created);
        let (again, created) = store.import_area("about", "ignored", 0).await.unwrap();
        assert_eq!((again, created), (area, false));
        // Hidden until configured.
        assert!(store
            .message_areas(255)
            .await
            .unwrap()
            .iter()
            .all(|a| a.area.id != area));

        assert!(store.import_message(area, &message("First")).await.unwrap());
        assert!(store
            .import_message(area, &message("Second"))
            .await
            .unwrap());
        assert!(!store.import_message(area, &message("First")).await.unwrap());
        let msgs = store.messages_from(area, 1, 10).await.unwrap();
        let got: Vec<(u32, &str)> = msgs
            .iter()
            .map(|m| (m.number, m.subject.as_str()))
            .collect();
        assert_eq!(got, [(1, "First"), (2, "Second")]);
        assert_eq!(msgs[0].body, "Hello\n\\lrthere\\no");
    }
}
