//! Server configuration (`/etc/lantern/lantern.toml`). Every path comes from here.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub bbs: BbsConfig,
    #[serde(default)]
    pub telnet: TelnetConfig,
    #[serde(default)]
    pub ssh: SshConfig,
    #[serde(default)]
    pub nodes: NodesConfig,
    #[serde(default)]
    pub paths: PathsConfig,
    #[serde(default)]
    pub limits: LimitsConfig,
    #[serde(default)]
    pub new_users: NewUsersConfig,
    #[serde(default)]
    pub guest: GuestConfig,
    #[serde(default)]
    pub messages: MessagesConfig,
    #[serde(default)]
    pub transfers: TransfersConfig,
    #[serde(default)]
    pub dos: DosConfig,
    /// Public message areas, in display order. Defaults to a single GENERAL area.
    #[serde(default = "default_message_areas", rename = "message_area")]
    pub message_areas: Vec<MessageAreaConfig>,
    /// File areas, in display order.
    #[serde(default, rename = "file_area")]
    pub file_areas: Vec<FileAreaConfig>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessagesConfig {
    /// Longest message, in lines.
    #[serde(default = "default_max_lines")]
    pub max_lines: usize,
}

impl Default for MessagesConfig {
    fn default() -> MessagesConfig {
        MessagesConfig {
            max_lines: default_max_lines(),
        }
    }
}

fn default_max_lines() -> usize {
    200
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageAreaConfig {
    /// Short name shown in prompts (letters, digits, - and _; up to 12 characters).
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub read_access: u8,
    #[serde(default)]
    pub post_access: u8,
}

fn default_message_areas() -> Vec<MessageAreaConfig> {
    vec![MessageAreaConfig {
        name: "GENERAL".into(),
        description: "General Messages".into(),
        read_access: 0,
        post_access: 0,
    }]
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileAreaConfig {
    pub name: String,
    pub description: String,
    /// Directory with the files; relative paths are under `paths.data_dir`.
    pub path: PathBuf,
    #[serde(default)]
    pub access: u8,
    /// Whether callers may upload into this area.
    #[serde(default = "yes")]
    pub uploads: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BbsConfig {
    pub name: String,
    /// The sysop's name, as written into door drop files.
    #[serde(default = "default_sysop_name")]
    pub sysop: String,
}

fn default_sysop_name() -> String {
    "Sysop".into()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TelnetConfig {
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default = "default_telnet_listen")]
    pub listen: SocketAddr,
    /// Connections come through a TCP proxy that names the caller in a PROXY protocol
    /// (v1) header. `listen` must then be a loopback address.
    #[serde(default)]
    pub proxy_protocol: bool,
}

impl Default for TelnetConfig {
    fn default() -> TelnetConfig {
        TelnetConfig {
            enabled: true,
            listen: default_telnet_listen(),
            proxy_protocol: false,
        }
    }
}

fn default_telnet_listen() -> SocketAddr {
    SocketAddr::from(([0, 0, 0, 0], 2323))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshConfig {
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default = "default_ssh_listen")]
    pub listen: SocketAddr,
    /// As for telnet.
    #[serde(default)]
    pub proxy_protocol: bool,
    /// Host key file; relative paths are under `paths.data_dir`. Generated if missing.
    #[serde(default = "default_host_key")]
    pub host_key: PathBuf,
    /// RSA host key file, as `host_key`, for BBS terminals that don't know Ed25519
    /// (SyncTERM among them). Empty for none.
    #[serde(default = "default_rsa_host_key")]
    pub rsa_host_key: PathBuf,
    /// SSH user names that are let in without a password and get the BBS login prompt
    /// (for callers without an account yet). Compared case-insensitively.
    #[serde(default = "default_anonymous")]
    pub anonymous_users: Vec<String>,
}

impl Default for SshConfig {
    fn default() -> SshConfig {
        SshConfig {
            enabled: true,
            listen: default_ssh_listen(),
            proxy_protocol: false,
            host_key: default_host_key(),
            rsa_host_key: default_rsa_host_key(),
            anonymous_users: default_anonymous(),
        }
    }
}

fn default_ssh_listen() -> SocketAddr {
    SocketAddr::from(([0, 0, 0, 0], 2222))
}

fn default_host_key() -> PathBuf {
    PathBuf::from("ssh_host_ed25519_key")
}

fn default_rsa_host_key() -> PathBuf {
    PathBuf::from("ssh_host_rsa_key")
}

fn default_anonymous() -> Vec<String> {
    vec!["new".into(), "bbs".into(), "guest".into()]
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodesConfig {
    #[serde(default = "default_max_nodes")]
    pub max: u16,
}

impl Default for NodesConfig {
    fn default() -> NodesConfig {
        NodesConfig {
            max: default_max_nodes(),
        }
    }
}

fn default_max_nodes() -> u16 {
    4
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathsConfig {
    #[serde(default = "default_data_dir")]
    pub data_dir: PathBuf,
    #[serde(default = "default_assets_dir")]
    pub assets_dir: PathBuf,
    /// Optional strings file overriding entries of `assets/strings.toml`.
    #[serde(default)]
    pub strings: Option<PathBuf>,
    /// Unix socket for the sysop console (`lantern-sysop`). Relative paths are under
    /// `data_dir`.
    #[serde(default = "default_sysop_socket")]
    pub sysop_socket: PathBuf,
    /// Per-node scratch space (`node<N>/`: incoming uploads, door drop files). Relative
    /// paths are under `data_dir`. Emptied as each node is used.
    #[serde(default = "default_run_dir")]
    pub run_dir: PathBuf,
    /// One `<door>.toml` per door. Relative paths are under `data_dir`. A missing
    /// directory means no doors.
    #[serde(default = "default_doors_dir")]
    pub doors_dir: PathBuf,
}

fn default_doors_dir() -> PathBuf {
    PathBuf::from("/etc/lantern/doors")
}

fn default_run_dir() -> PathBuf {
    PathBuf::from("/run/lantern")
}

fn default_sysop_socket() -> PathBuf {
    PathBuf::from("/run/lantern/sysop.sock")
}

impl Default for PathsConfig {
    fn default() -> PathsConfig {
        PathsConfig {
            data_dir: default_data_dir(),
            assets_dir: default_assets_dir(),
            strings: None,
            sysop_socket: default_sysop_socket(),
            run_dir: default_run_dir(),
            doors_dir: default_doors_dir(),
        }
    }
}

fn default_data_dir() -> PathBuf {
    PathBuf::from("/var/lib/lantern")
}

fn default_assets_dir() -> PathBuf {
    PathBuf::from("/usr/share/lantern")
}

/// DOS doors (DOSEMU2).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DosConfig {
    /// The `dosemu` launcher; relative paths are under `paths.data_dir`.
    #[serde(default = "default_dosemu")]
    pub dosemu: PathBuf,
    /// How long DOSEMU gets to start and bring up COM1.
    #[serde(default = "default_port_wait")]
    pub port_wait_secs: u64,
}

impl Default for DosConfig {
    fn default() -> DosConfig {
        DosConfig {
            dosemu: default_dosemu(),
            port_wait_secs: default_port_wait(),
        }
    }
}

fn default_dosemu() -> PathBuf {
    PathBuf::from("/usr/bin/dosemu")
}

fn default_port_wait() -> u64 {
    30
}

/// File transfers (lrzsz).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransfersConfig {
    #[serde(default = "default_sz")]
    pub sz: PathBuf,
    #[serde(default = "default_rz")]
    pub rz: PathBuf,
    /// Largest single upload accepted, in kilobytes; bigger files are discarded.
    #[serde(default = "default_max_upload_k")]
    pub max_upload_k: u64,
    /// Most files one Download or Upload command may name.
    #[serde(default = "default_max_batch")]
    pub max_batch: usize,
    /// Abandon a transfer when nothing moves for this long.
    #[serde(default = "default_xfer_idle")]
    pub idle_timeout_secs: u64,
}

impl Default for TransfersConfig {
    fn default() -> TransfersConfig {
        TransfersConfig {
            sz: default_sz(),
            rz: default_rz(),
            max_upload_k: default_max_upload_k(),
            max_batch: default_max_batch(),
            idle_timeout_secs: default_xfer_idle(),
        }
    }
}

fn default_sz() -> PathBuf {
    PathBuf::from("/usr/bin/sz")
}

fn default_rz() -> PathBuf {
    PathBuf::from("/usr/bin/rz")
}

fn default_max_upload_k() -> u64 {
    100 * 1024
}

fn default_max_batch() -> usize {
    40
}

fn default_xfer_idle() -> u64 {
    60
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitsConfig {
    /// Disconnect a caller after this long without input.
    #[serde(default = "default_idle")]
    pub idle_timeout_secs: u64,
    /// Wrong passwords allowed before hanging up.
    #[serde(default = "default_attempts")]
    pub login_attempts: u32,
    /// Time allowed at the login prompt before a caller is logged in.
    #[serde(default = "default_login_limit")]
    pub login_time_limit_secs: u64,
    /// How long to wait for callers to be told about a shutdown.
    #[serde(default = "default_shutdown_grace")]
    pub shutdown_grace_secs: u64,
}

impl Default for LimitsConfig {
    fn default() -> LimitsConfig {
        LimitsConfig {
            idle_timeout_secs: default_idle(),
            login_attempts: default_attempts(),
            login_time_limit_secs: default_login_limit(),
            shutdown_grace_secs: default_shutdown_grace(),
        }
    }
}

fn default_idle() -> u64 {
    300
}

fn default_attempts() -> u32 {
    3
}

fn default_login_limit() -> u64 {
    600
}

fn default_shutdown_grace() -> u64 {
    5
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewUsersConfig {
    #[serde(default = "yes")]
    pub allow: bool,
    #[serde(default = "default_new_access")]
    pub bbs_access: u8,
    #[serde(default = "default_new_access")]
    pub files_access: u8,
    #[serde(default = "default_new_time")]
    pub time_limit_minutes: u32,
}

impl Default for NewUsersConfig {
    fn default() -> NewUsersConfig {
        NewUsersConfig {
            allow: true,
            bbs_access: default_new_access(),
            files_access: default_new_access(),
            time_limit_minutes: default_new_time(),
        }
    }
}

fn default_new_access() -> u8 {
    10
}

fn default_new_time() -> u32 {
    60
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuestConfig {
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default = "default_guest_name")]
    pub name: String,
    #[serde(default = "default_guest_time")]
    pub time_limit_minutes: u32,
}

impl Default for GuestConfig {
    fn default() -> GuestConfig {
        GuestConfig {
            enabled: true,
            name: default_guest_name(),
            time_limit_minutes: default_guest_time(),
        }
    }
}

fn default_guest_name() -> String {
    "GUEST".into()
}

fn default_guest_time() -> u32 {
    30
}

fn yes() -> bool {
    true
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("can't read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid config {path}: {source}")]
    Parse {
        path: PathBuf,
        source: Box<toml::de::Error>,
    },
    #[error("invalid config: {0}")]
    Invalid(String),
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.to_owned(),
            source,
        })?;
        let mut cfg = Config::parse(&text).map_err(|e| match e {
            ConfigError::Parse { source, .. } => ConfigError::Parse {
                path: path.to_owned(),
                source,
            },
            other => other,
        })?;
        cfg.absolutize_paths()?;
        Ok(cfg)
    }

    /// Make relative top-level paths (`./dev/data`) absolute against the current
    /// directory. Everything else resolves under them, and child processes such as
    /// DOSEMU run in other directories, so a relative base would point somewhere else.
    fn absolutize_paths(&mut self) -> Result<(), ConfigError> {
        for p in [&mut self.paths.data_dir, &mut self.paths.assets_dir] {
            if p.is_relative() {
                *p = std::path::absolute(&*p).map_err(|e| {
                    ConfigError::Invalid(format!("can't resolve path {}: {e}", p.display()))
                })?;
            }
        }
        Ok(())
    }

    pub fn parse(text: &str) -> Result<Config, ConfigError> {
        let cfg: Config = toml::from_str(text).map_err(|e| ConfigError::Parse {
            path: PathBuf::new(),
            source: Box::new(e),
        })?;
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<(), ConfigError> {
        if self.nodes.max == 0 {
            return Err(ConfigError::Invalid("nodes.max must be at least 1".into()));
        }
        if self.bbs.name.trim().is_empty() {
            return Err(ConfigError::Invalid("bbs.name must not be empty".into()));
        }
        if !self.telnet.enabled && !self.ssh.enabled {
            return Err(ConfigError::Invalid("enable telnet, ssh or both".into()));
        }
        // Whoever can connect can claim any address, so only take the proxy's word for it
        // where nobody outside this machine can reach us directly.
        for (name, listen, proxied) in [
            ("telnet", self.telnet.listen, self.telnet.proxy_protocol),
            ("ssh", self.ssh.listen, self.ssh.proxy_protocol),
        ] {
            if proxied && !listen.ip().is_loopback() {
                return Err(ConfigError::Invalid(format!(
                    "{name}.proxy_protocol needs {name}.listen on a loopback address \
                     such as 127.0.0.1, not {listen}"
                )));
            }
        }
        if self.message_areas.is_empty() {
            return Err(ConfigError::Invalid(
                "configure at least one [[message_area]]".into(),
            ));
        }
        let names = self
            .message_areas
            .iter()
            .map(|a| ("message_area", a.name.as_str()))
            .chain(
                self.file_areas
                    .iter()
                    .map(|a| ("file_area", a.name.as_str())),
            );
        for (kind, name) in names {
            let ok = !name.is_empty()
                && name.len() <= 12
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            if !ok {
                return Err(ConfigError::Invalid(format!(
                    "{kind} name {name:?}: use 1-12 letters, digits, - or _"
                )));
            }
            if name.eq_ignore_ascii_case("MAIL") {
                return Err(ConfigError::Invalid(
                    "MAIL is reserved for private mail".into(),
                ));
            }
        }
        for (i, a) in self.message_areas.iter().enumerate() {
            if self.message_areas[..i]
                .iter()
                .any(|b| b.name.eq_ignore_ascii_case(&a.name))
            {
                return Err(ConfigError::Invalid(format!(
                    "duplicate message_area {:?}",
                    a.name
                )));
            }
        }
        for (i, a) in self.file_areas.iter().enumerate() {
            if self.file_areas[..i]
                .iter()
                .any(|b| b.name.eq_ignore_ascii_case(&a.name))
            {
                return Err(ConfigError::Invalid(format!(
                    "duplicate file_area {:?}",
                    a.name
                )));
            }
        }
        if self.transfers.max_batch == 0 || self.transfers.max_upload_k == 0 {
            return Err(ConfigError::Invalid(
                "transfers.max_batch and transfers.max_upload_k must be at least 1".into(),
            ));
        }
        if self.messages.max_lines == 0 {
            return Err(ConfigError::Invalid(
                "messages.max_lines must be at least 1".into(),
            ));
        }
        Ok(())
    }

    pub fn database_path(&self) -> PathBuf {
        self.paths.data_dir.join("lantern.db")
    }

    /// Scratch directory for one node (uploads in progress, door drop files).
    pub fn node_dir(&self, node: u16) -> PathBuf {
        self.resolve(&self.paths.run_dir)
            .join(format!("node{node}"))
    }

    /// The configuration of a file area, by name.
    pub fn file_area(&self, name: &str) -> Option<&FileAreaConfig> {
        self.file_areas
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(name))
    }

    pub fn resolve(&self, path: &Path) -> PathBuf {
        if path.is_absolute() {
            path.to_owned()
        } else {
            self.paths.data_dir.join(path)
        }
    }

    pub fn host_key_path(&self) -> PathBuf {
        self.resolve(&self.ssh.host_key)
    }

    pub fn rsa_host_key_path(&self) -> Option<PathBuf> {
        let path = &self.ssh.rsa_host_key;
        (!path.as_os_str().is_empty()).then(|| self.resolve(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_config_gets_defaults() {
        let c = Config::parse("[bbs]\nname = \"Test BBS\"\n").unwrap();
        assert_eq!(c.telnet.listen.port(), 2323);
        assert_eq!(c.ssh.listen.port(), 2222);
        assert_eq!(c.nodes.max, 4);
        assert_eq!(c.paths.data_dir, PathBuf::from("/var/lib/lantern"));
        assert_eq!(
            c.host_key_path(),
            PathBuf::from("/var/lib/lantern/ssh_host_ed25519_key")
        );
        assert_eq!(
            c.rsa_host_key_path(),
            Some(PathBuf::from("/var/lib/lantern/ssh_host_rsa_key"))
        );
        let c = Config::parse("[bbs]\nname = \"x\"\n[ssh]\nrsa_host_key = \"\"\n").unwrap();
        assert_eq!(c.rsa_host_key_path(), None);
    }

    #[test]
    fn shipped_configs_parse() {
        let prod = Config::parse(include_str!("../../../packaging/lantern.toml")).unwrap();
        assert_eq!(
            prod.paths.sysop_socket,
            PathBuf::from("/run/lantern/sysop.sock")
        );
        assert_eq!(prod.file_areas.len(), 1);
        Config::parse(include_str!("../../../dev/lantern.toml")).unwrap();
    }

    #[test]
    fn bad_configs_are_rejected() {
        assert!(Config::parse("[bbs]\nname = \"x\"\n[nodes]\nmax = 0\n").is_err());
        assert!(Config::parse("[bbs]\nname = \"x\"\nbogus = 1\n").is_err());
        assert!(Config::parse(
            "[bbs]\nname = \"x\"\n[telnet]\nenabled=false\n[ssh]\nenabled=false\n"
        )
        .is_err());
    }

    #[test]
    fn proxy_protocol_needs_a_loopback_listener() {
        let with = |section: &str, listen: &str| {
            Config::parse(&format!(
                "[bbs]\nname = \"x\"\n[{section}]\nlisten = \"{listen}\"\nproxy_protocol = true\n"
            ))
        };
        for section in ["telnet", "ssh"] {
            assert!(with(section, "127.0.0.1:9000").is_ok());
            assert!(with(section, "[::1]:9000").is_ok());
            assert!(with(section, "0.0.0.0:9000").is_err());
        }
    }

    #[test]
    fn load_makes_relative_base_dirs_absolute() {
        // DOSEMU and setup programs run in other directories, so a relative
        // data_dir (as in dev/lantern.toml) must be resolved when the config loads.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lantern.toml");
        std::fs::write(
            &path,
            "[bbs]\nname = \"x\"\n[paths]\ndata_dir = \"./dev/data\"\nassets_dir = \"/srv/assets\"\n",
        )
        .unwrap();
        let c = Config::load(&path).unwrap();
        assert!(
            c.paths.data_dir.is_absolute(),
            "{}",
            c.paths.data_dir.display()
        );
        assert!(c.paths.data_dir.ends_with("dev/data"));
        assert_eq!(c.paths.assets_dir, PathBuf::from("/srv/assets"));
    }
}
