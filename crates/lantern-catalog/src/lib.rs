//! Lantern's door catalog and installer.
//!
//! * [`catalog`]: the door directory (`assets/doors/catalog.toml`), generated from public
//!   door archives by `tools/doors/catalog.py`: titles, authors, platforms, download
//!   links with SHA-256, and registration keys published alongside.
//! * [`recipe`]: hand-written install recipes (`assets/doors/recipes/<id>.toml`) for doors
//!   that install with no questions asked, each with one or more builds (native Linux,
//!   Linux from source, original DOS) and a scripted check that the game really runs.
//! * [`install`]: download (mirrors, hash check), unpack, run setup steps, write the door
//!   config; also the manual path, where the sysop supplies a .zip file or URL.
//! * [`expect`]: drive interactive programs (DOS setup tools, the game itself) by
//!   waiting for text and typing answers.
//! * [`verify`]: launch an installed door the way a caller would and check it answers.
//! * [`record`]: record a sysop running a door's setup by hand and write a recipe from it.
//! * [`triage`]: try every catalog door in a scratch board and sort them: works, needs
//!   its setup program, doesn't answer, broken.
//!
//! No game files are stored in the repository: everything is fetched on the sysop's
//! machine from the archives the catalog names.

pub mod catalog;
pub mod detect;
pub mod expect;
pub mod fetch;
pub mod install;
pub mod recipe;
pub mod record;
pub mod triage;
pub mod verify;

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    #[error("can't read {0}: {1}")]
    Read(PathBuf, std::io::Error),
    #[error("invalid {0}: {1}")]
    Parse(PathBuf, String),
    #[error("{0}")]
    Invalid(String),
    #[error("download failed: {0}")]
    Download(String),
    #[error("{0} is not installed (needed for this door): {1}")]
    Missing(String, String),
    #[error("{0}")]
    Step(String),
    #[error("{0}")]
    Door(#[from] lantern_doors::DoorError),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, CatalogError>;

/// Where things go on this system, from `lantern.toml`.
#[derive(Debug, Clone)]
pub struct Paths {
    /// Door configs (`paths.doors_dir`), one `<id>.toml` each.
    pub doors_dir: PathBuf,
    /// The doors' own files: `<data_dir>/doors/<id>/`.
    pub games_dir: PathBuf,
    /// Downloaded archives, kept so a reinstall needs no network.
    pub cache_dir: PathBuf,
    /// Scratch for setup runs and verification.
    pub work_dir: PathBuf,
    /// The catalog and recipes (`<assets_dir>/doors`).
    pub assets: PathBuf,
    /// DOSEMU2 launcher.
    pub dosemu: PathBuf,
    /// Highest node number; per-node setup steps run for 1..=nodes.
    pub nodes: u16,
    /// Board name and sysop, for doors that ask during setup.
    pub bbs_name: String,
    pub sysop: String,
}
