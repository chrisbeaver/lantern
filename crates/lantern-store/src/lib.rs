//! SQLite persistence for Lantern (sqlx, WAL mode).
//!
//! Queries are compile-time checked against the migrations; offline metadata lives in
//! `.sqlx/` at the workspace root (regenerate with `make sqlx-prepare`).

mod files;
mod import;
mod messages;
mod password;

use std::path::Path;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use lantern_core::{AccessLevel, AnsiCompat, HelpLevel, NewUser, NodeNumber, User, UserId};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::SqlitePool;

pub use files::{DiskFile, FileAreaConfig};
pub use import::{ImportMessage, ImportUser, UserImport, LOCKED_PASSWORD};
pub use messages::{AreaConfig, NewCount};
pub use password::{hash_password, verify_password};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("a user with that name already exists")]
    NameTaken,
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("migration error: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("password hashing failed")]
    Hash,
    #[error("stored data is invalid: {0}")]
    Corrupt(String),
}

pub type StoreResult<T> = Result<T, StoreError>;

/// Result of a login attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Login {
    Ok(User),
    BadPassword,
    NoSuchUser,
    /// The account has no usable password yet (imported from another BBS); the sysop
    /// has to set one.
    Locked,
}

/// Identifies a row in the call log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallId(pub i64);

/// The previous caller, for the logon screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastCaller {
    pub name: String,
    pub quote: Option<String>,
}

#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
}

struct UserRow {
    id: i64,
    name: String,
    location: String,
    system_type: String,
    phone: String,
    bbs_access: i64,
    files_access: i64,
    time_limit_minutes: i64,
    help_level: String,
    ansi: String,
    screen_length: i64,
    first_call: String,
    last_call: Option<String>,
    total_calls: i64,
}

fn parse_time(s: &str) -> StoreResult<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|e| StoreError::Corrupt(format!("bad timestamp {s:?}: {e}")))
}

fn fmt_time(t: DateTime<Utc>) -> String {
    t.to_rfc3339()
}

fn clamp_u8(v: i64) -> u8 {
    v.clamp(0, 255) as u8
}

impl TryFrom<UserRow> for User {
    type Error = StoreError;

    fn try_from(r: UserRow) -> StoreResult<User> {
        Ok(User {
            id: UserId(r.id),
            name: r.name,
            location: r.location,
            system_type: r.system_type,
            phone: r.phone,
            access: AccessLevel {
                bbs: clamp_u8(r.bbs_access),
                files: clamp_u8(r.files_access),
            },
            time_limit_minutes: r.time_limit_minutes.max(0) as u32,
            help_level: HelpLevel::parse(&r.help_level)
                .ok_or_else(|| StoreError::Corrupt(format!("help level {:?}", r.help_level)))?,
            ansi: AnsiCompat::parse(&r.ansi)
                .ok_or_else(|| StoreError::Corrupt(format!("ansi {:?}", r.ansi)))?,
            screen_length: r.screen_length.clamp(0, 255) as u8,
            first_call: parse_time(&r.first_call)?,
            last_call: r.last_call.as_deref().map(parse_time).transpose()?,
            total_calls: r.total_calls.max(0) as u32,
        })
    }
}

impl Store {
    /// Open (creating if needed) the database file and apply migrations.
    pub async fn open(path: &Path) -> StoreResult<Store> {
        let opts = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(std::time::Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(8)
            .connect_with(opts)
            .await?;
        Store::migrate(pool).await
    }

    /// In-memory database for tests.
    pub async fn open_memory() -> StoreResult<Store> {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(true);
        // One connection: each in-memory connection would be a separate database.
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await?;
        Store::migrate(pool).await
    }

    async fn migrate(pool: SqlitePool) -> StoreResult<Store> {
        sqlx::migrate!("./migrations").run(&pool).await?;
        Ok(Store { pool })
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }

    // ---- users ---------------------------------------------------------------------

    /// Create a user. The name must already be validated/normalised by the caller.
    pub async fn create_user(&self, new: &NewUser) -> StoreResult<User> {
        let hash = hash_password(&new.password).await?;
        let now = fmt_time(Utc::now());
        let ansi = new.ansi.as_str();
        let bbs = i64::from(new.access.bbs);
        let files = i64::from(new.access.files);
        let limit = i64::from(new.time_limit_minutes);
        let res = sqlx::query!(
            "INSERT INTO users (name, password_hash, location, system_type, phone, bbs_access,
                                files_access, time_limit_minutes, ansi, first_call)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            new.name,
            hash,
            new.location,
            new.system_type,
            new.phone,
            bbs,
            files,
            limit,
            ansi,
            now,
        )
        .execute(&self.pool)
        .await;
        let id = match res {
            Ok(r) => r.last_insert_rowid(),
            Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
                return Err(StoreError::NameTaken)
            }
            Err(e) => return Err(e.into()),
        };
        tracing::info!(user = %new.name, id, "user created");
        self.user_by_id(UserId(id))
            .await?
            .ok_or_else(|| StoreError::Corrupt("new user vanished".into()))
    }

    pub async fn user_by_id(&self, id: UserId) -> StoreResult<Option<User>> {
        let row = sqlx::query_as!(
            UserRow,
            "SELECT id, name, location, system_type, phone, bbs_access, files_access,
                    time_limit_minutes, help_level, ansi, screen_length, first_call, last_call,
                    total_calls
             FROM users WHERE id = ?",
            id.0
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(User::try_from).transpose()
    }

    /// Case-insensitive lookup.
    pub async fn user_by_name(&self, name: &str) -> StoreResult<Option<User>> {
        let row = sqlx::query_as!(
            UserRow,
            "SELECT id, name, location, system_type, phone, bbs_access, files_access,
                    time_limit_minutes, help_level, ansi, screen_length, first_call, last_call,
                    total_calls
             FROM users WHERE name = ?",
            name
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(User::try_from).transpose()
    }

    /// Every user, by name.
    pub async fn users(&self) -> StoreResult<Vec<User>> {
        let rows = sqlx::query_as!(
            UserRow,
            "SELECT id, name, location, system_type, phone, bbs_access, files_access,
                    time_limit_minutes, help_level, ansi, screen_length, first_call, last_call,
                    total_calls
             FROM users ORDER BY name"
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(User::try_from).collect()
    }

    pub async fn user_count(&self) -> StoreResult<u64> {
        let n = sqlx::query_scalar!("SELECT COUNT(*) FROM users")
            .fetch_one(&self.pool)
            .await?;
        Ok(n.max(0) as u64)
    }

    /// Check a name/password pair. Takes about the same time whether or not the user
    /// exists, so the login prompt doesn't reveal which names are registered.
    pub async fn login(&self, name: &str, password: &str) -> StoreResult<Login> {
        let row = sqlx::query!("SELECT id, password_hash FROM users WHERE name = ?", name)
            .fetch_optional(&self.pool)
            .await?;
        let Some(row) = row else {
            // Burn comparable time.
            let _ = verify_password(password, password::DUMMY_HASH).await;
            return Ok(Login::NoSuchUser);
        };
        if row.password_hash == LOCKED_PASSWORD {
            let _ = verify_password(password, password::DUMMY_HASH).await;
            return Ok(Login::Locked);
        }
        if !verify_password(password, &row.password_hash).await? {
            return Ok(Login::BadPassword);
        }
        let user = self
            .user_by_id(UserId(row.id))
            .await?
            .ok_or_else(|| StoreError::Corrupt("user vanished during login".into()))?;
        Ok(Login::Ok(user))
    }

    pub async fn set_password(&self, id: UserId, password: &str) -> StoreResult<()> {
        let hash = hash_password(password).await?;
        sqlx::query!(
            "UPDATE users SET password_hash = ? WHERE id = ?",
            hash,
            id.0
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn set_access(
        &self,
        id: UserId,
        access: AccessLevel,
        time_limit: u32,
    ) -> StoreResult<()> {
        let bbs = i64::from(access.bbs);
        let files = i64::from(access.files);
        let limit = i64::from(time_limit);
        sqlx::query!(
            "UPDATE users SET bbs_access = ?, files_access = ?, time_limit_minutes = ? WHERE id = ?",
            bbs,
            files,
            limit,
            id.0
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    // ---- calls ---------------------------------------------------------------------

    /// Record a login: adds a call-log row, bumps the user's call count and last-call
    /// time, and updates the node row. Returns the call id and the system-wide caller
    /// number of this call.
    pub async fn start_call(
        &self,
        user: &User,
        node: NodeNumber,
        transport: &str,
    ) -> StoreResult<(CallId, u64)> {
        let now = fmt_time(Utc::now());
        let node_n = i64::from(node.0);
        let mut tx = self.pool.begin().await?;
        let id = sqlx::query!(
            "INSERT INTO call_log (user_id, user_name, node, transport, login_at) VALUES (?, ?, ?, ?, ?)",
            user.id.0,
            user.name,
            node_n,
            transport,
            now
        )
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
        sqlx::query!(
            "UPDATE users SET total_calls = total_calls + 1, last_call = ? WHERE id = ?",
            now,
            user.id.0
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!(
            "INSERT INTO nodes (number, last_user_id, last_call) VALUES (?, ?, ?)
             ON CONFLICT(number) DO UPDATE SET last_user_id = excluded.last_user_id,
                                              last_call = excluded.last_call",
            node_n,
            user.id.0,
            now
        )
        .execute(&mut *tx)
        .await?;
        let number = sqlx::query_scalar!("SELECT COUNT(*) FROM call_log")
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok((CallId(id), number.max(0) as u64))
    }

    /// Record a logoff and the caller's parting quote.
    pub async fn end_call(&self, call: CallId, quote: Option<&str>) -> StoreResult<()> {
        let now = fmt_time(Utc::now());
        sqlx::query!(
            "UPDATE call_log SET logout_at = ?, quote = ? WHERE id = ?",
            now,
            quote,
            call.0
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The most recent completed call other than `exclude`.
    pub async fn last_caller(&self, exclude: Option<CallId>) -> StoreResult<Option<LastCaller>> {
        let exclude = exclude.map(|c| c.0).unwrap_or(-1);
        let row = sqlx::query!(
            "SELECT user_name, quote FROM call_log WHERE id != ? ORDER BY id DESC LIMIT 1",
            exclude
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| LastCaller {
            name: r.user_name,
            quote: r.quote.filter(|q| !q.trim().is_empty()),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_user(name: &str) -> NewUser {
        NewUser {
            name: name.into(),
            password: "hunter22".into(),
            location: "Anytown".into(),
            system_type: "PC".into(),
            phone: "555-0100".into(),
            ansi: AnsiCompat::Full,
            access: AccessLevel { bbs: 10, files: 10 },
            time_limit_minutes: 30,
        }
    }

    #[tokio::test]
    async fn create_and_login() {
        let store = Store::open_memory().await.unwrap();
        let u = store.create_user(&new_user("JOE USER")).await.unwrap();
        assert_eq!(u.name, "JOE USER");
        assert_eq!(u.total_calls, 0);
        assert!(matches!(
            store.create_user(&new_user("joe user")).await,
            Err(StoreError::NameTaken)
        ));
        assert_eq!(
            store.login("joe user", "hunter22").await.unwrap(),
            Login::Ok(u.clone())
        );
        assert_eq!(
            store.login("JOE USER", "wrong").await.unwrap(),
            Login::BadPassword
        );
        assert_eq!(store.login("NOBODY", "x").await.unwrap(), Login::NoSuchUser);
        store.set_password(u.id, "newpass").await.unwrap();
        assert!(matches!(
            store.login("JOE USER", "newpass").await.unwrap(),
            Login::Ok(_)
        ));
        assert_eq!(store.user_count().await.unwrap(), 1);
        assert_eq!(store.users().await.unwrap()[0].name, "JOE USER");
    }

    #[tokio::test]
    async fn calls_and_last_caller() {
        let store = Store::open_memory().await.unwrap();
        let a = store.create_user(&new_user("ALICE")).await.unwrap();
        let b = store.create_user(&new_user("BOB")).await.unwrap();
        assert_eq!(store.last_caller(None).await.unwrap(), None);
        let (c1, n1) = store.start_call(&a, NodeNumber(1), "telnet").await.unwrap();
        store.end_call(c1, Some("Bye all")).await.unwrap();
        let (c2, n2) = store.start_call(&b, NodeNumber(2), "ssh").await.unwrap();
        assert_eq!((n1, n2), (1, 2));
        assert_eq!(
            store.last_caller(Some(c2)).await.unwrap(),
            Some(LastCaller {
                name: "ALICE".into(),
                quote: Some("Bye all".into())
            })
        );
        let a = store.user_by_id(a.id).await.unwrap().unwrap();
        assert_eq!(a.total_calls, 1);
        assert!(a.last_call.is_some());
    }

    #[tokio::test]
    async fn file_database_uses_wal() {
        let dir = std::env::temp_dir().join(format!("lantern-store-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.db");
        let store = Store::open(&path).await.unwrap();
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(mode, "wal");
        store.close().await;
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
