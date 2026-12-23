//! The database: one JSON file per task and one per chat.
//!
//!   <home>/tasks/<id>.json     <home>/chats/<id>.json
//!
//! Why files: any program, even a chat that can only drop a file into a
//! folder, can add a task. Why one file each: two writers touching different
//! tasks can never disturb each other. A change to an existing file happens
//! under a lock (read, modify, write), and every write goes to a temporary
//! file first and is then renamed, so a reader never sees half a file.
use chrono::{Local, NaiveDateTime};
use serde::{de::DeserializeOwned, Deserialize, Deserializer, Serialize};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub fn now() -> NaiveDateTime {
    Local::now().naive_local()
}

fn stamp<'de, D: Deserializer<'de>>(d: D) -> Result<Option<NaiveDateTime>, D::Error> {
    match Option::<String>::deserialize(d)? {
        None => Ok(None),
        Some(s) if s.trim().is_empty() => Ok(None),
        Some(s) => crate::when::parse_stamp(&s)
            .map(Some)
            .ok_or_else(|| serde::de::Error::custom(format!("bad time '{s}'"))),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    /// Always equal to the file name, whatever the file says.
    #[serde(default)]
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub note: String,
    #[serde(default, deserialize_with = "stamp")]
    pub due: Option<NaiveDateTime>,
    #[serde(default)]
    pub done: bool,
    /// Which chat added it, if any.
    #[serde(default)]
    pub from: String,
    #[serde(default, deserialize_with = "stamp")]
    pub created: Option<NaiveDateTime>,
    #[serde(default, deserialize_with = "stamp")]
    pub finished: Option<NaiveDateTime>,
    /// The `due` we already rang for. Moving `due` makes it ring again.
    #[serde(default, deserialize_with = "stamp")]
    pub rang_for: Option<NaiveDateTime>,
}

impl Task {
    pub fn should_ring(&self, now: NaiveDateTime) -> bool {
        !self.done && self.due.is_some_and(|d| d <= now) && self.rang_for != self.due
    }
    pub fn overdue(&self, now: NaiveDateTime) -> bool {
        !self.done && self.due.is_some_and(|d| d <= now)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Working,
    /// Blocked until the user answers or approves something.
    Waiting,
    Done,
    Error,
    Idle,
    /// Session closed: no longer shown.
    Ended,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Chat {
    #[serde(default)]
    pub id: String,
    pub title: String,
    pub state: State,
    #[serde(default)]
    pub detail: String,
    /// "chat" (reported by the chat itself) or "code" (reported by hooks).
    #[serde(default)]
    pub source: String,
    #[serde(default, deserialize_with = "stamp")]
    pub updated: Option<NaiveDateTime>,
}

impl Chat {
    pub fn minutes_silent(&self, now: NaiveDateTime) -> i64 {
        self.updated.map_or(0, |u| (now - u).num_minutes().max(0))
    }
    /// It said "working" but we have heard nothing for a while. We show that
    /// instead of claiming it still works.
    pub fn stale(&self, now: NaiveDateTime) -> bool {
        self.state == State::Working && self.minutes_silent(now) >= 20
    }
    pub fn visible(&self, now: NaiveDateTime) -> bool {
        // A Claude Code session that was only opened, never used, is no news.
        let unused = self.source == "code" && self.state == State::Idle && self.detail.is_empty();
        self.state != State::Ended && !unused && self.minutes_silent(now) < 24 * 60
    }
}

pub trait Record: Serialize + DeserializeOwned {
    const DIR: &'static str;
    fn id(&self) -> &str;
    fn set_id(&mut self, id: String);
}
impl Record for Task {
    const DIR: &'static str = "tasks";
    fn id(&self) -> &str { &self.id }
    fn set_id(&mut self, id: String) { self.id = id }
}
impl Record for Chat {
    const DIR: &'static str = "chats";
    fn id(&self) -> &str { &self.id }
    fn set_id(&mut self, id: String) { self.id = id }
}

#[derive(Debug, Clone)]
pub struct Store {
    pub home: PathBuf,
}

fn bad(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg.into())
}

/// An id becomes a file name, so it must not be able to leave the folder.
fn safe_id(id: &str) -> io::Result<&str> {
    let ok = !id.is_empty()
        && id.len() <= 100
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok { Ok(id) } else { Err(bad(format!("unknown id '{id}'"))) }
}

impl Store {
    /// `SIDEDECK_HOME`, else `<user folder>/SideDeck`. Deliberately not
    /// AppData: Windows redirects AppData for packaged apps such as Claude
    /// Desktop, and a chat would then write where the sidebar never looks.
    pub fn open_default() -> io::Result<Store> {
        let home = match std::env::var_os("SIDEDECK_HOME") {
            Some(h) => PathBuf::from(h),
            None => user_home()?.join("SideDeck"),
        };
        Store::open(home)
    }

    pub fn open(home: PathBuf) -> io::Result<Store> {
        fs::create_dir_all(home.join(Task::DIR))?;
        fs::create_dir_all(home.join(Chat::DIR))?;
        Ok(Store { home })
    }

    fn path<R: Record>(&self, id: &str) -> io::Result<PathBuf> {
        Ok(self.home.join(R::DIR).join(format!("{}.json", safe_id(id)?)))
    }

    /// Only one process at a time is past this line. Released on drop.
    fn lock(&self) -> io::Result<File> {
        let f = File::options().create(true).read(true).append(true).open(self.home.join(".lock"))?;
        f.lock()?;
        Ok(f)
    }

    fn write<R: Record>(&self, r: &R) -> io::Result<()> {
        let path = self.path::<R>(r.id())?;
        let tmp = path.with_extension("tmp");
        let mut f = File::create(&tmp)?;
        f.write_all(serde_json::to_string_pretty(r)?.as_bytes())?;
        f.sync_all()?;
        drop(f);
        // Windows refuses the rename for a moment while someone reads the file.
        let mut tries = 0;
        loop {
            match fs::rename(&tmp, &path) {
                Err(_) if tries < 20 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                other => return other,
            }
        }
    }

    pub fn get<R: Record>(&self, id: &str) -> io::Result<Option<R>> {
        let path = self.path::<R>(id)?;
        if !path.exists() {
            return Ok(None);
        }
        read(&path).map(Some)
    }

    /// Every readable record, plus the names of files we could not read.
    /// Unreadable files are reported, never deleted.
    pub fn all<R: Record>(&self) -> io::Result<(Vec<R>, Vec<String>)> {
        let (mut good, mut broken) = (vec![], vec![]);
        for e in fs::read_dir(self.home.join(R::DIR))? {
            let p = e?.path();
            if p.extension().is_none_or(|x| x != "json") {
                continue;
            }
            match read(&p) {
                Ok(r) => good.push(r),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(_) => broken.push(p.file_name().unwrap().to_string_lossy().into_owned()),
            }
        }
        Ok((good, broken))
    }

    /// Read, change and write one record as a single step.
    pub fn update<R: Record>(&self, id: &str, f: impl FnOnce(&mut R)) -> io::Result<R> {
        let _lock = self.lock()?;
        let mut r: R = self.get(id)?.ok_or_else(|| bad(format!("no entry with id '{id}'")))?;
        f(&mut r);
        r.set_id(id.to_string());
        self.write(&r)?;
        Ok(r)
    }

    pub fn delete<R: Record>(&self, id: &str) -> io::Result<()> {
        let _lock = self.lock()?;
        fs::remove_file(self.path::<R>(id)?)
    }

    pub fn add_task(&self, title: &str, note: &str, due: Option<NaiveDateTime>, from: &str) -> io::Result<Task> {
        let title = one_line(title, 300);
        if title.is_empty() {
            return Err(bad("the title is empty"));
        }
        let _lock = self.lock()?;
        let mut n = Local::now().timestamp_millis() as u64;
        let id = loop {
            let id = format!("t{}", base36(n));
            if !self.path::<Task>(&id)?.exists() {
                break id;
            }
            n += 1;
        };
        let t = Task {
            id, title, note: note.trim().to_string(), due, done: false,
            from: one_line(from, 80), created: Some(now()), finished: None, rang_for: None,
        };
        self.write(&t)?;
        Ok(t)
    }

    pub fn finish_task(&self, id: &str, done: bool) -> io::Result<Task> {
        self.update(id, |t: &mut Task| {
            t.done = done;
            t.finished = done.then(now);
        })
    }

    /// Create the chat's card or change it. `f` sees the old card, if any, and
    /// returns the new one, or None to leave everything as it is.
    pub fn upsert_chat(&self, id: &str, f: impl FnOnce(Option<Chat>) -> Option<Chat>) -> io::Result<()> {
        let _lock = self.lock()?;
        let old = self.get::<Chat>(id).unwrap_or(None);
        if let Some(mut c) = f(old) {
            c.id = id.to_string();
            c.updated = Some(now());
            self.write(&c)?;
        }
        Ok(())
    }
}

fn read<R: Record>(p: &Path) -> io::Result<R> {
    let text = fs::read_to_string(p)?;
    // Windows tools like to put an invisible mark (BOM) in front of the text.
    let mut r: R = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
    r.set_id(p.file_stem().unwrap().to_string_lossy().into_owned());
    Ok(r)
}

pub fn user_home() -> io::Result<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .ok_or_else(|| bad("cannot find the user folder"))
}

/// Collapse to one line and cut at `max` characters (not bytes: Farsi!).
pub fn one_line(s: &str, max: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= max {
        return s;
    }
    s.chars().take(max - 1).chain(['…']).collect()
}

/// Is this text mostly Farsi, Arabic or Hebrew? Counts letters instead of
/// looking at the first one, so "A4 یادداشت‌ها" counts as Farsi.
pub fn is_rtl(s: &str) -> bool {
    let (mut rtl, mut other) = (0, 0);
    for c in s.chars().filter(|c| c.is_alphabetic()) {
        if matches!(c as u32, 0x590..=0x8ff | 0xfb1d..=0xfeff) { rtl += 1 } else { other += 1 }
    }
    rtl > other
}

/// One line in `<home>/sidebar.log`: when the sidebar started and why it closed.
pub fn log(home: &Path, line: &str) {
    let p = home.join("sidebar.log");
    if fs::metadata(&p).is_ok_and(|m| m.len() > 100_000) {
        let _ = fs::rename(&p, home.join("sidebar.old.log"));
    }
    if let Ok(mut f) = File::options().create(true).append(true).open(p) {
        let _ = writeln!(f, "{} {line}", now().format("%Y-%m-%d %H:%M:%S"));
    }
}

fn base36(mut n: u64) -> String {
    let mut out = vec![];
    while n > 0 {
        out.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).unwrap()
}

/// The same title always gives the same id, in any language (FNV-1a hash).
pub fn chat_id(title: &str) -> String {
    let h = one_line(title, 200).to_lowercase().bytes()
        .fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    format!("chat-{h:016x}")
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use chrono::Duration;

    pub fn temp(name: &str) -> Store {
        let d = std::env::temp_dir().join(format!("sidedeck-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        Store::open(d).unwrap()
    }

    #[test]
    fn rings_once_per_due_time() {
        let s = temp("ring");
        let n = now();
        let t = s.add_task("x", "", Some(n - Duration::minutes(1)), "").unwrap();
        assert!(t.should_ring(n));
        let t = s.update(&t.id, |t: &mut Task| t.rang_for = t.due).unwrap();
        assert!(!t.should_ring(n) && t.overdue(n));
        let t = s.update(&t.id, |t: &mut Task| t.due = Some(n + Duration::minutes(10))).unwrap();
        assert!(!t.should_ring(n));
        assert!(t.should_ring(n + Duration::minutes(10)));
        assert!(!s.finish_task(&t.id, true).unwrap().should_ring(n + Duration::hours(1)));
    }

    #[test]
    fn direction() {
        assert!(is_rtl("A4 یادداشت‌ها") && is_rtl("خرید شماره ۱۰"));
        assert!(!is_rtl("A4 · p23") && !is_rtl("read the کتاب today") && !is_rtl("14:00"));
    }

    #[test]
    fn parallel_writers_lose_nothing() {
        let s = temp("race");
        let t = s.add_task("counter", "", None, "").unwrap();
        std::thread::scope(|sc| {
            for _ in 0..8 {
                sc.spawn(|| {
                    for _ in 0..25 {
                        s.update(&t.id, |t: &mut Task| t.note.push('x')).unwrap();
                        s.add_task("new", "", None, "").unwrap();
                    }
                });
            }
        });
        assert_eq!(s.get::<Task>(&t.id).unwrap().unwrap().note.len(), 200);
        assert_eq!(s.all::<Task>().unwrap().0.len(), 201);
    }

    #[test]
    fn dropped_files_and_broken_files() {
        let s = temp("drop");
        fs::write(s.home.join("tasks/from-chat.json"), "\u{feff}{\"id\":\"../evil\",\"title\":\"سلام\",\"due\":\"2026-12-23T14:00\"}").unwrap();
        fs::write(s.home.join("tasks/half.json"), "{\"title\":").unwrap();
        let (good, broken) = s.all::<Task>().unwrap();
        assert_eq!((good.len(), good[0].id.as_str()), (1, "from-chat"));
        assert!(good[0].due.is_some());
        assert_eq!(broken, ["half.json"]);
        assert!(s.home.join("tasks/half.json").exists());
        assert!(s.get::<Task>("../../x").is_err());
    }
}
