use chrono::{DateTime, Utc};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileAreaId(pub i64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileArea {
    pub id: FileAreaId,
    pub name: String,
    pub description: String,
    /// Directory holding the files (absolute, or relative to the data dir).
    pub path: String,
    pub access: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub area: FileAreaId,
    pub filename: String,
    pub size: u64,
    pub description: String,
    pub uploaded_by: String,
    pub added_at: DateTime<Utc>,
    pub downloads: u32,
}

/// A file area with its file count, for lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileAreaSummary {
    pub area: FileArea,
    pub count: u32,
}

/// Size in whole kilobytes, rounded up, as BBS file lists show it ("20k").
pub fn size_k(bytes: u64) -> u64 {
    bytes.div_ceil(1024)
}

#[cfg(test)]
mod tests {
    #[test]
    fn kilobytes_round_up() {
        assert_eq!(super::size_k(0), 0);
        assert_eq!(super::size_k(1), 1);
        assert_eq!(super::size_k(20_000), 20);
        assert_eq!(super::size_k(20_480), 20);
    }
}
