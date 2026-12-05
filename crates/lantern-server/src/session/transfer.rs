//! Download and Upload: protocol choice, naming files, running lrzsz over the session,
//! and filing what arrives.

use std::path::{Path, PathBuf};
use std::time::Duration;

use lantern_core::{size_k, FileArea, FileEntry, NodeActivity};
use lantern_term::widgets::{self, BarOpts};
use lantern_term::TermError;
use lantern_xfer::{End, Job, Limits, Programs, Protocol, Report};

use super::files::{self, current_area};
use super::messages::user;
use super::ui::{self, item};
use super::{Caller, Flow, FlowResult};

/// After a transfer, wait for the caller to go quiet this long before reading keys.
const SETTLE_QUIET: Duration = Duration::from_millis(700);
const SETTLE_MAX: Duration = Duration::from_secs(5);
/// Allowance for protocol framing on top of the upload size limit.
const UPLOAD_OVERHEAD: u64 = 2;

fn programs(c: &Caller) -> Programs {
    Programs {
        sz: c.app.config.transfers.sz.clone(),
        rz: c.app.config.transfers.rz.clone(),
    }
}

fn protocol_name(c: &Caller, p: Protocol) -> String {
    let key = match p {
        Protocol::Xmodem => "xfer.xmodem",
        Protocol::XmodemCrc => "xfer.xmodem_crc",
        Protocol::Xmodem1k => "xfer.xmodem_1k",
        Protocol::Zmodem => "xfer.zmodem",
    };
    c.s(key)
}

/// The XProto command: pick the protocol for the rest of the call.
pub async fn choose_protocol_command(c: &mut Caller) -> FlowResult<()> {
    c.term.newline();
    if let Some(p) = ask_protocol(c).await? {
        c.protocol = Some(p);
    }
    Ok(())
}

/// The protocol for this transfer: the one picked earlier this call, else ask.
async fn protocol(c: &mut Caller) -> FlowResult<Option<Protocol>> {
    if let Some(p) = c.protocol {
        return Ok(Some(p));
    }
    let p = ask_protocol(c).await?;
    c.protocol = p;
    Ok(p)
}

/// Two-column protocol list, then one key. ENTER or ESC gives up.
async fn ask_protocol(c: &mut Caller) -> FlowResult<Option<Protocol>> {
    let theme = c.app.theme.clone();
    let title = c.s("xfer.protocol_title");
    c.sayln(&title);
    c.term.newline();
    let all = Protocol::ALL;
    for row in all.chunks(2) {
        let mut col = 0;
        for (i, p) in row.iter().enumerate() {
            if i == 1 {
                c.term
                    .put(theme.normal, &" ".repeat(28usize.saturating_sub(col)));
            }
            let name = protocol_name(c, *p);
            // The current choice stands out (XMODEM until one is picked).
            let attr = if *p == c.protocol.unwrap_or(Protocol::Xmodem) {
                theme.highlight
            } else {
                theme.normal
            };
            c.term.put(theme.normal, &format!(" {}. ", p.key()));
            c.term.put(attr, &name);
            col = 4 + name.chars().count();
        }
        c.term.newline();
    }
    c.term.newline();
    let prompt = c.s("xfer.protocol_prompt");
    loop {
        c.say(&prompt);
        let key = c.term.read_key().await?;
        let ch = match key {
            lantern_term::Key::Char(ch) => ch,
            _ => {
                c.term.newline();
                return Ok(None);
            }
        };
        if let Some(p) = Protocol::from_key(ch) {
            c.term.put(theme.command, &p.key().to_string());
            c.term.newline();
            return Ok(Some(p));
        }
        c.term.newline();
        let msg = c.s("xfer.protocol_bad");
        c.sayln(&msg);
    }
}

/// Limits and a cancel signal for a transfer, and mark the node as transferring.
fn begin_transfer(
    c: &mut Caller,
) -> (
    Limits,
    impl std::future::Future<Output = ()> + Send + 'static,
) {
    c.set_activity(NodeActivity::Transferring);
    let limits = Limits {
        wall: c.time_left().max(Duration::from_secs(60)),
        idle: Duration::from_secs(c.app.config.transfers.idle_timeout_secs),
        max_input: None,
    };
    let mut interrupts = c.term.interrupt_watch();
    let cancel = async move {
        if interrupts.wait_for(|i| i.is_some()).await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    (limits, cancel)
}

/// Log the transfer and take the session back. Ends the call (as an error) if the
/// caller hung up or the server interrupted it.
async fn finish_transfer(
    c: &mut Caller,
    label: &str,
    result: Result<Report, lantern_xfer::XferError>,
) -> FlowResult<Option<Report>> {
    c.set_activity(NodeActivity::MainMenu);
    let report = match result {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(node = %c.lease.number(), error = %e, "{label} failed to start");
            c.term.end_raw(SETTLE_QUIET, SETTLE_MAX).await;
            let msg = c.s("xfer.error");
            c.sayln(&msg);
            return Ok(None);
        }
    };
    tracing::info!(
        node = %c.lease.number(),
        user = c.user.as_ref().map(|u| u.name.as_str()),
        end = ?report.end,
        bytes_in = report.bytes_in,
        bytes_out = report.bytes_out,
        secs = report.elapsed.as_secs(),
        "{label}"
    );
    match report.end {
        End::Disconnected => return Err(Flow::Term(TermError::Disconnected)),
        End::Cancelled => {
            let interrupt = c.term.interrupt_watch().borrow().clone();
            if let Some(i) = interrupt {
                return Err(Flow::Term(TermError::Interrupted(i)));
            }
        }
        _ => {}
    }
    c.term.end_raw(SETTLE_QUIET, SETTLE_MAX).await;
    c.term.newline();
    Ok(Some(report))
}

// ---- download -------------------------------------------------------------------------

/// `*` and `?` wildcards, case-insensitive.
fn wildcard_match(pattern: &str, name: &str) -> bool {
    fn go(p: &[char], n: &[char]) -> bool {
        match (p.first(), n.first()) {
            (None, None) => true,
            (Some('*'), _) => go(&p[1..], n) || (!n.is_empty() && go(p, &n[1..])),
            (Some('?'), Some(_)) => go(&p[1..], &n[1..]),
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b) && go(&p[1..], &n[1..]),
            _ => false,
        }
    }
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    go(&p, &n)
}

fn same_file(a: &FileEntry, b: &FileEntry) -> bool {
    a.area == b.area && a.filename.eq_ignore_ascii_case(&b.filename)
}

fn total_k(files: &[FileEntry]) -> u64 {
    files.iter().map(|f| size_k(f.size)).sum()
}

fn show_entry(c: &mut Caller, f: &FileEntry) {
    let line = c.f(
        "xfer.name_added",
        &[("name", &f.filename), ("desc", &f.description)],
    );
    c.sayln(&line);
}

/// Let the caller name files (adding to `list`) until ENTER on an empty line.
async fn name_files(c: &mut Caller, area: &FileArea, list: &mut Vec<FileEntry>) -> FlowResult<()> {
    let max = c.app.config.transfers.max_batch;
    let line = c.f("xfer.name_intro", &[("max", &max.to_string())]);
    c.sayln(&line);
    let line = c.s("xfer.name_help");
    c.sayln(&line);
    c.term.newline();
    for f in list.clone() {
        let k = format!("{:>5}", total_k(list));
        let prompt = c.f("xfer.name_prompt", &[("k", &k)]);
        c.say(&prompt);
        show_entry(c, &f);
    }
    loop {
        if list.len() >= max {
            let msg = c.f("xfer.name_full", &[("max", &max.to_string())]);
            c.sayln(&msg);
            return Ok(());
        }
        let k = format!("{:>5}", total_k(list));
        let prompt = c.f("xfer.name_prompt", &[("k", &k)]);
        let name = ui::ask(c, &prompt, 40).await?;
        if name.is_empty() {
            return Ok(());
        }
        if name.eq_ignore_ascii_case("F") {
            files::list(c).await?;
            // Anything tagged from the listing joins the download.
            for t in c.tagged.clone() {
                if !list.iter().any(|f| same_file(f, &t)) && list.len() < max {
                    list.push(t);
                }
            }
            c.term.newline();
            continue;
        }
        let matches: Vec<FileEntry> = c
            .app
            .store
            .files(area.id, "")
            .await?
            .into_iter()
            .filter(|f| wildcard_match(&name, &f.filename))
            .collect();
        if matches.is_empty() {
            let msg = c.f("xfer.name_missing", &[("name", &name)]);
            c.sayln(&msg);
            continue;
        }
        for f in matches {
            if list.len() >= max {
                break;
            }
            if !list.iter().any(|l| same_file(l, &f)) {
                show_entry(c, &f);
                list.push(f);
            }
        }
    }
}

/// The Download command.
pub async fn download(c: &mut Caller) -> FlowResult<()> {
    let Some(area) = current_area(c).await? else {
        return Ok(());
    };
    let theme = c.app.theme.clone();
    let mut list: Vec<FileEntry> = Vec::new();
    let mut ask_names = true;
    if !c.tagged.is_empty() {
        let prompt = c.f("xfer.use_tagged", &[("count", &c.tagged.len().to_string())]);
        let items = vec![
            item(c, "xfer.use_tagged_yes", "xfer.use_tagged_yes_desc"),
            item(c, "xfer.use_tagged_no", "xfer.use_tagged_no_desc"),
            item(c, "xfer.use_tagged_edit", "xfer.use_tagged_edit_desc"),
        ];
        let opts = BarOpts {
            prompt: &prompt,
            prompt_attr: theme.normal,
            show_desc: false,
        };
        let choice = widgets::lightbar(&mut c.term, &theme, &items, 0, &opts).await?;
        c.term.newline();
        match choice {
            Some(0) => {
                list = c.tagged.clone();
                ask_names = false;
            }
            Some(1) => c.tagged.clear(),
            Some(2) => list = c.tagged.clone(),
            _ => return Ok(()),
        }
    }
    if ask_names {
        name_files(c, &area, &mut list).await?;
    }
    if list.is_empty() {
        let msg = c.s("xfer.nothing");
        c.sayln(&msg);
        return Ok(());
    }
    let Some(protocol) = protocol(c).await? else {
        return Ok(());
    };
    if !protocol.batch() && list.len() > 1 {
        let msg = c.s("xfer.single_only");
        c.sayln(&msg);
        list.truncate(1);
    }

    // Where each file lives; drop anything that has gone from the disk.
    let access = user(c)?.access.files;
    let areas: Vec<FileArea> = c
        .app
        .store
        .file_areas(access)
        .await?
        .into_iter()
        .map(|s| s.area)
        .collect();
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut sending: Vec<FileEntry> = Vec::new();
    for f in list {
        let path = areas
            .iter()
            .find(|a| a.id == f.area)
            .map(|a| Path::new(&a.path).join(&f.filename));
        match path {
            Some(p) if p.is_file() => {
                paths.push(p);
                sending.push(f);
            }
            _ => {
                let msg = c.f("xfer.missing_on_disk", &[("name", &f.filename)]);
                c.sayln(&msg);
            }
        }
    }
    if sending.is_empty() {
        return Ok(());
    }

    let name = protocol_name(c, protocol);
    let line = c.f(
        "xfer.ready_send",
        &[
            ("count", &sending.len().to_string()),
            ("k", &total_k(&sending).to_string()),
            ("protocol", &name),
        ],
    );
    c.sayln(&line);
    let line = c.s("xfer.start_download");
    c.sayln(&line);
    let programs = programs(c);
    let (limits, cancel) = begin_transfer(c);
    let result = match c.term.begin_raw().await {
        Ok((r, w)) => {
            let job = Job {
                programs: &programs,
                protocol,
                limits: &limits,
            };
            lantern_xfer::send(job, &paths, r, w, cancel).await
        }
        Err(e) => return Err(e.into()),
    };
    let Some(report) = finish_transfer(c, "download", result).await? else {
        return Ok(());
    };

    if report.end.success() {
        for f in &sending {
            c.app.store.count_download(f.area, &f.filename).await?;
        }
        c.tagged
            .retain(|t| !sending.iter().any(|s| same_file(s, t)));
        let msg = c.s("xfer.download_done");
        c.sayln(&msg);
    } else {
        let msg = c.s("xfer.download_failed");
        c.sayln(&msg);
    }
    Ok(())
}

// ---- upload ---------------------------------------------------------------------------

/// A name we will store: plain characters, no leading dot, not the description file.
pub fn valid_upload_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && !name.eq_ignore_ascii_case("FILES.BBS")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Says why a name can't be uploaded, or `None` if it's fine.
async fn upload_name_problem(c: &mut Caller, name: &str) -> FlowResult<Option<String>> {
    if !valid_upload_name(name) {
        return Ok(Some(c.s("xfer.upload_bad_name")));
    }
    if let Some(area) = c.app.store.file_area_holding(name).await? {
        return Ok(Some(
            c.f("xfer.upload_duplicate", &[("name", name), ("area", &area)]),
        ));
    }
    Ok(None)
}

/// Empty a node's incoming directory (and create it).
async fn fresh_dir(dir: &Path) -> std::io::Result<()> {
    match tokio::fs::remove_dir_all(dir).await {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    tokio::fs::create_dir_all(dir).await
}

/// Move a file into an area without replacing anything already there. Works across
/// filesystems (`/run` is usually tmpfs).
async fn file_into_area(src: &Path, dest: &Path) -> std::io::Result<()> {
    let src = src.to_owned();
    let dest = dest.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut from = std::fs::File::open(&src)?;
        let mut to = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest)?;
        let copied = std::io::copy(&mut from, &mut to).and_then(|_| to.sync_all());
        if let Err(e) = copied {
            let _ = std::fs::remove_file(&dest);
            return Err(e);
        }
        std::fs::remove_file(&src)
    })
    .await
    .map_err(std::io::Error::other)?
}

/// The Upload command.
pub async fn upload(c: &mut Caller) -> FlowResult<()> {
    let Some(area) = current_area(c).await? else {
        return Ok(());
    };
    let allowed = c
        .app
        .config
        .file_area(&area.name)
        .is_some_and(|a| a.uploads);
    if !allowed {
        let msg = c.s("xfer.no_uploads_here");
        c.sayln(&msg);
        return Ok(());
    }
    let Some(protocol) = protocol(c).await? else {
        return Ok(());
    };
    let max = c.app.config.transfers.max_batch;

    // Names and descriptions up front: required for XMODEM, optional for ZMODEM.
    let mut planned: Vec<(String, String)> = Vec::new();
    let mut named = 0usize;
    if protocol.batch() {
        let line = c.s("xfer.upload_batch_intro");
        c.sayln(&line);
    } else {
        let line = c.s("xfer.upload_single_intro");
        c.sayln(&line);
    }
    c.term.newline();
    while planned.len() < if protocol.batch() { max } else { 1 } {
        let prompt = c.s("xfer.upload_name_prompt");
        let name = ui::ask(c, &prompt, 64).await?;
        if name.is_empty() {
            break;
        }
        named += 1;
        if let Some(problem) = upload_name_problem(c, &name).await? {
            c.sayln(&problem);
            if !protocol.batch() {
                return Ok(());
            }
            continue;
        }
        if planned.iter().any(|(n, _)| n.eq_ignore_ascii_case(&name)) {
            continue;
        }
        let prompt = c.s("xfer.upload_desc_prompt");
        let desc = ui::ask(c, &prompt, 45).await?;
        planned.push((name, desc));
    }
    if planned.is_empty() && (named > 0 || !protocol.batch()) {
        if named > 0 {
            let msg = c.s("xfer.all_duplicates");
            c.sayln(&msg);
        }
        return Ok(());
    }

    let dir = c.app.config.node_dir(c.lease.number().0).join("upload");
    if let Err(e) = fresh_dir(&dir).await {
        tracing::error!(dir = %dir.display(), error = %e, "can't prepare upload directory");
        let msg = c.s("xfer.error");
        c.sayln(&msg);
        return Ok(());
    }

    let name = protocol_name(c, protocol);
    let line = c.f("xfer.ready_receive", &[("protocol", &name)]);
    c.sayln(&line);
    let line = c.s("xfer.start_upload");
    c.sayln(&line);
    let programs = programs(c);
    let max_k = c.app.config.transfers.max_upload_k;
    let expected = if protocol.batch() { max } else { 1 } as u64;
    let single_name = planned.first().map(|(n, _)| n.clone());
    let (mut limits, cancel) = begin_transfer(c);
    limits.max_input = Some(max_k * 1024 * expected * UPLOAD_OVERHEAD);
    let mut received: Vec<PathBuf> = Vec::new();
    let result = match c.term.begin_raw().await {
        Ok((r, w)) => lantern_xfer::receive(
            Job {
                programs: &programs,
                protocol,
                limits: &limits,
            },
            &dir,
            single_name.as_deref(),
            r,
            w,
            cancel,
        )
        .await
        .map(|(report, files)| {
            received = files;
            report
        }),
        Err(e) => return Err(e.into()),
    };
    let Some(report) = finish_transfer(c, "upload", result).await? else {
        let _ = fresh_dir(&dir).await;
        return Ok(());
    };

    if !report.end.success() {
        // A partial file can't be told from a whole one; keep nothing.
        let _ = fresh_dir(&dir).await;
        let msg = c.s("xfer.upload_failed");
        c.sayln(&msg);
        return Ok(());
    }
    if received.is_empty() {
        let msg = c.s("xfer.upload_nothing");
        c.sayln(&msg);
        return Ok(());
    }

    let uploader = user(c)?.name;
    let mut added = 0usize;
    for path in received {
        let Some(fname) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
            let _ = tokio::fs::remove_file(&path).await;
            continue;
        };
        let size = tokio::fs::metadata(&path)
            .await
            .map(|m| m.len())
            .unwrap_or(0);
        if let Some(problem) = upload_name_problem(c, &fname).await? {
            c.sayln(&problem);
            let _ = tokio::fs::remove_file(&path).await;
            continue;
        }
        if size_k(size) > max_k {
            let msg = c.f(
                "xfer.upload_too_big",
                &[("name", &fname), ("max", &max_k.to_string())],
            );
            c.sayln(&msg);
            let _ = tokio::fs::remove_file(&path).await;
            continue;
        }
        let line = c.f(
            "xfer.upload_received",
            &[("name", &fname), ("k", &size_k(size).to_string())],
        );
        c.sayln(&line);
        let mut desc = planned
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(&fname))
            .map(|(_, d)| d.clone())
            .unwrap_or_default();
        if desc.is_empty() {
            let prompt = c.f("xfer.describe_prompt", &[("name", &fname)]);
            desc = ui::ask(c, &prompt, 45).await?;
        }
        if desc.is_empty() {
            desc = c.s("xfer.no_description");
        }
        let dest = Path::new(&area.path).join(&fname);
        if let Err(e) = file_into_area(&path, &dest).await {
            tracing::error!(file = %dest.display(), error = %e, "couldn't file an upload");
            let msg = c.s("xfer.error");
            c.sayln(&msg);
            let _ = tokio::fs::remove_file(&path).await;
            continue;
        }
        c.app
            .store
            .add_upload(area.id, &fname, size, &desc, &uploader)
            .await?;
        tracing::info!(node = %c.lease.number(), user = %uploader, area = %area.name, file = %fname, size, "upload filed");
        added += 1;
    }
    let _ = fresh_dir(&dir).await;
    let msg = c.f("xfer.upload_done", &[("count", &added.to_string())]);
    c.sayln(&msg);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards() {
        assert!(wildcard_match("*.zip", "GAME.ZIP"));
        assert!(wildcard_match("g?me.*", "GAME.ZIP"));
        assert!(wildcard_match("README.TXT", "readme.txt"));
        assert!(!wildcard_match("*.zip", "GAME.ARJ"));
        assert!(wildcard_match("*", "x"));
    }

    #[test]
    fn upload_names() {
        assert!(valid_upload_name("GAME-2.ZIP"));
        assert!(!valid_upload_name(".hidden"));
        assert!(!valid_upload_name("../etc"));
        assert!(!valid_upload_name("a b"));
        assert!(!valid_upload_name("files.bbs"));
        assert!(!valid_upload_name(""));
    }
}
