//! File transfers for Lantern BBS.
//!
//! The protocols are run by `lrzsz` (`sz`/`rz`) as child processes, bridged to the
//! caller's session by [`bridge`]. The session must be 8-bit clean (telnet BINARY, or
//! SSH); nothing here knows which transport is in use.

pub mod bridge;

use std::future::Future;
use std::path::{Path, PathBuf};

pub use bridge::{End, Limits, Report};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::process::Command;

/// Bytes that make a terminal program abandon a ZMODEM/XMODEM transfer: eight CANs, then
/// eight backspaces to erase them if it was just showing text.
pub const CANCEL_SEQUENCE: &[u8] =
    b"\x18\x18\x18\x18\x18\x18\x18\x18\x08\x08\x08\x08\x08\x08\x08\x08";

#[derive(Debug, thiserror::Error)]
pub enum XferError {
    #[error("couldn't start {program}: {source}")]
    Spawn {
        program: String,
        source: std::io::Error,
    },
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// A transfer protocol, as offered on the protocol menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Xmodem,
    XmodemCrc,
    Xmodem1k,
    Zmodem,
}

impl Protocol {
    /// In menu order.
    pub const ALL: [Protocol; 4] = [
        Protocol::Xmodem,
        Protocol::Xmodem1k,
        Protocol::XmodemCrc,
        Protocol::Zmodem,
    ];

    /// The menu hotkey.
    pub fn key(self) -> char {
        match self {
            Protocol::Xmodem => 'X',
            Protocol::XmodemCrc => 'C',
            Protocol::Xmodem1k => '1',
            Protocol::Zmodem => 'Z',
        }
    }

    pub fn from_key(key: char) -> Option<Protocol> {
        Protocol::ALL
            .into_iter()
            .find(|p| p.key() == key.to_ascii_uppercase())
    }

    /// Stable identifier (for config and logs).
    pub fn id(self) -> &'static str {
        match self {
            Protocol::Xmodem => "xmodem",
            Protocol::XmodemCrc => "xmodem-crc",
            Protocol::Xmodem1k => "xmodem-1k",
            Protocol::Zmodem => "zmodem",
        }
    }

    /// Whether several files can go in one transfer, with names carried by the protocol.
    pub fn batch(self) -> bool {
        self == Protocol::Zmodem
    }
}

/// Where the lrzsz programs are.
#[derive(Debug, Clone)]
pub struct Programs {
    pub sz: PathBuf,
    pub rz: PathBuf,
}

impl Default for Programs {
    fn default() -> Programs {
        Programs {
            sz: PathBuf::from("/usr/bin/sz"),
            rz: PathBuf::from("/usr/bin/rz"),
        }
    }
}

/// The command line that sends `files` (only the first, for non-batch protocols).
pub fn send_command(programs: &Programs, protocol: Protocol, files: &[PathBuf]) -> Command {
    let mut cmd = Command::new(&programs.sz);
    cmd.arg("--binary").arg("--quiet");
    match protocol {
        // XMODEM and XMODEM/CRC differ only in what the receiver asks for.
        Protocol::Xmodem | Protocol::XmodemCrc => {
            cmd.arg("--xmodem");
        }
        Protocol::Xmodem1k => {
            cmd.arg("--xmodem").arg("--1k");
        }
        Protocol::Zmodem => {
            cmd.arg("--zmodem");
        }
    }
    cmd.arg("--");
    if protocol.batch() {
        cmd.args(files);
    } else {
        cmd.args(files.iter().take(1));
    }
    cmd
}

/// The command line that receives into the current directory. Non-batch protocols need
/// the name to save under.
pub fn receive_command(programs: &Programs, protocol: Protocol, filename: Option<&str>) -> Command {
    let mut cmd = Command::new(&programs.rz);
    // Restricted: no paths, no overwriting, nothing outside the directory.
    cmd.arg("--binary").arg("--quiet").arg("--restricted");
    match protocol {
        Protocol::Xmodem => {
            cmd.arg("--xmodem");
        }
        Protocol::XmodemCrc | Protocol::Xmodem1k => {
            cmd.arg("--xmodem").arg("--with-crc");
        }
        Protocol::Zmodem => {
            cmd.arg("--zmodem").arg("--protect");
        }
    }
    if !protocol.batch() {
        if let Some(name) = filename {
            cmd.arg("--").arg(name);
        }
    }
    cmd
}

/// What to run a transfer with.
#[derive(Debug, Clone, Copy)]
pub struct Job<'a> {
    pub programs: &'a Programs,
    pub protocol: Protocol,
    pub limits: &'a Limits,
}

/// Send `files` to the caller.
pub async fn send<R, W, C>(
    job: Job<'_>,
    files: &[PathBuf],
    reader: &mut R,
    writer: &mut W,
    cancel: C,
) -> Result<Report, XferError>
where
    R: AsyncRead + Unpin + ?Sized,
    W: AsyncWrite + Unpin + ?Sized,
    C: Future<Output = ()>,
{
    let cmd = send_command(job.programs, job.protocol, files);
    run(cmd, &job.programs.sz, reader, writer, job.limits, cancel).await
}

/// Receive files from the caller into `dir`, which should be empty. Returns the report
/// and the regular files found in `dir` afterwards (a failed transfer may leave a
/// partial file; callers decide what to keep).
pub async fn receive<R, W, C>(
    job: Job<'_>,
    dir: &Path,
    filename: Option<&str>,
    reader: &mut R,
    writer: &mut W,
    cancel: C,
) -> Result<(Report, Vec<PathBuf>), XferError>
where
    R: AsyncRead + Unpin + ?Sized,
    W: AsyncWrite + Unpin + ?Sized,
    C: Future<Output = ()>,
{
    let mut cmd = receive_command(job.programs, job.protocol, filename);
    cmd.current_dir(dir);
    let report = run(cmd, &job.programs.rz, reader, writer, job.limits, cancel).await?;
    let mut files = Vec::new();
    let mut entries = tokio::fs::read_dir(dir).await?;
    while let Some(e) = entries.next_entry().await? {
        if e.file_type().await?.is_file() {
            files.push(e.path());
        }
    }
    files.sort();
    Ok((report, files))
}

async fn run<R, W, C>(
    cmd: Command,
    program: &Path,
    reader: &mut R,
    writer: &mut W,
    limits: &Limits,
    cancel: C,
) -> Result<Report, XferError>
where
    R: AsyncRead + Unpin + ?Sized,
    W: AsyncWrite + Unpin + ?Sized,
    C: Future<Output = ()>,
{
    let label = program.display().to_string();
    let report = bridge::run(cmd, &label, reader, writer, limits, cancel)
        .await
        .map_err(|source| XferError::Spawn {
            program: label.clone(),
            source,
        })?;
    if !matches!(report.end, End::Exited(_) | End::Disconnected) {
        // We killed it mid-transfer: get the caller's terminal out of transfer mode.
        use tokio::io::AsyncWriteExt;
        let _ = writer.write_all(CANCEL_SEQUENCE).await;
        let _ = writer.flush().await;
    }
    Ok(report)
}
