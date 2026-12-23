//! The sidebar window. Once a second it re-reads the folder, rings what is
//! due and draws. It holds no data of its own: everything lives in the files.
#![cfg_attr(windows, windows_subsystem = "windows")]

use chrono::{Duration, NaiveDateTime};
use iced::widget::{button, checkbox, column, container, row, scrollable, space, text, text_input};
use iced::{window, Alignment, Border, Color, Element, Fill, Font, Length, Point, Rectangle, Size, Theme};
use sidedeck::store::{is_rtl, log, now, Chat, State, Store, Task};
use sidedeck::when::split_when;

const WIDE: f32 = 340.0;
const NARROW: f32 = 44.0;

const BG: Color = Color::from_rgb8(0x17, 0x19, 0x1f);
const CARD: Color = Color::from_rgb8(0x22, 0x25, 0x2e);
const INK: Color = Color::from_rgb8(0xe8, 0xe9, 0xed);
const DIM: Color = Color::from_rgb8(0x9c, 0xa2, 0xb0);
const BLUE: Color = Color::from_rgb8(0x6c, 0xa8, 0xff);
const AMBER: Color = Color::from_rgb8(0xff, 0xb8, 0x4d);
const GREEN: Color = Color::from_rgb8(0x6f, 0xcf, 0x97);
const RED: Color = Color::from_rgb8(0xff, 0x7b, 0x72);

struct App {
    store: Store,
    tasks: Vec<Task>,
    chats: Vec<Chat>,
    broken: Vec<String>,
    /// Shown for 30 seconds, long enough to read.
    problem: Option<(String, NaiveDateTime)>,
    input: String,
    wide: bool,
    show_done: bool,
    now: NaiveDateTime,
    window: Option<window::Id>,
    /// The part of the screen we may use, without the taskbar.
    area: Rectangle,
}

#[derive(Debug, Clone)]
enum Msg {
    Tick,
    Opened(Option<window::Id>),
    Area(Option<Rectangle>),
    Fold,
    Input(String),
    Add,
    Done(String, bool),
    Snooze(String, i64),
    DeleteTask(String),
    HideChat(String),
    ShowDone,
    Quit,
}

fn main() -> iced::Result {
    let store = match Store::open_default() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("cannot open the SideDeck folder: {e}");
            std::process::exit(1);
        }
    };
    // Only one sidebar: a second one would ring every reminder twice.
    let only = std::fs::File::options().create(true).read(true).append(true).open(store.home.join(".sidebar-lock"));
    let _only = match only.map(|f| (f.try_lock(), f)) {
        Ok((Ok(()), f)) => Some(f),
        Ok((Err(std::fs::TryLockError::WouldBlock), _)) => return Ok(()), // already running
        // The lock itself is broken. A sidebar without it beats no sidebar.
        Ok((Err(e), _)) => { log(&store.home, &format!("cannot lock: {e}")); None }
        Err(e) => { log(&store.home, &format!("cannot open the lock file: {e}")); None }
    };
    log(&store.home, concat!("started, version ", env!("CARGO_PKG_VERSION")));
    let home = store.home.clone();
    std::panic::set_hook(Box::new(move |p| log(&home, &format!("crashed: {p}"))));
    let home = store.home.clone();
    #[cfg(windows)]
    notify::register();

    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut win = window::Settings {
        size: Size::new(WIDE, 700.0),
        position: window::Position::SpecificWith(|w, screen| Point::new(screen.width - w.width, 0.0)),
        resizable: false,
        decorations: false,
        level: window::Level::AlwaysOnTop,
        ..Default::default()
    };
    #[cfg(windows)]
    {
        win.platform_specific.skip_taskbar = true;
    }

    let end = iced::application(move || boot(store.clone()), update, view)
        .title("SideDeck")
        .window(win)
        .theme(|_: &App| Theme::custom("SideDeck".to_string(), iced::theme::Palette {
            background: BG, text: INK, primary: BLUE, success: GREEN, warning: AMBER, danger: RED,
        }))
        .default_font(if cfg!(windows) { Font::with_name("Segoe UI") } else { Font::with_name("DejaVu Sans") })
        .subscription(|_: &App| iced::time::every(std::time::Duration::from_secs(1)).map(|_| Msg::Tick))
        .run();
    match &end {
        Ok(()) => log(&home, "closed"),
        Err(e) => log(&home, &format!("stopped with an error: {e}")),
    }
    end
}

/// The free part of the screen in iced's units. Windows knows exactly where
/// the taskbar is; elsewhere (tests) we take the whole screen.
fn area(id: window::Id) -> iced::Task<Msg> {
    #[cfg(windows)]
    return window::scale_factor(id).map(|scale| {
        use windows_sys::Win32::{Foundation::RECT, UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWORKAREA}};
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: Windows fills in the RECT we own; nothing else is touched.
        let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut r as *mut RECT).cast(), 0) };
        Msg::Area((ok != 0 && scale > 0.0).then(|| Rectangle {
            x: r.left as f32 / scale,
            y: r.top as f32 / scale,
            width: (r.right - r.left) as f32 / scale,
            height: (r.bottom - r.top) as f32 / scale,
        }))
    });
    #[cfg(not(windows))]
    window::monitor_size(id).map(|s| Msg::Area(s.map(|s| Rectangle::new(Point::ORIGIN, s))))
}

fn boot(store: Store) -> (App, iced::Task<Msg>) {
    let mut a = App {
        store, tasks: vec![], chats: vec![], broken: vec![], problem: None, input: String::new(),
        wide: true, show_done: false, now: now(), window: None, area: Rectangle::with_size(Size::ZERO),
    };
    a.reload();
    (a, window::latest().map(Msg::Opened))
}

impl App {
    fn reload(&mut self) {
        self.now = now();
        match (self.store.all::<Task>(), self.store.all::<Chat>()) {
            (Ok((t, b)), Ok((c, b2))) => {
                (self.tasks, self.chats, self.broken) = (t, c, [b, b2].concat());
            }
            (Err(e), _) | (_, Err(e)) => self.complain(e),
        }
        if self.problem.as_ref().is_some_and(|(_, t)| self.now - *t > Duration::seconds(30)) {
            self.problem = None;
        }
        self.tasks.sort_by_key(|t| (t.due.is_none(), t.due, t.created));
        self.chats.retain(|c| c.visible(self.now));
        self.chats.sort_by_key(|c| (rank(c.state), std::cmp::Reverse(c.updated)));
    }

    /// Run a change; show the reason on the sidebar if it failed.
    fn attempt<T>(&mut self, r: std::io::Result<T>) {
        self.reload();
        if let Err(e) = r {
            self.complain(e);
        }
    }

    fn complain(&mut self, e: impl ToString) {
        self.problem = Some((e.to_string(), now()));
    }

    fn dock(&self) -> iced::Task<Msg> {
        let (Some(id), true) = (self.window, self.area.width > 0.0) else { return iced::Task::none() };
        let w = if self.wide { WIDE } else { NARROW };
        iced::Task::batch([
            window::resize(id, Size::new(w, self.area.height)),
            window::move_to(id, Point::new(self.area.x + self.area.width - w, self.area.y)),
        ])
    }

    fn ring(&mut self) -> bool {
        let due: Vec<Task> = self.tasks.iter().filter(|t| t.should_ring(self.now)).cloned().collect();
        let mut rang = false;
        for t in due {
            // Remember first, ring second. If we cannot remember, we would ring
            // every second, so in that case we only show the problem.
            match self.store.update(&t.id, |x: &mut Task| x.rang_for = t.due) {
                Ok(_) => {
                    rang = true;
                    #[cfg(windows)]
                    if let Err(e) = notify::toast(&t) {
                        self.complain(format!("Windows notification failed: {e}"));
                    }
                }
                Err(e) => self.complain(e),
            }
        }
        rang
    }
}

fn update(a: &mut App, m: Msg) -> iced::Task<Msg> {
    match m {
        Msg::Tick => {
            a.reload();
            if a.ring() && !a.wide {
                a.wide = true; // a reminder opens the sidebar
                return a.dock();
            }
            if let Some(id) = a.window {
                return area(id);
            }
            return window::latest().map(Msg::Opened);
        }
        Msg::Opened(id) => {
            a.window = id;
            if let Some(id) = id {
                return area(id);
            }
        }
        Msg::Area(Some(r)) if r != a.area => {
            a.area = r; // first start, or a monitor was plugged in
            return a.dock();
        }
        Msg::Area(_) => {}
        Msg::Fold => {
            a.wide = !a.wide;
            return a.dock();
        }
        Msg::Input(s) => a.input = s,
        Msg::Add => {
            if a.input.trim().is_empty() { return iced::Task::none() }
            let (title, due) = split_when(&a.input, now());
            let r = a.store.add_task(&title, "", due, "");
            if r.is_ok() { a.input.clear() }
            a.attempt(r);
        }
        Msg::Done(id, d) => { let r = a.store.finish_task(&id, d); a.attempt(r) }
        Msg::Snooze(id, min) => {
            let r = a.store.update(&id, |t: &mut Task| t.due = Some(now() + Duration::minutes(min)));
            a.attempt(r);
        }
        Msg::DeleteTask(id) => { let r = a.store.delete::<Task>(&id); a.attempt(r) }
        Msg::HideChat(id) => { let r = a.store.delete::<Chat>(&id); a.attempt(r) }
        Msg::ShowDone => a.show_done = !a.show_done,
        Msg::Quit => {
            log(&a.store.home, "Quit button pressed");
            return iced::exit();
        }
    }
    iced::Task::none()
}

fn rank(s: State) -> u8 {
    match s {
        State::Waiting => 0,
        State::Error => 1,
        State::Working => 2,
        State::Done => 3,
        State::Idle => 4,
        State::Ended => 5,
    }
}

fn look(c: &Chat, now: NaiveDateTime) -> (&'static str, Color) {
    match c.state {
        State::Working if c.stale(now) => ("silent", DIM),
        State::Working => ("working", BLUE),
        State::Waiting => ("needs you", AMBER),
        State::Done => ("done", GREEN),
        State::Error => ("error", RED),
        State::Idle | State::Ended => ("idle", DIM),
    }
}

fn ago(min: i64) -> String {
    match min {
        0 => "now".into(),
        1..=59 => format!("{min} min"),
        _ => format!("{} h", min / 60),
    }
}

fn card<'a>(inner: impl Into<Element<'a, Msg>>, edge: Color) -> Element<'a, Msg> {
    container(inner).padding([8, 10]).width(Fill)
        .style(move |_| container::Style {
            background: Some(CARD.into()),
            border: Border { color: edge, width: 1.0, radius: 8.0.into() },
            ..Default::default()
        }).into()
}

fn small<'a>(label: &'a str, m: Msg) -> Element<'a, Msg> {
    button(text(label).size(12)).padding([2, 7]).on_press(m)
        .style(|_, status| button::Style {
            background: Some(if matches!(status, button::Status::Hovered | button::Status::Pressed) {
                Color::from_rgb8(0x3a, 0x3f, 0x4d) } else { Color::from_rgb8(0x2d, 0x31, 0x3c) }.into()),
            text_color: INK,
            border: Border { radius: 5.0.into(), ..Default::default() },
            ..Default::default()
        }).into()
}

/// Text that comes from outside: Farsi and Arabic lines sit on the right.
fn words(s: &str, size: u32, c: Color) -> Element<'_, Msg> {
    let rtl = is_rtl(s);
    // The invisible mark U+200F makes the line run right to left even when it
    // starts with a Latin word.
    let s = if rtl { format!("\u{200f}{s}") } else { s.to_string() };
    container(text(s).size(size).color(c)).width(Fill)
        .align_x(if rtl { Alignment::End } else { Alignment::Start }).into()
}

fn heading<'a>(s: impl text::IntoFragment<'a>, c: Color) -> Element<'a, Msg> {
    container(text(s).size(13).color(c)).padding(iced::Padding { top: 8.0, ..Default::default() }).into()
}

fn view(a: &App) -> Element<'_, Msg> {
    let count = |f: &dyn Fn(&Chat) -> bool| a.chats.iter().filter(|c| f(c)).count();
    let waiting = count(&|c| c.state == State::Waiting);
    let working = count(&|c| c.state == State::Working && !c.stale(a.now));
    let overdue = a.tasks.iter().filter(|t| t.overdue(a.now)).count();

    if !a.wide {
        let badge = |n: usize, c: Color| -> Element<'_, Msg> {
            if n == 0 { return space().into() }
            container(text(n.to_string()).size(14).color(BG)).center_x(26).padding([3, 0])
                .style(move |_| container::Style {
                    background: Some(c.into()), border: Border { radius: 7.0.into(), ..Default::default() }, ..Default::default()
                }).into()
        };
        return container(column![
            small("‹", Msg::Fold), badge(overdue, RED), badge(waiting, AMBER), badge(working, BLUE)
        ].spacing(10).align_x(Alignment::Center)).padding([10, 0]).center_x(Fill).height(Fill).into();
    }

    let head = row![
        text(a.now.format("%H:%M").to_string()).size(24),
        text(a.now.format("%a %d %b").to_string()).size(13).color(DIM),
        space::horizontal(),
        small("Quit", Msg::Quit),
        small("›", Msg::Fold),
    ].spacing(8).align_y(Alignment::Center);

    let mut body = column![].spacing(6).padding(iced::Padding { right: 14.0, ..Default::default() });

    let summary = match (working, waiting) {
        (0, 0) => "Chats".to_string(),
        (w, 0) => format!("Chats: {w} working"),
        (0, 1) => "Chats: 1 needs you".to_string(),
        (0, n) => format!("Chats: {n} need you"),
        (w, 1) => format!("Chats: {w} working, 1 needs you"),
        (w, n) => format!("Chats: {w} working, {n} need you"),
    };
    body = body.push(heading(summary, if waiting > 0 { AMBER } else { DIM }));
    if a.chats.is_empty() {
        body = body.push(text("No chat has reported yet.").size(13).color(DIM));
    }
    for c in &a.chats {
        let (word, color) = look(c, a.now);
        let mut col = column![
            row![
                words(&c.title, 14, INK),
                text(word).size(12).color(color),
                small("×", Msg::HideChat(c.id.clone())),
            ].spacing(8).align_y(Alignment::Center),
        ].spacing(3);
        if !c.detail.is_empty() && c.detail != c.title {
            col = col.push(words(&c.detail, 12, DIM));
        }
        let src = if c.source == "code" { "Claude Code" } else { "Chat" };
        col = col.push(text(format!("{src}, last news: {}", ago(c.minutes_silent(a.now)))).size(11).color(DIM));
        body = body.push(card(col, if c.state == State::Waiting { AMBER } else { CARD }));
    }

    let today = a.now.date();
    let groups: [(&str, Color, Box<dyn Fn(&Task) -> bool>); 4] = [
        ("Due now", RED, Box::new(|t| t.overdue(a.now))),
        ("Today", DIM, Box::new(|t| !t.overdue(a.now) && t.due.is_some_and(|d| d.date() == today))),
        ("Later", DIM, Box::new(|t| t.due.is_some_and(|d| d.date() > today))),
        ("No time", DIM, Box::new(|t| t.due.is_none())),
    ];
    if a.tasks.iter().all(|t| t.done) {
        body = body.push(heading("Tasks", DIM)).push(text("Nothing to do.").size(13).color(DIM));
    }
    for (name, color, pick) in groups {
        let mut first = true;
        for t in a.tasks.iter().filter(|t| !t.done && pick(t)) {
            if std::mem::take(&mut first) { body = body.push(heading(name, color)) }
            body = body.push(task_card(t, a));
        }
    }

    let finished = a.tasks.iter().filter(|t| t.done).count();
    if finished > 0 {
        body = body.push(container(small(if a.show_done { "Hide finished" } else { "Show finished" }, Msg::ShowDone)).padding([8, 0]));
        if a.show_done {
            let mut v: Vec<&Task> = a.tasks.iter().filter(|t| t.done).collect();
            v.sort_by_key(|t| std::cmp::Reverse(t.finished));
            for t in v.into_iter().take(50) { body = body.push(task_card(t, a)) }
        }
    }

    let mut foot = column![].spacing(6);
    if !a.broken.is_empty() {
        foot = foot.push(text(format!("Cannot read: {}", a.broken.join(", "))).size(12).color(RED));
    }
    if let Some((p, _)) = &a.problem {
        foot = foot.push(text(p).size(12).color(RED));
    }
    foot = foot.push(text_input("14:00 check the backup", &a.input).on_input(Msg::Input).on_submit(Msg::Add).size(14).padding(9));

    container(column![head, scrollable(body).height(Length::Fill).width(Fill), foot].spacing(8))
        .padding(12).width(Fill).height(Fill).into()
}

fn task_card<'a>(t: &'a Task, a: &App) -> Element<'a, Msg> {
    let late = t.overdue(a.now);
    let id = t.id.clone();
    let mut col = column![
        row![
            checkbox(t.done).size(16).on_toggle(move |d| Msg::Done(id.clone(), d)),
            words(&t.title, 14, if t.done { DIM } else { INK }),
        ].spacing(9).align_y(Alignment::Center)
    ].spacing(4);
    if !t.note.is_empty() {
        col = col.push(words(&t.note, 12, DIM));
    }
    let mut meta = row![].spacing(6).align_y(Alignment::Center);
    if let Some(d) = t.due {
        let f = if d.date() == a.now.date() { "%H:%M" } else { "%a %d %b %H:%M" };
        meta = meta.push(text(d.format(f).to_string()).size(12).color(if late { RED } else { BLUE }));
    }
    if !t.from.is_empty() {
        meta = meta.push(words(&t.from, 11, DIM));
    } else {
        meta = meta.push(space::horizontal());
    }
    if late {
        meta = meta.push(small("+10 min", Msg::Snooze(t.id.clone(), 10))).push(small("+1 h", Msg::Snooze(t.id.clone(), 60)));
    }
    if t.done {
        meta = meta.push(small("Delete", Msg::DeleteTask(t.id.clone())));
    }
    if t.due.is_some() || !t.from.is_empty() || t.done {
        col = col.push(meta);
    }
    card(col, if late { RED } else { CARD })
}

#[cfg(windows)]
mod notify {
    use sidedeck::store::Task;
    use tauri_winrt_notification::{Duration, Sound, Toast};
    const APP: &str = "Hamed.SideDeck";

    /// Windows only shows notifications of an app whose name it knows.
    pub fn register() {
        let _ = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
            .create_subkey(format!(r"Software\Classes\AppUserModelId\{APP}"))
            .and_then(|(k, _)| k.set_value("DisplayName", &"SideDeck"));
    }

    pub fn toast(t: &Task) -> Result<(), String> {
        Toast::new(APP)
            .title(&t.title)
            .text1(if t.note.is_empty() { "It is time." } else { &t.note })
            .sound(Some(Sound::Reminder))
            .duration(Duration::Long)
            .show()
            .map_err(|e| e.to_string())
    }
}
