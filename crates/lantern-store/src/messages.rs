//! Message areas, messages, private mail and last-read pointers.

use chrono::Utc;
use lantern_core::{
    AreaId, AreaSummary, Message, MessageArea, MessageId, NewMessage, User, UserId,
};

use crate::{fmt_time, parse_time, Store, StoreError, StoreResult};

/// An area as configured by the sysop, applied with [`Store::sync_message_areas`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AreaConfig {
    pub name: String,
    pub description: String,
    pub read_access: u8,
    pub post_access: u8,
}

/// Unread counts for one area, for new-message scans.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewCount {
    pub area: MessageArea,
    pub new: u32,
    pub last_read: u32,
}

struct AreaRow {
    id: i64,
    name: String,
    description: String,
    read_access: i64,
    post_access: i64,
    is_mail: i64,
}

impl From<AreaRow> for MessageArea {
    fn from(r: AreaRow) -> MessageArea {
        MessageArea {
            id: AreaId(r.id),
            name: r.name,
            description: r.description,
            read_access: r.read_access.clamp(0, 255) as u8,
            post_access: r.post_access.clamp(0, 255) as u8,
            is_mail: r.is_mail != 0,
        }
    }
}

struct MessageRow {
    id: i64,
    area_id: i64,
    number: i64,
    from_user_id: Option<i64>,
    from_name: String,
    to_name: String,
    to_user_id: Option<i64>,
    subject: String,
    body: String,
    posted_at: String,
    reply_to: Option<i64>,
    times_read: i64,
}

impl TryFrom<MessageRow> for Message {
    type Error = StoreError;

    fn try_from(r: MessageRow) -> StoreResult<Message> {
        Ok(Message {
            id: MessageId(r.id),
            area: AreaId(r.area_id),
            number: r.number.max(0) as u32,
            from_name: r.from_name,
            from_user: r.from_user_id.map(UserId),
            to_name: r.to_name,
            to_user: r.to_user_id.map(UserId),
            subject: r.subject,
            body: r.body,
            posted_at: parse_time(&r.posted_at)?,
            reply_to: r.reply_to.map(MessageId),
            times_read: r.times_read.max(0) as u32,
        })
    }
}

fn u32_of(v: i64) -> u32 {
    v.clamp(0, i64::from(u32::MAX)) as u32
}

impl Store {
    // ---- areas ---------------------------------------------------------------------

    /// Make the database's public areas match the configuration: create or update each
    /// configured area (in order) and hide any that are no longer configured. Messages in
    /// hidden areas are kept.
    pub async fn sync_message_areas(&self, areas: &[AreaConfig]) -> StoreResult<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query!("UPDATE message_areas SET active = 0 WHERE is_mail = 0")
            .execute(&mut *tx)
            .await?;
        for (i, a) in areas.iter().enumerate() {
            let order = i as i64;
            let read = i64::from(a.read_access);
            let post = i64::from(a.post_access);
            sqlx::query!(
                "INSERT INTO message_areas (name, description, read_access, post_access, sort_order, active)
                 VALUES (?, ?, ?, ?, ?, 1)
                 ON CONFLICT(name) DO UPDATE SET description = excluded.description,
                     read_access = excluded.read_access, post_access = excluded.post_access,
                     sort_order = excluded.sort_order, active = 1
                 WHERE message_areas.is_mail = 0",
                a.name,
                a.description,
                read,
                post,
                order
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Public areas a caller with `access` may read, in configured order, with counts.
    pub async fn message_areas(&self, access: u8) -> StoreResult<Vec<AreaSummary>> {
        let access = i64::from(access);
        let rows = sqlx::query!(
            r#"SELECT a.id AS "id!", a.name AS "name!", a.description AS "description!",
                      a.read_access AS "read_access!", a.post_access AS "post_access!",
                      a.is_mail AS "is_mail!",
                      COUNT(m.id) AS "count!: i64", COALESCE(MAX(m.number), 0) AS "high!: i64"
               FROM message_areas a
               LEFT JOIN messages m ON m.area_id = a.id AND m.deleted = 0
               WHERE a.active = 1 AND a.is_mail = 0 AND a.read_access <= ?
               GROUP BY a.id
               ORDER BY a.sort_order, a.name"#,
            access
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| AreaSummary {
                area: AreaRow {
                    id: r.id,
                    name: r.name,
                    description: r.description,
                    read_access: r.read_access,
                    post_access: r.post_access,
                    is_mail: r.is_mail,
                }
                .into(),
                count: u32_of(r.count),
                high: u32_of(r.high),
            })
            .collect())
    }

    /// An active public area by name (case-insensitive), regardless of access.
    pub async fn message_area(&self, name: &str) -> StoreResult<Option<MessageArea>> {
        let row = sqlx::query_as!(
            AreaRow,
            "SELECT id, name, description, read_access, post_access, is_mail
             FROM message_areas WHERE name = ? AND active = 1 AND is_mail = 0",
            name
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(Into::into))
    }

    pub async fn mail_area(&self) -> StoreResult<MessageArea> {
        let row = sqlx::query_as!(
            AreaRow,
            "SELECT id, name, description, read_access, post_access, is_mail
             FROM message_areas WHERE is_mail = 1 ORDER BY id LIMIT 1"
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(Into::into)
            .ok_or_else(|| StoreError::Corrupt("mail area is missing".into()))
    }

    // ---- messages ------------------------------------------------------------------

    /// Post a message; numbers it after the area's highest number.
    pub async fn post_message(&self, from: &User, new: &NewMessage) -> StoreResult<Message> {
        let now = fmt_time(Utc::now());
        let to_user = new.to_user.map(|u| u.0);
        let reply_to = new.reply_to.map(|m| m.0);
        let mut tx = self.pool.begin().await?;
        let next = sqlx::query_scalar!(
            r#"SELECT COALESCE(MAX(number), 0) + 1 AS "n!: i64" FROM messages WHERE area_id = ?"#,
            new.area.0
        )
        .fetch_one(&mut *tx)
        .await?;
        let id = sqlx::query!(
            "INSERT INTO messages (area_id, number, from_user_id, from_name, to_name, to_user_id,
                                   subject, body, posted_at, reply_to)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            new.area.0,
            next,
            from.id.0,
            from.name,
            new.to_name,
            to_user,
            new.subject,
            new.body,
            now,
            reply_to
        )
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
        tx.commit().await?;
        tracing::info!(user = %from.name, area = new.area.0, number = next, "message posted");
        self.message_by_id(MessageId(id))
            .await?
            .ok_or_else(|| StoreError::Corrupt("new message vanished".into()))
    }

    pub async fn message_by_id(&self, id: MessageId) -> StoreResult<Option<Message>> {
        let row = sqlx::query_as!(
            MessageRow,
            "SELECT id, area_id, number, from_user_id, from_name, to_name, to_user_id, subject,
                    body, posted_at, reply_to, times_read
             FROM messages WHERE id = ? AND deleted = 0",
            id.0
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(Message::try_from).transpose()
    }

    /// The first message in an area numbered `from` or higher (`forward`), or numbered
    /// `from` or lower (backward). Deleted messages are skipped.
    pub async fn message_at_or(
        &self,
        area: AreaId,
        from: u32,
        forward: bool,
    ) -> StoreResult<Option<Message>> {
        let from = i64::from(from);
        let row = if forward {
            sqlx::query_as!(
                MessageRow,
                "SELECT id, area_id, number, from_user_id, from_name, to_name, to_user_id, subject,
                        body, posted_at, reply_to, times_read
                 FROM messages WHERE area_id = ? AND number >= ? AND deleted = 0
                 ORDER BY number LIMIT 1",
                area.0,
                from
            )
            .fetch_optional(&self.pool)
            .await?
        } else {
            sqlx::query_as!(
                MessageRow,
                "SELECT id, area_id, number, from_user_id, from_name, to_name, to_user_id, subject,
                        body, posted_at, reply_to, times_read
                 FROM messages WHERE area_id = ? AND number <= ? AND deleted = 0
                 ORDER BY number DESC LIMIT 1",
                area.0,
                from
            )
            .fetch_optional(&self.pool)
            .await?
        };
        row.map(Message::try_from).transpose()
    }

    /// Up to `limit` messages starting at number `from`, in order (for scans).
    pub async fn messages_from(
        &self,
        area: AreaId,
        from: u32,
        limit: u32,
    ) -> StoreResult<Vec<Message>> {
        let from = i64::from(from);
        let limit = i64::from(limit);
        let rows = sqlx::query_as!(
            MessageRow,
            "SELECT id, area_id, number, from_user_id, from_name, to_name, to_user_id, subject,
                    body, posted_at, reply_to, times_read
             FROM messages WHERE area_id = ? AND number >= ? AND deleted = 0
             ORDER BY number LIMIT ?",
            area.0,
            from,
            limit
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(Message::try_from).collect()
    }

    /// Count a read of a message.
    pub async fn mark_read(&self, id: MessageId) -> StoreResult<()> {
        sqlx::query!(
            "UPDATE messages SET times_read = times_read + 1 WHERE id = ?",
            id.0
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn reply_count(&self, id: MessageId) -> StoreResult<u32> {
        let n = sqlx::query_scalar!(
            "SELECT COUNT(*) FROM messages WHERE reply_to = ? AND deleted = 0",
            id.0
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(u32_of(n))
    }

    pub async fn delete_message(&self, id: MessageId) -> StoreResult<()> {
        sqlx::query!("UPDATE messages SET deleted = 1 WHERE id = ?", id.0)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // ---- mail ----------------------------------------------------------------------

    /// Mail addressed to a user, oldest first, with a flag for unread ones.
    pub async fn mailbox(&self, user: UserId) -> StoreResult<Vec<(Message, bool)>> {
        let mail = self.mail_area().await?;
        let last = self.last_read(user, mail.id).await?;
        let rows = sqlx::query_as!(
            MessageRow,
            "SELECT id, area_id, number, from_user_id, from_name, to_name, to_user_id, subject,
                    body, posted_at, reply_to, times_read
             FROM messages WHERE area_id = ? AND to_user_id = ? AND deleted = 0
             ORDER BY number",
            mail.id.0,
            user.0
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|r| {
                Message::try_from(r).map(|m| {
                    let unread = m.number > last;
                    (m, unread)
                })
            })
            .collect()
    }

    // ---- last-read pointers ----------------------------------------------------------

    pub async fn last_read(&self, user: UserId, area: AreaId) -> StoreResult<u32> {
        let n = sqlx::query_scalar!(
            "SELECT last_number FROM last_read WHERE user_id = ? AND area_id = ?",
            user.0,
            area.0
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(n.map(u32_of).unwrap_or(0))
    }

    /// Move a user's pointer forward to `number` (never backwards).
    pub async fn advance_last_read(
        &self,
        user: UserId,
        area: AreaId,
        number: u32,
    ) -> StoreResult<()> {
        let n = i64::from(number);
        sqlx::query!(
            "INSERT INTO last_read (user_id, area_id, last_number) VALUES (?, ?, ?)
             ON CONFLICT(user_id, area_id) DO UPDATE SET last_number = MAX(last_number, excluded.last_number)",
            user.0,
            area.0,
            n
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Set a user's pointer to exactly `number` (e.g. to leave messages unread).
    pub async fn set_last_read(&self, user: UserId, area: AreaId, number: u32) -> StoreResult<()> {
        let n = i64::from(number);
        sqlx::query!(
            "INSERT INTO last_read (user_id, area_id, last_number) VALUES (?, ?, ?)
             ON CONFLICT(user_id, area_id) DO UPDATE SET last_number = excluded.last_number",
            user.0,
            area.0,
            n
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Unread counts in every public area the user may read (areas with nothing new
    /// included, with `new` 0), in configured order.
    pub async fn new_counts(&self, user: UserId, access: u8) -> StoreResult<Vec<NewCount>> {
        let access = i64::from(access);
        let rows = sqlx::query!(
            r#"SELECT a.id AS "id!", a.name AS "name!", a.description AS "description!",
                      a.read_access AS "read_access!", a.post_access AS "post_access!",
                      a.is_mail AS "is_mail!",
                      COALESCE(lr.last_number, 0) AS "last!: i64",
                      (SELECT COUNT(*) FROM messages m
                       WHERE m.area_id = a.id AND m.deleted = 0
                         AND m.number > COALESCE(lr.last_number, 0)) AS "new!: i64"
               FROM message_areas a
               LEFT JOIN last_read lr ON lr.area_id = a.id AND lr.user_id = ?
               WHERE a.active = 1 AND a.is_mail = 0 AND a.read_access <= ?
               ORDER BY a.sort_order, a.name"#,
            user.0,
            access
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| NewCount {
                area: AreaRow {
                    id: r.id,
                    name: r.name,
                    description: r.description,
                    read_access: r.read_access,
                    post_access: r.post_access,
                    is_mail: r.is_mail,
                }
                .into(),
                new: u32_of(r.new),
                last_read: u32_of(r.last),
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use lantern_core::{AccessLevel, AnsiCompat, NewUser, TO_ALL};

    use super::*;

    async fn setup() -> (Store, User, User) {
        let store = Store::open_memory().await.unwrap();
        let mk = |name: &str, bbs| NewUser {
            name: name.into(),
            password: "pw".into(),
            location: String::new(),
            system_type: String::new(),
            phone: String::new(),
            ansi: AnsiCompat::Full,
            access: AccessLevel { bbs, files: bbs },
            time_limit_minutes: 60,
        };
        let a = store.create_user(&mk("ALICE", 10)).await.unwrap();
        let b = store.create_user(&mk("BOB", 10)).await.unwrap();
        store
            .sync_message_areas(&[
                AreaConfig {
                    name: "GENERAL".into(),
                    description: "General".into(),
                    read_access: 0,
                    post_access: 10,
                },
                AreaConfig {
                    name: "SYSOPS".into(),
                    description: "Sysops only".into(),
                    read_access: 200,
                    post_access: 200,
                },
            ])
            .await
            .unwrap();
        (store, a, b)
    }

    fn msg(area: AreaId, subject: &str) -> NewMessage {
        NewMessage {
            area,
            to_name: TO_ALL.into(),
            to_user: None,
            subject: subject.into(),
            body: "hello".into(),
            reply_to: None,
        }
    }

    #[tokio::test]
    async fn areas_respect_access_and_config() {
        let (store, _, _) = setup().await;
        let names: Vec<_> = store
            .message_areas(10)
            .await
            .unwrap()
            .into_iter()
            .map(|s| s.area.name)
            .collect();
        assert_eq!(names, vec!["GENERAL"]);
        assert_eq!(store.message_areas(255).await.unwrap().len(), 2);
        // Removing an area from the config hides it; mail is never listed.
        store
            .sync_message_areas(&[AreaConfig {
                name: "SYSOPS".into(),
                description: "x".into(),
                read_access: 0,
                post_access: 0,
            }])
            .await
            .unwrap();
        let names: Vec<_> = store
            .message_areas(255)
            .await
            .unwrap()
            .into_iter()
            .map(|s| s.area.name)
            .collect();
        assert_eq!(names, vec!["SYSOPS"]);
        assert!(store.message_area("general").await.unwrap().is_none());
        assert!(store.mail_area().await.unwrap().is_mail);
    }

    #[tokio::test]
    async fn posting_numbers_and_navigation() {
        let (store, a, b) = setup().await;
        let g = store.message_area("GENERAL").await.unwrap().unwrap();
        let m1 = store.post_message(&a, &msg(g.id, "one")).await.unwrap();
        let m2 = store.post_message(&b, &msg(g.id, "two")).await.unwrap();
        let mut r = msg(g.id, "Re: one");
        r.reply_to = Some(m1.id);
        let m3 = store.post_message(&b, &r).await.unwrap();
        assert_eq!((m1.number, m2.number, m3.number), (1, 2, 3));
        assert_eq!(store.reply_count(m1.id).await.unwrap(), 1);
        store.delete_message(m2.id).await.unwrap();
        assert_eq!(
            store
                .message_at_or(g.id, 2, true)
                .await
                .unwrap()
                .unwrap()
                .number,
            3
        );
        assert_eq!(
            store
                .message_at_or(g.id, 2, false)
                .await
                .unwrap()
                .unwrap()
                .number,
            1
        );
        assert!(store.message_at_or(g.id, 4, true).await.unwrap().is_none());
        assert_eq!(store.messages_from(g.id, 1, 10).await.unwrap().len(), 2);
        store.mark_read(m1.id).await.unwrap();
        assert_eq!(
            store
                .message_by_id(m1.id)
                .await
                .unwrap()
                .unwrap()
                .times_read,
            1
        );
        let s = &store.message_areas(10).await.unwrap()[0];
        assert_eq!((s.count, s.high), (2, 3));
    }

    #[tokio::test]
    async fn new_counts_follow_last_read() {
        let (store, a, b) = setup().await;
        let g = store.message_area("GENERAL").await.unwrap().unwrap();
        for s in ["1", "2", "3"] {
            store.post_message(&a, &msg(g.id, s)).await.unwrap();
        }
        let n = store.new_counts(b.id, 10).await.unwrap();
        assert_eq!((n[0].new, n[0].last_read), (3, 0));
        store.advance_last_read(b.id, g.id, 2).await.unwrap();
        store.advance_last_read(b.id, g.id, 1).await.unwrap(); // never moves back
        assert_eq!(store.new_counts(b.id, 10).await.unwrap()[0].new, 1);
        store.set_last_read(b.id, g.id, 0).await.unwrap();
        assert_eq!(store.new_counts(b.id, 10).await.unwrap()[0].new, 3);
    }

    #[tokio::test]
    async fn mail_is_private_and_tracks_unread() {
        let (store, a, b) = setup().await;
        let mail = store.mail_area().await.unwrap();
        let mut m = msg(mail.id, "secret");
        m.to_name = b.name.clone();
        m.to_user = Some(b.id);
        let sent = store.post_message(&a, &m).await.unwrap();
        assert!(store.mailbox(a.id).await.unwrap().is_empty());
        let boxed = store.mailbox(b.id).await.unwrap();
        assert_eq!(boxed.len(), 1);
        assert!(boxed[0].1);
        store
            .advance_last_read(b.id, mail.id, sent.number)
            .await
            .unwrap();
        assert!(!store.mailbox(b.id).await.unwrap()[0].1);
        // Mail never shows up in public new scans.
        assert!(store
            .new_counts(b.id, 255)
            .await
            .unwrap()
            .iter()
            .all(|n| !n.area.is_mail));
    }
}
