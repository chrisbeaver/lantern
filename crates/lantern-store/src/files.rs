//! File areas and file listings. Files arrive by upload ([`Store::add_upload`]) or by
//! the sysop putting them in an area's directory, which the server picks up with
//! [`Store::sync_files`].

use chrono::{DateTime, Utc};
use lantern_core::{FileArea, FileAreaId, FileAreaSummary, FileEntry};

use crate::{fmt_time, parse_time, Store, StoreResult};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileAreaConfig {
    pub name: String,
    pub description: String,
    pub path: String,
    pub access: u8,
}

/// A file found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskFile {
    pub filename: String,
    pub size: u64,
    pub description: String,
    pub modified: DateTime<Utc>,
}

struct FileAreaRow {
    id: i64,
    name: String,
    description: String,
    path: String,
    access: i64,
}

impl From<FileAreaRow> for FileArea {
    fn from(r: FileAreaRow) -> FileArea {
        FileArea {
            id: FileAreaId(r.id),
            name: r.name,
            description: r.description,
            path: r.path,
            access: r.access.clamp(0, 255) as u8,
        }
    }
}

struct FileRow {
    area_id: i64,
    filename: String,
    size: i64,
    description: String,
    uploaded_by: String,
    added_at: String,
    downloads: i64,
}

impl FileRow {
    fn into_entry(self) -> StoreResult<FileEntry> {
        Ok(FileEntry {
            area: FileAreaId(self.area_id),
            filename: self.filename,
            size: self.size.max(0) as u64,
            description: self.description,
            uploaded_by: self.uploaded_by,
            added_at: parse_time(&self.added_at)?,
            downloads: self.downloads.clamp(0, i64::from(u32::MAX)) as u32,
        })
    }
}

impl Store {
    /// Make the file areas match the configuration (create/update, hide removed ones).
    pub async fn sync_file_areas(&self, areas: &[FileAreaConfig]) -> StoreResult<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query!("UPDATE file_areas SET active = 0")
            .execute(&mut *tx)
            .await?;
        for (i, a) in areas.iter().enumerate() {
            let order = i as i64;
            let access = i64::from(a.access);
            sqlx::query!(
                "INSERT INTO file_areas (name, description, path, access, sort_order, active)
                 VALUES (?, ?, ?, ?, ?, 1)
                 ON CONFLICT(name) DO UPDATE SET description = excluded.description,
                     path = excluded.path, access = excluded.access,
                     sort_order = excluded.sort_order, active = 1",
                a.name,
                a.description,
                a.path,
                access,
                order
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn file_areas(&self, access: u8) -> StoreResult<Vec<FileAreaSummary>> {
        let access = i64::from(access);
        let rows = sqlx::query!(
            r#"SELECT a.id AS "id!", a.name AS "name!", a.description AS "description!",
                      a.path AS "path!", a.access AS "access!", COUNT(f.id) AS "count!: i64"
               FROM file_areas a LEFT JOIN files f ON f.area_id = a.id
               WHERE a.active = 1 AND a.access <= ?
               GROUP BY a.id ORDER BY a.sort_order, a.name"#,
            access
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| FileAreaSummary {
                area: FileAreaRow {
                    id: r.id,
                    name: r.name,
                    description: r.description,
                    path: r.path,
                    access: r.access,
                }
                .into(),
                count: r.count.clamp(0, i64::from(u32::MAX)) as u32,
            })
            .collect())
    }

    pub async fn file_area(&self, name: &str) -> StoreResult<Option<FileArea>> {
        let row = sqlx::query_as!(
            FileAreaRow,
            "SELECT id, name, description, path, access FROM file_areas WHERE name = ? AND active = 1",
            name
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(Into::into))
    }

    /// Bring an area's file list in line with what's on disk: new files are added (with
    /// the description found on disk, if any), sizes refreshed, missing files dropped.
    /// Descriptions already in the database are kept unless the disk has one.
    pub async fn sync_files(&self, area: FileAreaId, on_disk: &[DiskFile]) -> StoreResult<()> {
        let mut tx = self.pool.begin().await?;
        let existing: Vec<String> =
            sqlx::query_scalar!("SELECT filename FROM files WHERE area_id = ?", area.0)
                .fetch_all(&mut *tx)
                .await?;
        for name in &existing {
            if !on_disk
                .iter()
                .any(|f| f.filename.eq_ignore_ascii_case(name))
            {
                sqlx::query!(
                    "DELETE FROM files WHERE area_id = ? AND filename = ?",
                    area.0,
                    name
                )
                .execute(&mut *tx)
                .await?;
            }
        }
        for f in on_disk {
            let size = f.size.min(i64::MAX as u64) as i64;
            let added = fmt_time(f.modified);
            sqlx::query!(
                "INSERT INTO files (area_id, filename, size, description, added_at) VALUES (?, ?, ?, ?, ?)
                 ON CONFLICT(area_id, filename) DO UPDATE SET size = excluded.size,
                     description = CASE WHEN excluded.description != '' THEN excluded.description
                                        ELSE files.description END",
                area.0,
                f.filename,
                size,
                f.description,
                added
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Files in an area in name order; with `from`, only names at or after it.
    pub async fn files(&self, area: FileAreaId, from: &str) -> StoreResult<Vec<FileEntry>> {
        let rows = sqlx::query_as!(
            FileRow,
            "SELECT area_id, filename, size, description, uploaded_by, added_at, downloads
             FROM files WHERE area_id = ? AND filename >= ? COLLATE NOCASE
             ORDER BY filename COLLATE NOCASE",
            area.0,
            from
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(FileRow::into_entry).collect()
    }

    /// One file in an area, by name (case-insensitive).
    pub async fn file(&self, area: FileAreaId, filename: &str) -> StoreResult<Option<FileEntry>> {
        let row = sqlx::query_as!(
            FileRow,
            "SELECT area_id, filename, size, description, uploaded_by, added_at, downloads
             FROM files WHERE area_id = ? AND filename = ? COLLATE NOCASE",
            area.0,
            filename
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(FileRow::into_entry).transpose()
    }

    /// The name of an active area that already holds a file called `filename`
    /// (case-insensitive), for the upload duplicate check.
    pub async fn file_area_holding(&self, filename: &str) -> StoreResult<Option<String>> {
        Ok(sqlx::query_scalar!(
            "SELECT a.name FROM files f JOIN file_areas a ON a.id = f.area_id
             WHERE a.active = 1 AND f.filename = ? COLLATE NOCASE
             ORDER BY a.sort_order, a.name LIMIT 1",
            filename
        )
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Record a file a caller uploaded (already moved into the area's directory).
    pub async fn add_upload(
        &self,
        area: FileAreaId,
        filename: &str,
        size: u64,
        description: &str,
        uploaded_by: &str,
    ) -> StoreResult<()> {
        let size = size.min(i64::MAX as u64) as i64;
        let now = fmt_time(Utc::now());
        sqlx::query!(
            "INSERT INTO files (area_id, filename, size, description, uploaded_by, added_at)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(area_id, filename) DO UPDATE SET size = excluded.size,
                 description = excluded.description, uploaded_by = excluded.uploaded_by,
                 added_at = excluded.added_at, downloads = 0",
            area.0,
            filename,
            size,
            description,
            uploaded_by,
            now
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Count one successful download of a file.
    pub async fn count_download(&self, area: FileAreaId, filename: &str) -> StoreResult<()> {
        sqlx::query!(
            "UPDATE files SET downloads = downloads + 1 WHERE area_id = ? AND filename = ?",
            area.0,
            filename
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Files whose name or description contains `text` (case-insensitive), in the
    /// given areas.
    pub async fn search_files(
        &self,
        areas: &[FileAreaId],
        text: &str,
    ) -> StoreResult<Vec<FileEntry>> {
        let pattern = format!(
            "%{}%",
            text.replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        let mut out = Vec::new();
        for area in areas {
            let rows = sqlx::query_as!(
                FileRow,
                r"SELECT area_id, filename, size, description, uploaded_by, added_at, downloads
                 FROM files WHERE area_id = ?
                   AND (filename LIKE ? ESCAPE '\' OR description LIKE ? ESCAPE '\')
                 ORDER BY filename COLLATE NOCASE",
                area.0,
                pattern,
                pattern
            )
            .fetch_all(&self.pool)
            .await?;
            for r in rows {
                out.push(r.into_entry()?);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(name: &str, size: u64, desc: &str) -> DiskFile {
        DiskFile {
            filename: name.into(),
            size,
            description: desc.into(),
            modified: Utc::now(),
        }
    }

    #[tokio::test]
    async fn sync_list_and_search() {
        let store = Store::open_memory().await.unwrap();
        store
            .sync_file_areas(&[
                FileAreaConfig {
                    name: "UPLOADS".into(),
                    description: "New uploads".into(),
                    path: "files/up".into(),
                    access: 0,
                },
                FileAreaConfig {
                    name: "SYSOP".into(),
                    description: "Sysop".into(),
                    path: "files/sys".into(),
                    access: 255,
                },
            ])
            .await
            .unwrap();
        assert_eq!(store.file_areas(10).await.unwrap().len(), 1);
        let up = store.file_area("uploads").await.unwrap().unwrap();
        store
            .sync_files(
                up.id,
                &[
                    disk("README.TXT", 56, "Read me first"),
                    disk("GAME.ZIP", 20_000, ""),
                ],
            )
            .await
            .unwrap();
        let names: Vec<_> = store
            .files(up.id, "")
            .await
            .unwrap()
            .into_iter()
            .map(|f| f.filename)
            .collect();
        assert_eq!(names, vec!["GAME.ZIP", "README.TXT"]);
        assert_eq!(store.files(up.id, "h").await.unwrap().len(), 1);
        assert_eq!(store.search_files(&[up.id], "read").await.unwrap().len(), 1);
        assert_eq!(store.search_files(&[up.id], "100%").await.unwrap().len(), 0);
        // A rescan keeps descriptions and drops deleted files.
        store
            .sync_files(up.id, &[disk("README.TXT", 60, "")])
            .await
            .unwrap();
        let f = store.files(up.id, "").await.unwrap();
        assert_eq!(f.len(), 1);
        assert_eq!(
            (f[0].size, f[0].description.as_str()),
            (60, "Read me first")
        );
        assert_eq!(store.file_areas(10).await.unwrap()[0].count, 1);
    }

    #[tokio::test]
    async fn uploads_downloads_and_duplicates() {
        let store = Store::open_memory().await.unwrap();
        store
            .sync_file_areas(&[FileAreaConfig {
                name: "UPLOADS".into(),
                description: "New uploads".into(),
                path: "files/up".into(),
                access: 0,
            }])
            .await
            .unwrap();
        let up = store.file_area("uploads").await.unwrap().unwrap();
        assert_eq!(store.file_area_holding("new.zip").await.unwrap(), None);
        store
            .add_upload(up.id, "NEW.ZIP", 3000, "Fresh", "ALICE")
            .await
            .unwrap();
        assert_eq!(
            store.file_area_holding("new.zip").await.unwrap().as_deref(),
            Some("UPLOADS")
        );
        store.count_download(up.id, "NEW.ZIP").await.unwrap();
        let f = store.file(up.id, "new.zip").await.unwrap().unwrap();
        assert_eq!(
            (
                f.size,
                f.description.as_str(),
                f.uploaded_by.as_str(),
                f.downloads
            ),
            (3000, "Fresh", "ALICE", 1)
        );
        // A rescan of the directory keeps the uploader's description.
        store
            .sync_files(up.id, &[disk("NEW.ZIP", 3000, "")])
            .await
            .unwrap();
        let f = store.file(up.id, "NEW.ZIP").await.unwrap().unwrap();
        assert_eq!(
            (f.description.as_str(), f.uploaded_by.as_str()),
            ("Fresh", "ALICE")
        );
    }
}
