//! Read-only presentation of known capabilities. No session or model access.
pub mod probe;
use crate::desktop::i18n::{tr, tr_fill};
use Group::*;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Group {
    #[default]
    Home,
    Apps,
    Music,
    System,
    Work,
}
impl Group {
    pub fn label(self) -> &'static str {
        tr(match self {
            Home => "Quick picks",
            Apps => "Open apps",
            Music => "Music controls",
            System => "System & files",
            Work => "Productivity",
        })
    }
}

#[derive(serde::Deserialize)]
pub struct App {
    pub id: String,
    pub path: std::path::PathBuf,
    pub name: String,
    pub aliases: Vec<String>,
    pub running: bool,
    pub unique: bool,
}

pub struct Snapshot {
    pub tools: Vec<String>,
    pub apps: Vec<App>,
    pub ax: bool,
    pub screen: bool,
    pub shortcuts: bool,
}

pub struct Entry {
    pub key: String,
    pub group: Group,
    pub title: String,
    pub phrase: String,
    pub approval: bool,
    pub note: String,
    pub blocked: bool,
    pub icon_path: Option<std::path::PathBuf>,
    title_index: String,
    index: String,
}

fn normalize(s: &str) -> String {
    s.nfkd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .collect()
}

impl Entry {
    fn indexed(mut self, extra: &str) -> Self {
        self.title_index = normalize(&self.title);
        self.index = normalize(&format!(
            "{} {} {} {}",
            self.phrase,
            self.group.label(),
            self.note,
            extra
        ));
        self
    }
    pub fn rank(&self, group: Group, query: &str) -> Option<usize> {
        if group != Home && self.group != group
            || group == Home && query.is_empty() && self.approval
        {
            return None;
        }
        query
            .split_whitespace()
            .map(|word| {
                if self.title_index.contains(word) {
                    Some(0)
                } else if self.index.contains(word) {
                    Some(1)
                } else {
                    None
                }
            })
            .sum()
    }
}

pub fn query(text: &str) -> String {
    normalize(text.trim())
}

const NET: &str = "com.netease.163music";
// Stable action, offered tool, group, localized title/example keys, search aliases.
#[rustfmt::skip]
const ACTIONS:&[(&str,&str,Group,&str,&str,&str)]=&[
    ("song", "netease_music", Music, "Request a song", "Play The Ordinary Road by Pu Shu on NetEase Music", "网易云点歌 用网易云音乐播放朴树的《平凡之路》 dg wyy netease"),
    ("play", "netease_music", Music, "Resume NetEase Music", "Resume playback in NetEase Music", "网易云播放 继续播放网易云音乐 bf wyy"),
    ("pause", "netease_music", Music, "Pause NetEase Music", "Pause playback in NetEase Music", "网易云暂停 暂停网易云音乐 zt wyy"),
    ("previous", "netease_music", Music, "Previous track", "Play the previous track in NetEase Music", "网易云上一首 网易云音乐上一首 sys wyy"),
    ("next", "netease_music", Music, "Next track", "Play the next track in NetEase Music", "网易云下一首 网易云音乐下一首 xys wyy"),
    ("system_info", "system_info", System, "Mac status", "What time is it and how much battery is left?", "系统信息 现在几点，电量还剩多少？ xtxx 时间 音量 日期 前台应用"),
    ("music_now_playing", "music_now_playing", Music, "Now playing in Apple Music", "What is playing in Apple Music?", "Apple Music 正在播放 Apple Music 正在播放什么？ pg yy"),
    ("music_control", "music_control", Music, "Apple Music playback", "Pause playback in Apple Music", "Apple Music 播放控制 暂停 Apple Music pg yy"),
    ("open_url", "open_url", System, "Open a web link", "Open https://example.com", "打开链接 打开 https://example.com dklj 网址"),
    ("screen_read", "screen_read", System, "Read screen text", "Read the text on my screen", "读取屏幕文字 读一下当前屏幕上的文字 pmwz OCR"),
    ("clipboard_read", "clipboard_read", System, "Read clipboard text", "Read my clipboard aloud", "读取剪贴板 读一下剪贴板里的文字 jtb"),
    ("clipboard_write", "clipboard_write", System, "Replace clipboard text", "Copy hello to the clipboard", "写入剪贴板 把你好写入剪贴板 jtb"),
    ("files_search", "files_search", System, "Find a file", "Find files named Budget", "查找文件 查找名为预算的文件 czwj"),
    ("file_read_text", "file_read_text", System, "Read a text file", "Read the text file Documents/plan.txt", "读取文本文件 读一下文稿中的计划.txt wbwj"),
    ("calendar_events", "calendar_events", Work, "Upcoming events", "What is on my calendar tomorrow?", "查看日程 看看明天有什么日程 rc rl 日历"),
    ("calendar_create_event", "calendar_create_event", Work, "Add a calendar event", "Schedule a meeting tomorrow at ten for one hour", "新建日程 明天十点安排一小时会议 rc rl 日历"),
    ("reminders_list", "reminders_list", Work, "Pending reminders", "List my unfinished reminders", "查看提醒事项 有哪些未完成的提醒事项？ txsx"),
    ("reminders_create", "reminders_create", Work, "Add a reminder", "Remind me to call Sam at noon", "新建提醒 中午提醒我给小林打电话 txsx"),
    ("reminders_complete", "reminders_complete", Work, "Complete a reminder", "Mark the call reminder complete", "完成提醒 把打电话的提醒标为完成 txsx"),
    ("contacts_search", "contacts_search", Work, "Look up a contact", "Find Sam in Contacts", "查找联系人 在通讯录里找小林 txl lxr"),
    ("notes_search", "notes_search", Work, "Find a note", "Find notes about travel", "搜索备忘录 搜索旅行相关的备忘录 bwl"),
    ("notes_read", "notes_read", Work, "Read a note", "Read my packing list note", "读取备忘录 读一下行李清单备忘录 bwl"),
    ("notes_create", "notes_create", Work, "Create a note", "Make a packing list note with a charger", "新建备忘录 新建行李清单备忘录，记上充电器 bwl"),
    ("mail_recent", "mail_recent", Work, "Recent mail", "Show my latest emails", "最近邮件 看看最近收到什么邮件 yj"),
    ("mail_search", "mail_search", Work, "Find mail", "Find mail from Sam", "搜索邮件 查找小林发来的邮件 yj"),
    ("mail_compose_draft", "mail_compose_draft", Work, "Draft an email", "Draft a thank-you email to Sam without sending it", "起草邮件 给小林写封感谢邮件，保存草稿不发送 yj cg"),
    ("shortcuts_list", "shortcuts_list", Work, "Available shortcuts", "List my Apple shortcuts", "列出快捷指令 列出我的快捷指令 kjzl"),
    ("shortcuts_run", "shortcuts_run", Work, "Run a shortcut", "Run the Morning shortcut", "运行快捷指令 运行早安快捷指令 kjzl"),
];

fn dependency(tool: &str) -> Option<&'static str> {
    match tool.split('_').next()? {
        "music" => Some("com.apple.Music"),
        "calendar" => Some("com.apple.iCal"),
        "reminders" => Some("com.apple.reminders"),
        "contacts" => Some("com.apple.AddressBook"),
        "mail" => Some("com.apple.mail"),
        "notes" => Some("com.apple.Notes"),
        _ => None,
    }
}

impl Snapshot {
    pub fn entries(&self) -> Vec<Entry> {
        let has = |name: &str| self.tools.iter().any(|t| t == name);
        let installed = |id: &str| self.apps.iter().any(|a| a.id.eq_ignore_ascii_case(id));
        let mut rows = Vec::new();
        for &(id, tool, group, title, phrase, aliases) in ACTIONS {
            if !has(tool) {
                continue;
            }
            let mut blocked = false;
            let mut notes = vec![];
            if tool == "netease_music" {
                if !installed(NET) {
                    if id != "song" {
                        continue;
                    }
                    notes.push(tr("NetEase Music is not installed"));
                } else {
                    if !self.apps.iter().any(|a| a.id == NET && a.running) {
                        notes.push(tr("NetEase Music is closed"))
                    }
                    if !self.ax {
                        notes.push(tr("Needs Accessibility"))
                    }
                    if id == "song" && !self.screen {
                        notes.push(tr("Needs Screen Recording"))
                    }
                }
                blocked = !notes.is_empty();
            } else {
                if dependency(tool).is_some_and(|app| !installed(app))
                    || tool.starts_with("shortcuts_") && !self.shortcuts
                {
                    blocked = true;
                    notes.push(tr("Required app or command missing"));
                }
                if tool.starts_with("music_") {
                    notes.push(tr("Say Apple Music explicitly"))
                }
                if group == Work || group == Music {
                    notes.push(tr("System access unverified"))
                }
                if tool == "screen_read" {
                    notes.push(tr("Screen Recording unverified"))
                }
                if tool == "file_read_text" {
                    notes.push(tr("Home folder · UTF-8 · no symlinks · 64 KiB max"))
                }
            }
            rows.push(
                Entry {
                    key: format!("pandadive-control-{id}"),
                    group,
                    title: tr(title).into(),
                    phrase: tr(phrase).into(),
                    approval: !matches!(tool, "netease_music" | "system_info"),
                    note: notes.join(" · "),
                    blocked,
                    icon_path: None,
                    title_index: String::new(),
                    index: String::new(),
                }
                .indexed(&format!("{id} {tool} {title} {phrase} {aliases}")),
            );
        }
        if has("open_app") {
            let mut counts = std::collections::HashMap::new();
            for app in &self.apps {
                let n = counts.entry(&app.id).or_insert(0);
                let mut key = format!("pandadive-app-{}", app.id);
                if *n > 0 {
                    key.push_str(&format!("-{n}"))
                }
                *n += 1;
                rows.push(
                    Entry {
                        key,
                        group: Apps,
                        title: app.name.clone(),
                        phrase: tr_fill("Open {}", &app.name),
                        approval: false,
                        note: if !app.unique {
                            format!("{} · {}", tr("Duplicate name · use bundle ID"), app.id)
                        } else if app.running {
                            tr("App running").into()
                        } else {
                            String::new()
                        },
                        blocked: !app.unique,
                        icon_path: Some(app.path.clone()),
                        title_index: String::new(),
                        index: String::new(),
                    }
                    .indexed(&format!(
                        "open_app {} {} {}",
                        app.name,
                        app.id,
                        app.aliases.join(" ")
                    )),
                );
            }
        }
        rows
    }

    pub fn fixture() -> Self {
        let mut tools: Vec<_> = ACTIONS.iter().map(|a| a.1.to_owned()).collect();
        tools.push("open_app".into());
        let apps = [
            (NET, "网易云音乐", "wyy NetEaseMusic"),
            ("com.apple.finder", "Finder", "访达"),
            ("com.apple.Music", "Music", "音乐"),
            ("com.apple.iCal", "Calendar", "日历"),
            ("com.apple.Notes", "Notes", "备忘录"),
            ("com.apple.mail", "Mail", "邮件"),
        ]
        .into_iter()
        .map(|(id, name, alias)| App {
            id: id.into(),
            path: Default::default(),
            name: name.into(),
            aliases: vec![alias.into()],
            unique: true,
            running: id == "com.apple.finder",
        })
        .collect();
        Self {
            tools,
            apps,
            ax: false,
            screen: false,
            shortcuts: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pandadive_registered_tools_and_categories() {
        let mut s = Snapshot::fixture();
        s.tools
            .extend(["computer_use".to_string(), "unknown".to_string()]);
        let rows = s.entries();
        assert_eq!(rows.iter().filter(|e| e.group != Apps).count(), 28);
        for e in &rows {
            assert_eq!(
                e.approval,
                e.group != Apps
                    && !e.key.ends_with("system_info")
                    && !e.index.contains("netease_music")
            );
            if e.approval {
                assert!(e.rank(Home, "").is_none());
            }
        }
        let event = rows
            .iter()
            .find(|e| e.rank(Home, "calendar_create_event").is_some())
            .unwrap();
        assert!(event.rank(Work, "日程 明天").is_some());
        assert!(event.rank(Music, "日程").is_none());
        assert!(event.rank(Work, "明天 nonsense").is_none());
        s.tools.clear();
        assert!(s.entries().is_empty());
    }

    #[test]
    fn pandadive_netease_preconditions_and_search() {
        crate::desktop::i18n::apply(Some("zh"));
        let mut s = Snapshot::fixture();
        let rows = s.entries();
        let app = rows
            .iter()
            .find(|e| e.rank(Apps, &query(" ＷＹＹ 163Music ")).is_some())
            .unwrap();
        assert_eq!(app.phrase, "打开网易云音乐");
        assert!(!app.blocked);
        let song = rows.iter().find(|e| e.key.ends_with("-song")).unwrap();
        for reason in ["未打开", "辅助功能", "屏幕录制"] {
            assert!(song.note.contains(reason))
        }
        s.apps[0].running = true;
        s.ax = true;
        let rows = s.entries();
        assert!(rows[0].blocked && !rows[1].blocked);
        s.apps[0].unique = false;
        s.screen = true;
        let rows = s.entries();
        assert!(!rows[0].blocked);
        assert!(rows.iter().find(|e| e.group == Apps).unwrap().blocked);
        s.apps.remove(0);
        assert_eq!(
            s.entries()
                .iter()
                .filter(|e| e.index.contains("netease_music"))
                .count(),
            1
        );
    }
}
