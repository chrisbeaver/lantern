//! File libraries: area list/jump, file listing with tagging, search. Transfers are
//! stubbed until Phase 4.

use lantern_core::{size_k, FileArea, FileEntry};

use super::messages::user;
use super::ui::{self, More, Pager};
use super::{Caller, FlowResult};

/// The current file area, choosing the first available one if none is set.
pub async fn current_area(c: &mut Caller) -> FlowResult<Option<FileArea>> {
    if let Some(a) = &c.file_area {
        return Ok(Some(a.clone()));
    }
    let access = user(c)?.access.files;
    let first = c
        .app
        .store
        .file_areas(access)
        .await?
        .into_iter()
        .next()
        .map(|s| s.area);
    c.file_area = first.clone();
    Ok(first)
}

pub fn area_name(c: &Caller, fallback: &str) -> String {
    c.file_area
        .as_ref()
        .map(|a| a.name.clone())
        .unwrap_or_else(|| fallback.to_owned())
}

/// Shown on entering the file libraries.
pub async fn enter(c: &mut Caller) -> FlowResult<bool> {
    let Some(area) = current_area(c).await? else {
        let msg = c.s("files.none");
        c.term.newline();
        c.sayln(&msg);
        return Ok(false);
    };
    let title = c.f("files.title", &[("bbs", &c.app.config.bbs.name)]);
    c.header(&title, &area.name);
    c.term.newline();
    show_area_info(c, &area).await?;
    Ok(true)
}

async fn show_area_info(c: &mut Caller, area: &FileArea) -> FlowResult<()> {
    if let Err(e) = c.app.rescan_files(area).await {
        tracing::warn!(error = %e, area = %area.name, "file rescan failed");
    }
    let count = c.app.store.files(area.id, "").await?.len();
    c.term.newline();
    let line = c.f("files.active", &[("desc", &area.description)]);
    c.sayln(&line);
    let line = c.f("files.count", &[("count", &count.to_string())]);
    c.sayln(&line);
    Ok(())
}

fn tagged_k(c: &Caller) -> u64 {
    c.tagged.iter().map(|f| size_k(f.size)).sum()
}

fn header_bar(c: &mut Caller) {
    let k = tagged_k(c).to_string();
    let text = c.f("files.header", &[("tagged", &k)]);
    ui::inverse_bar(c, &text, true);
}

fn file_line(c: &mut Caller, letter: char, f: &FileEntry) {
    let theme = c.app.theme.clone();
    let date = c.fmt_time(f.added_at, "format.short_date");
    c.term.put(theme.normal, " ");
    c.term.put(theme.command, &format!("{letter} "));
    c.term.put(theme.heading, &ui::fit(&f.filename, 16));
    c.term
        .put(theme.alternate, &format!("{:>5}k", size_k(f.size)));
    c.term
        .put(theme.normal, &format!(" {:>3} {date} ", f.downloads));
    let room = 80usize.saturating_sub(41);
    c.term.put(
        theme.command,
        &f.description.chars().take(room).collect::<String>(),
    );
    c.term.newline();
}

/// List files a page at a time; letters A, B, C… on each page are tag handles.
async fn show_files(
    c: &mut Caller,
    files: &[FileEntry],
    search_area: Option<&str>,
) -> FlowResult<()> {
    let theme = c.app.theme.clone();
    c.term.clear_screen();
    let area = area_name(c, "");
    let width = usize::from(c.term.info().width.clamp(40, 80));
    c.term.put(theme.normal, &" ".repeat(width - area.len()));
    c.term.put(theme.alternate, &area);
    c.term.newline();
    header_bar(c);
    if let Some(a) = search_area {
        let line = c.f("files.searching", &[("area", a)]);
        c.sayln(&line);
    }
    if files.is_empty() {
        let msg = c.s("files.empty");
        c.sayln(&msg);
        return Ok(());
    }
    let mut pager = Pager::new(c, 3, true);
    let mut page: Vec<&FileEntry> = Vec::new();
    for f in files {
        loop {
            match pager.line(c).await? {
                More::Continue => break,
                More::Stop => return Ok(()),
                More::Tag => tag(c, &page).await?,
            }
        }
        if pager.take_new_page() {
            page.clear();
        }
        let letter = (b'A' + (page.len() % 26) as u8) as char;
        page.push(f);
        file_line(c, letter, f);
    }
    // End of the listing: the More prompt still offers tagging.
    loop {
        match pager.prompt(c).await? {
            More::Tag => tag(c, &page).await?,
            _ => return Ok(()),
        }
    }
}

async fn tag(c: &mut Caller, page: &[&FileEntry]) -> FlowResult<()> {
    let prompt = c.s("files.tag_prompt");
    let letters = ui::ask(c, &prompt, 26).await?;
    for ch in letters.chars().filter(|c| c.is_ascii_alphabetic()) {
        let i = (ch.to_ascii_uppercase() as u8 - b'A') as usize;
        if let Some(f) = page.get(i) {
            if !c
                .tagged
                .iter()
                .any(|t| t.area == f.area && t.filename == f.filename)
            {
                c.tagged.push((*f).clone());
            }
        }
    }
    Ok(())
}

/// The Files command.
pub async fn list(c: &mut Caller) -> FlowResult<()> {
    let Some(area) = current_area(c).await? else {
        return Ok(());
    };
    c.term.newline();
    let prompt = c.s("files.list_prompt");
    let from = ui::ask_below(c, &prompt, 12).await?;
    let files = c.app.store.files(area.id, &from).await?;
    show_files(c, &files, None).await
}

/// Zippy search.
pub async fn search(c: &mut Caller) -> FlowResult<()> {
    let theme = c.app.theme.clone();
    let Some(area) = current_area(c).await? else {
        return Ok(());
    };
    c.term.newline();
    let prompt = c.s("files.search_prompt");
    let text = ui::ask_below(c, &prompt, 30).await?;
    if text.is_empty() {
        return Ok(());
    }
    let prompt = c.s("files.search_all");
    let all = ui::yes_no(c, &prompt, theme.prompt, true).await?;
    let areas: Vec<FileArea> = if all {
        let access = user(c)?.access.files;
        c.app
            .store
            .file_areas(access)
            .await?
            .into_iter()
            .map(|s| s.area)
            .collect()
    } else {
        vec![area.clone()]
    };
    let ids: Vec<_> = areas.iter().map(|a| a.id).collect();
    let found = c.app.store.search_files(&ids, &text).await?;
    let label = if all {
        areas
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        area.name
    };
    show_files(c, &found, Some(&label)).await
}

async fn print_area_table(c: &mut Caller) -> FlowResult<()> {
    let theme = c.app.theme.clone();
    let access = user(c)?.access.files;
    let areas = c.app.store.file_areas(access).await?;
    let header = c.s("files.area_header");
    ui::inverse_bar(c, &header, false);
    for s in &areas {
        c.term.put(theme.normal, &ui::fit(&s.area.name, 10));
        c.term
            .put(theme.command, &ui::dotted(&s.area.description, 41));
        c.term.put(theme.normal, &format!("{:>6}", s.count));
        c.term.newline();
    }
    Ok(())
}

pub async fn areas(c: &mut Caller) -> FlowResult<()> {
    let title = c.s("files.area_title");
    let area = area_name(c, "");
    c.header(&title, &area);
    c.term.newline();
    print_area_table(c).await?;
    c.term.newline();
    jump(c).await
}

pub async fn jump(c: &mut Caller) -> FlowResult<()> {
    loop {
        let prompt = c.s("files.area_prompt");
        let name = ui::ask(c, &prompt, 12).await?;
        if name.is_empty() {
            return Ok(());
        }
        if name == "?" {
            c.term.newline();
            print_area_table(c).await?;
            c.term.newline();
            continue;
        }
        let access = user(c)?.access.files;
        match c.app.store.file_area(&name).await? {
            Some(a) if a.access <= access => {
                show_area_info(c, &a).await?;
                c.file_area = Some(a);
                return Ok(());
            }
            _ => {
                let msg = c.s("files.area_not_found");
                c.sayln(&msg);
            }
        }
    }
}

pub fn transfers_later(c: &mut Caller) {
    let msg = c.s("files.transfers_later");
    c.sayln(&msg);
}
