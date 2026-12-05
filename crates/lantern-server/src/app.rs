//! State shared by every session (read-only apart from the node manager and store).

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Context;
use lantern_core::{AccessLevel, AnsiCompat, NewUser};
use lantern_store::Store;
use lantern_term::{Interrupt, Theme};
use tokio::sync::watch;

use crate::config::Config;
use crate::menu::{load_menus, Menu};
use crate::nodes::NodeManager;
use crate::strings::Strings;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct App {
    pub config: Config,
    pub store: Store,
    pub strings: Strings,
    pub menus: HashMap<String, Menu>,
    pub theme: Theme,
    pub nodes: NodeManager,
    /// Doors, sorted by hotkey.
    pub doors: Vec<lantern_doors::DoorConfig>,
    /// Welcome screen art (CP437 ANSI), if present.
    pub welcome_ans: Option<Vec<u8>>,
    /// Set to `Some(Shutdown(..))` when the server is stopping.
    pub shutdown: watch::Receiver<Option<Interrupt>>,
}

impl App {
    /// Load everything a session needs. Fails fast at startup on bad config or assets.
    pub async fn load(
        config: Config,
        shutdown: watch::Receiver<Option<Interrupt>>,
    ) -> anyhow::Result<Arc<App>> {
        std::fs::create_dir_all(&config.paths.data_dir)
            .with_context(|| format!("creating data dir {}", config.paths.data_dir.display()))?;
        let store = Store::open(&config.database_path())
            .await
            .with_context(|| format!("opening database {}", config.database_path().display()))?;
        let strings = Strings::load(config.paths.strings.as_deref()).context("loading strings")?;
        let menus = load_menus(&config.paths.assets_dir.join("menus")).context("loading menus")?;
        let welcome_path = config.paths.assets_dir.join("screens").join("welcome.ans");
        let welcome_ans = std::fs::read(&welcome_path).ok();
        if welcome_ans.is_none() {
            tracing::warn!(path = %welcome_path.display(), "no welcome screen; using text only");
        }
        let doors_dir = config.resolve(&config.paths.doors_dir);
        let doors = lantern_doors::load_doors(&doors_dir)
            .with_context(|| format!("loading doors from {}", doors_dir.display()))?;
        tracing::info!(count = doors.len(), dir = %doors_dir.display(), "doors loaded");
        let nodes = NodeManager::spawn(config.nodes.max);
        let app = App {
            doors,
            config,
            store,
            strings,
            menus,
            theme: Theme::default(),
            nodes,
            welcome_ans,
            shutdown,
        };
        app.ensure_guest().await?;
        app.sync_areas().await?;
        Ok(Arc::new(app))
    }

    /// Make sure the guest account exists when guests are enabled. Its password is random:
    /// guests come in through the new-user menu, never by name and password.
    async fn ensure_guest(&self) -> anyhow::Result<()> {
        let g = &self.config.guest;
        if !g.enabled || self.store.user_by_name(&g.name).await?.is_some() {
            return Ok(());
        }
        let password: String = {
            use rand::RngExt;
            let mut rng = rand::rng();
            (0..32)
                .map(|_| rng.sample(rand::distr::Alphanumeric) as char)
                .collect()
        };
        self.store
            .create_user(&NewUser {
                name: g.name.to_uppercase(),
                password,
                location: String::new(),
                system_type: String::new(),
                phone: String::new(),
                ansi: AnsiCompat::Full,
                access: AccessLevel { bbs: 0, files: 0 },
                time_limit_minutes: g.time_limit_minutes,
            })
            .await?;
        Ok(())
    }

    /// Apply the configured message and file areas to the database and pick up files
    /// already on disk.
    async fn sync_areas(&self) -> anyhow::Result<()> {
        let areas: Vec<_> = self
            .config
            .message_areas
            .iter()
            .map(|a| lantern_store::AreaConfig {
                name: a.name.to_uppercase(),
                description: a.description.clone(),
                read_access: a.read_access,
                post_access: a.post_access,
            })
            .collect();
        self.store.sync_message_areas(&areas).await?;
        let file_areas: Vec<_> = self
            .config
            .file_areas
            .iter()
            .map(|a| lantern_store::FileAreaConfig {
                name: a.name.to_uppercase(),
                description: a.description.clone(),
                path: self.config.resolve(&a.path).display().to_string(),
                access: a.access,
            })
            .collect();
        self.store.sync_file_areas(&file_areas).await?;
        for area in self.store.file_areas(255).await? {
            self.rescan_files(&area.area).await?;
        }
        Ok(())
    }

    /// Re-read a file area's directory into the database.
    pub async fn rescan_files(&self, area: &lantern_core::FileArea) -> anyhow::Result<()> {
        let path = std::path::PathBuf::from(&area.path);
        let files = tokio::task::spawn_blocking(move || crate::filescan::scan(&path)).await?;
        self.store.sync_files(area.id, &files).await?;
        Ok(())
    }

    pub fn menu(&self, name: &str) -> Option<&Menu> {
        self.menus.get(name)
    }

    pub fn main_menu(&self) -> &Menu {
        // load_menus guarantees "main" exists.
        &self.menus["main"]
    }

    pub fn is_guest(&self, name: &str) -> bool {
        self.config.guest.enabled && name.eq_ignore_ascii_case(&self.config.guest.name)
    }
}
