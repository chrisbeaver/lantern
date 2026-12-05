//! Drop files: what a door reads to learn who is calling and how long they have.
//!
//! Formats follow the de-facto standards (DOOR.SYS 52-line GAP format, DORINFOx.DEF,
//! WWIV CHAIN.TXT, the Solar Realm games' DOORFILE.SR). Text is CP437 with CRLF line ends. Passwords are never written: the
//! board doesn't have them (only hashes), and doors don't need them.

use chrono::{DateTime, Local};
use serde::Deserialize;

/// Which drop file a door wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DropFile {
    #[serde(rename = "door.sys")]
    DoorSys,
    #[serde(rename = "dorinfo")]
    Dorinfo,
    #[serde(rename = "chain.txt")]
    ChainTxt,
    /// The Solar Realm games (Solar Realms Elite and friends).
    #[serde(rename = "doorfile.sr")]
    DoorfileSr,
}

impl DropFile {
    /// File name for a node. DORINFOx.DEF uses the node number for nodes 1-9 and
    /// DORINFO1.DEF above that (each node has its own directory anyway).
    pub fn file_name(self, node: u16) -> String {
        match self {
            DropFile::DoorSys => "DOOR.SYS".into(),
            DropFile::Dorinfo if (1..=9).contains(&node) => format!("DORINFO{node}.DEF"),
            DropFile::Dorinfo => "DORINFO1.DEF".into(),
            DropFile::ChainTxt => "CHAIN.TXT".into(),
            DropFile::DoorfileSr => "DOORFILE.SR".into(),
        }
    }

    pub fn render(self, info: &DropInfo) -> Vec<u8> {
        let lines = match self {
            DropFile::DoorSys => door_sys(info),
            DropFile::Dorinfo => dorinfo(info),
            DropFile::ChainTxt => chain_txt(info),
            DropFile::DoorfileSr => doorfile_sr(info),
        };
        let mut out = Vec::new();
        for line in lines {
            lantern_term::cp437::encode(&line, &mut out);
            out.extend_from_slice(b"\r\n");
        }
        out
    }
}

/// Everything the drop files report.
#[derive(Debug, Clone)]
pub struct DropInfo {
    pub bbs_name: String,
    pub sysop_name: String,
    pub node: u16,
    pub user_name: String,
    pub user_number: u32,
    pub location: String,
    pub phone: String,
    pub access: u8,
    pub total_calls: u32,
    pub last_call: Option<DateTime<Local>>,
    pub call_started: DateTime<Local>,
    pub seconds_left: u64,
    pub ansi: bool,
    pub screen_rows: u8,
    pub expert: bool,
    /// The node's directory as the door sees it (`C:\` style for DOS doors).
    pub node_dir: String,
    /// Reported serial port; 0 means local (doors then use stdio or FOSSIL/COM1 as
    /// configured by their own setup).
    pub com_port: u8,
    /// Reported line speed.
    pub baud: u32,
}

fn yn(b: bool) -> String {
    if b { "Y" } else { "N" }.into()
}

fn mmddyy(d: Option<DateTime<Local>>) -> String {
    d.map(|d| d.format("%m/%d/%y").to_string())
        .unwrap_or_else(|| "01/01/80".into())
}

fn split_name(name: &str) -> (String, String) {
    let mut parts = name.split_whitespace();
    let first = parts.next().unwrap_or("").to_owned();
    let last = parts.collect::<Vec<_>>().join(" ");
    (first, last)
}

/// DOOR.SYS, 52 lines.
fn door_sys(i: &DropInfo) -> Vec<String> {
    let minutes = i.seconds_left / 60;
    let now = i.call_started;
    vec![
        format!("COM{}:", i.com_port),
        i.baud.to_string(),
        "8".into(),
        i.node.to_string(),
        i.baud.to_string(),
        yn(true),
        yn(false),
        yn(true),
        yn(false),
        i.user_name.clone(),
        i.location.clone(),
        i.phone.clone(),
        i.phone.clone(),
        String::new(), // password: never written
        i.access.to_string(),
        i.total_calls.to_string(),
        mmddyy(i.last_call),
        i.seconds_left.to_string(),
        minutes.to_string(),
        if i.ansi { "GR" } else { "NG" }.into(),
        i.screen_rows.to_string(),
        yn(i.expert),
        String::new(),
        String::new(),
        "12/31/99".into(),
        i.user_number.to_string(),
        "Z".into(),
        "0".into(),
        "0".into(),
        "0".into(),
        "9999".into(),
        "01/01/80".into(),
        i.node_dir.clone(),
        i.node_dir.clone(),
        i.sysop_name.clone(),
        i.user_name.clone(),
        "00:00".into(),
        yn(true),
        yn(i.ansi),
        yn(true),
        "7".into(),
        "0".into(),
        mmddyy(i.last_call),
        now.format("%H:%M").to_string(),
        i.last_call
            .map(|d| d.format("%H:%M").to_string())
            .unwrap_or_else(|| "00:00".into()),
        "9999".into(),
        "0".into(),
        "0".into(),
        "0".into(),
        String::new(),
        "0".into(),
        "0".into(),
    ]
}

/// DORINFOx.DEF, 13 lines.
fn dorinfo(i: &DropInfo) -> Vec<String> {
    let (sys_first, sys_last) = split_name(&i.sysop_name);
    let (first, last) = split_name(&i.user_name);
    vec![
        i.bbs_name.clone(),
        sys_first,
        sys_last,
        format!("COM{}", i.com_port),
        format!("{} BAUD,N,8,1", i.baud),
        "0".into(),
        first,
        last,
        i.location.clone(),
        if i.ansi { "1" } else { "0" }.into(),
        i.access.to_string(),
        (i.seconds_left / 60).to_string(),
        "-1".into(),
    ]
}

/// WWIV CHAIN.TXT, 31 lines.
fn chain_txt(i: &DropInfo) -> Vec<String> {
    let since_midnight = {
        use chrono::Timelike;
        i.call_started.num_seconds_from_midnight()
    };
    vec![
        i.user_number.to_string(),
        i.user_name.clone(),
        i.user_name.clone(),
        String::new(),
        "21".into(),
        "M".into(),
        "0".into(),
        mmddyy(i.last_call),
        "80".into(),
        i.screen_rows.to_string(),
        i.access.to_string(),
        "0".into(),
        "0".into(),
        if i.ansi { "1" } else { "0" }.into(),
        if i.com_port == 0 { "0" } else { "1" }.into(),
        i.seconds_left.to_string(),
        i.node_dir.clone(),
        i.node_dir.clone(),
        String::new(),
        i.baud.to_string(),
        i.com_port.to_string(),
        i.bbs_name.clone(),
        i.sysop_name.clone(),
        since_midnight.to_string(),
        "0".into(),
        "0".into(),
        "0".into(),
        "0".into(),
        "0".into(),
        "8N1".into(),
        i.baud.to_string(),
    ]
}

/// DOORFILE.SR, 8 lines (layout from the SRDOOR documentation).
fn doorfile_sr(i: &DropInfo) -> Vec<String> {
    vec![
        i.user_name.clone(),
        if i.ansi { "1" } else { "0" }.into(),
        // IBM characters: always; conversion for UTF-8 callers is the door's setting.
        "1".into(),
        i.screen_rows.to_string(),
        i.baud.to_string(),
        // To these games port 0 means a local (sysop) session; a caller is remote.
        i.com_port.max(1).to_string(),
        (i.seconds_left / 60).to_string(),
        i.user_name.clone(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn info() -> DropInfo {
        DropInfo {
            bbs_name: "Test BBS".into(),
            sysop_name: "Jane Sysop".into(),
            node: 2,
            user_name: "ALICE SMITH".into(),
            user_number: 7,
            location: "Springfield".into(),
            phone: "555-1234".into(),
            access: 10,
            total_calls: 3,
            last_call: Local.with_ymd_and_hms(2026, 12, 4, 21, 31, 0).single(),
            call_started: Local
                .with_ymd_and_hms(2026, 12, 5, 9, 0, 0)
                .single()
                .unwrap_or_else(Local::now),
            seconds_left: 1800,
            ansi: true,
            screen_rows: 24,
            expert: false,
            node_dir: "D:\\".into(),
            com_port: 1,
            baud: 38400,
        }
    }

    fn lines(f: DropFile) -> Vec<String> {
        String::from_utf8_lossy(&f.render(&info()))
            .split("\r\n")
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn door_sys_layout() {
        let l = lines(DropFile::DoorSys);
        assert_eq!(l.len(), 53, "52 lines plus the empty tail");
        assert_eq!(l[0], "COM1:");
        assert_eq!(l[3], "2");
        assert_eq!(l[9], "ALICE SMITH");
        assert_eq!(l[13], "", "no password");
        assert_eq!(l[14], "10");
        assert_eq!(
            l[16], "12/04/26",
            "two-digit year, unlike the reference's bug"
        );
        assert_eq!((l[17].as_str(), l[18].as_str()), ("1800", "30"));
        assert_eq!(l[19], "GR");
        assert_eq!(l[25], "7");
    }

    #[test]
    fn dorinfo_layout_and_name() {
        assert_eq!(DropFile::Dorinfo.file_name(3), "DORINFO3.DEF");
        assert_eq!(DropFile::Dorinfo.file_name(12), "DORINFO1.DEF");
        let l = lines(DropFile::Dorinfo);
        assert_eq!(l.len(), 14);
        assert_eq!(
            &l[..4],
            &["Test BBS", "Jane", "Sysop", "COM1"].map(String::from)
        );
        assert_eq!((l[6].as_str(), l[7].as_str()), ("ALICE", "SMITH"));
        assert_eq!(l[9], "1");
        assert_eq!(l[11], "30");
    }

    #[test]
    fn doorfile_sr_layout() {
        assert_eq!(DropFile::DoorfileSr.file_name(5), "DOORFILE.SR");
        let l = lines(DropFile::DoorfileSr);
        let want = [
            "ALICE SMITH",
            "1",
            "1",
            "24",
            "38400",
            "1",
            "30",
            "ALICE SMITH",
            "",
        ];
        assert_eq!(l, want.map(String::from));
        let mut local = info();
        local.com_port = 0;
        let text = String::from_utf8_lossy(&DropFile::DoorfileSr.render(&local)).into_owned();
        assert_eq!(
            text.split("\r\n").nth(5),
            Some("1"),
            "never a local session"
        );
    }

    #[test]
    fn chain_txt_layout() {
        let l = lines(DropFile::ChainTxt);
        assert_eq!(l.len(), 32);
        assert_eq!(l[0], "7");
        assert_eq!(l[15], "1800");
        assert_eq!(l[23], "32400");
    }
}
