//! The window: what the buttons do, and what is on the screen while a scan runs and after it.
// Without this Windows would open a console next to it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod reveal;
#[cfg(test)]
mod tests;
mod text;
mod tree;
slint::include_modules!();

use onlyhere::{ask::{self, Ask, SameDisk}, disk::{self, plain}, git, watch::Watch};
use slint::{ComponentHandle, Model, ModelNotify, ModelRc, ModelTracker, SharedString, Timer, TimerMode, VecModel};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, atomic::Ordering::Relaxed, mpsc},
    time::Duration,
};
use text::{count, summary, upright};
use tree::{Found, Item, Rows};

fn main() -> Result<(), slint::PlatformError> {
    // A folder can be named, as for the command line.
    let gui = Gui::new(std::env::args_os().nth(1).map(Into::into))?;
    let ended = gui.window.run();
    // A scan that still runs ends together with the git commands it started.
    stop(&gui.state);
    ended
}

/// The list on the screen asks for one row at a time, so only rows in sight are ever put into words.
struct List {
    found: Rc<Found>,
    rows: RefCell<Rows>,
    notify: ModelNotify,
}
impl Model for List {
    type Data = Line;
    fn row_count(&self) -> usize {
        self.rows.borrow().len()
    }
    fn row_data(&self, row: usize) -> Option<Line> {
        self.rows.borrow().at(row).map(|(item, open)| self.found.line(item, open))
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
impl List {
    fn new(found: &Rc<Found>, top: Vec<Item>) -> Rc<Self> {
        Rc::new(List { found: found.clone(), rows: Rows::new(found, top).into(), notify: ModelNotify::default() })
    }
    /// Opens or closes, and returns the row to go to.
    fn set(&self, row: usize, open: Option<bool>) -> usize {
        let (to, change) = self.rows.borrow_mut().set(&self.found, row, open);
        if let Some(c) = change {
            if c.added > 0 {
                self.notify.row_added(c.at, c.added);
            }
            if c.removed > 0 {
                self.notify.row_removed(c.at, c.removed);
            }
            self.notify.row_changed(row);
        }
        to
    }
    fn only(&self, text: &str) {
        self.rows.borrow_mut().filter(&self.found, text);
        self.notify.reset();
    }
}

/// Folders in the order they were added, and how they are shown.
#[derive(Default)]
struct Folders {
    shown: Rc<VecModel<SharedString>>,
    paths: RefCell<Vec<PathBuf>>,
}
impl Folders {
    fn add(&self, path: &Path) {
        let mut paths = self.paths.borrow_mut();
        if !paths.iter().any(|p| p == path) {
            paths.push(path.into());
            self.shown.push(show(path));
        }
    }
    fn remove(&self, i: i32) {
        self.shown.remove(i as usize);
        self.paths.borrow_mut().remove(i as usize);
    }
}
fn show(p: &Path) -> SharedString {
    upright(&plain(p).to_string_lossy()).into()
}

struct Done {
    found: Found,
    warnings: Vec<String>,
    with_backup: bool,
    compared: bool,
}
type Answer = anyhow::Result<Option<Done>>;
#[derive(Default)]
struct State {
    folder: RefCell<Option<PathBuf>>,
    backups: Folders,
    synced: Folders,
    maybe_synced: RefCell<Vec<PathBuf>>,
    running: RefCell<Option<(Arc<Watch>, mpsc::Receiver<Answer>)>>,
    timer: Timer,
    typing: Timer,
    /// The lists behind the three answers and behind the link to what was skipped, each with its current row.
    lists: RefCell<Vec<(Rc<List>, i32)>>,
    /// The path that "Show in folder" means.
    chosen: RefCell<Option<PathBuf>>,
}

struct Gui {
    window: MainWindow,
    state: Rc<State>,
}
impl Gui {
    /// Without a folder, the home folder is chosen.
    fn new(folder: Option<PathBuf>) -> Result<Gui, slint::PlatformError> {
        let state = Rc::new(State::default());
        let window = open(&state)?;
        let home = ask::home().ok();
        *state.maybe_synced.borrow_mut() = home.iter().flat_map(|h| disk::maybe_synced(h)).collect();
        *state.folder.borrow_mut() = folder.map(|f| std::path::absolute(&f).unwrap_or(f)).or(home);
        refresh(&window, &state);
        Ok(Gui { window, state })
    }
}

fn open(state: &Rc<State>) -> Result<MainWindow, slint::PlatformError> {
    let window = MainWindow::new()?;
    window.set_backups(ModelRc::from(state.backups.shown.clone()));
    window.set_synced(ModelRc::from(state.synced.shown.clone()));
    // Every callback gets the window and the state. The window is held weakly, or it would keep itself alive.
    macro_rules! on {
        ($name:ident, |$w:ident, $s:ident $(, $arg:ident)*| $body:expr) => {
            window.$name({
                let (weak, $s) = (window.as_weak(), state.clone());
                move |$($arg),*| {
                    let $w = weak.unwrap();
                    $body
                }
            })
        };
    }
    on!(on_choose_folder, |w, s| pick(&w, &s, "Choose the folder to check", |s, p| *s.folder.borrow_mut() = Some(p)));
    on!(on_setup_changed, |w, s| changed(&w, &s));
    on!(on_add_backup, |w, s| pick(&w, &s, "Choose the backup: a disk, or a folder on it", |s, p| s.backups.add(&p)));
    on!(on_remove_backup, |w, s, i| {
        s.backups.remove(i);
        changed(&w, &s);
    });
    on!(on_add_synced, |w, s| pick(&w, &s, "Choose a folder that is kept somewhere else too", |s, p| s.synced.add(&p)));
    on!(on_remove_synced, |w, s, i| {
        s.synced.remove(i);
        changed(&w, &s);
    });
    on!(on_add_maybe_synced, |w, s| {
        if let Some(p) = suggestion(&s) {
            s.synced.add(&p);
        }
        changed(&w, &s);
    });
    on!(on_begin, |w, s| start(&w, &s, false));
    on!(on_begin_anyway, |w, s| start(&w, &s, true));
    on!(on_stop, |w, s| {
        // A slow disk can keep the search for a while longer. Nobody has to wait for that, as its answer is not used.
        stop(&s);
        w.set_phase(Phase::Stopped);
    });
    on!(on_filter_changed, |w, s, _text| {
        // Many files take a moment, so the search waits for a pause in the typing.
        let (weak, state) = (w.as_weak(), Rc::downgrade(&s));
        s.typing.start(TimerMode::SingleShot, Duration::from_millis(150), move || {
            if let (Some(w), Some(s)) = (weak.upgrade(), state.upgrade()) {
                only(&w, &s, &w.get_filter());
            }
        });
    });
    on!(on_turn_to, |w, s, page| turn_to(&w, &s, page));
    on!(on_opened, |w, s, row| {
        let can_open = list(&w, &s).and_then(|l| l.row_data(row.max(0) as usize)).is_some_and(|l| l.can_open);
        if can_open { fold(&w, &s, row, None) } else { show_in_folder(&w, &s) }
    });
    on!(on_fold, |w, s, row, open| fold(&w, &s, row, Some(open)));
    on!(on_moved, |w, s| choose(&w, &s));
    on!(on_show_in_folder, |w, s| show_in_folder(&w, &s));
    Ok(window)
}

/// Asks for a folder without stopping the window.
fn pick(w: &MainWindow, s: &Rc<State>, title: &'static str, use_it: fn(&State, PathBuf)) {
    let (w, s) = (w.clone_strong(), s.clone());
    // This only fails when the window is already closing.
    let _ = slint::spawn_local(async move {
        let picked = rfd::AsyncFileDialog::new().set_title(title).set_parent(&w.window().window_handle()).pick_folder().await;
        if let Some(p) = picked {
            use_it(&s, p.path().into());
            changed(&w, &s);
        }
    });
}

/// A folder that looks synced, lies in the chosen one, and is not left out already.
fn suggestion(s: &State) -> Option<PathBuf> {
    let folder = s.folder.borrow().as_ref().and_then(|f| disk::real(f).ok())?;
    let named: Vec<PathBuf> = s.synced.paths.borrow().iter().filter_map(|p| disk::real(p).ok()).collect();
    s.maybe_synced.borrow().iter().find(|p| p.starts_with(&folder) && !named.iter().any(|n| p.starts_with(n))).cloned()
}
fn refresh(w: &MainWindow, s: &State) {
    w.set_folder(s.folder.borrow().as_deref().map(show).unwrap_or_default());
    let few = |all: &Folders, none: &str, many: &str| match all.shown.row_count() {
        0 => none.into(),
        1 => all.shown.row_data(0).unwrap(),
        n => format!("{n} {many}").into(),
    };
    w.set_backup_text(few(&s.backups, "no backup", "backups"));
    w.set_synced_text(few(&s.synced, "no synced folders", "synced folders"));
    // The list of an emptied part has nothing left to say.
    if s.backups.shown.row_count() == 0 && w.get_part() == Part::Backups || s.synced.shown.row_count() == 0 && w.get_part() == Part::Synced {
        w.set_part(Part::None);
    }
    w.set_maybe_synced(suggestion(s).as_deref().map(show).unwrap_or_default());
}

/// The sentence says what the answers are about. When it changes they would be about something else, so they go.
fn changed(w: &MainWindow, s: &State) {
    refresh(w, s);
    if w.get_phase() != Phase::Working {
        clear(w, s);
        w.set_phase(Phase::Ready);
    }
}
fn clear(w: &MainWindow, s: &State) {
    s.typing.stop();
    s.lists.borrow_mut().clear();
    w.set_lines(ModelRc::default());
    w.set_filter("".into());
    w.set_current(-1);
    choose(w, s);
}

fn stop(s: &State) {
    s.timer.stop();
    if let Some((watch, _)) = s.running.borrow_mut().take() {
        watch.stop();
    }
}
fn start(w: &MainWindow, s: &Rc<State>, allow_same_disk: bool) {
    stop(s);
    let ask = Ask {
        dir: s.folder.borrow().clone(),
        backups: s.backups.paths.borrow().clone(),
        safe: s.synced.paths.borrow().clone(),
        verify: w.get_compare_content(),
        allow_same_disk,
        names: true,
    };
    let watch = Arc::new(Watch::default());
    let (send, receive) = mpsc::channel();
    let theirs = watch.clone();
    std::thread::spawn(move || {
        // Nobody listens any more when it was cancelled.
        let _ = send.send(work(&ask, &theirs));
    });
    clear(w, s);
    w.set_part(Part::None);
    show_progress(w, &watch);
    w.set_phase(Phase::Working);
    *s.running.borrow_mut() = Some((watch, receive));
    let (weak, state) = (w.as_weak(), Rc::downgrade(s));
    s.timer.start(TimerMode::Repeated, Duration::from_millis(100), move || {
        if let (Some(w), Some(s)) = (weak.upgrade(), state.upgrade()) {
            tick(&w, &s);
        }
    });
}
fn work(ask: &Ask, watch: &Arc<Watch>) -> Answer {
    let ready = ask.check()?;
    let Some(report) = ready.run(watch) else { return Ok(None) };
    let mut warnings = ready.warnings.clone();
    if !report.repos.is_empty() && git::program().is_none() {
        warnings.push(format!("{}.", text::sentence(git::MISSING)));
    }
    if !ask.backups.is_empty() && report.backed_up == 0 {
        warnings.push("No file was found in the backup. Is it the right folder?".into());
    }
    let left_out = ask.safe.iter().filter_map(|p| disk::real(p).ok()).collect();
    Ok(Some(Done { found: Found::new(report, ready.root, left_out), warnings, with_backup: !ask.backups.is_empty(), compared: ask.verify }))
}

fn tick(w: &MainWindow, s: &Rc<State>) {
    let answer = match &*s.running.borrow() {
        None => return,
        Some((watch, answer)) => match answer.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return show_progress(w, watch),
            Ok(a) => a,
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("the scan ended by itself, which is a mistake in this program")),
        },
    };
    stop(s);
    match answer {
        Ok(Some(done)) => {
            show_done(w, s, done);
            w.set_phase(Phase::Done);
        }
        Ok(None) => w.set_phase(Phase::Stopped),
        Err(e) => {
            let (why, phase) = match e.downcast::<SameDisk>() {
                Ok(SameDisk(why)) => (why, Phase::Refused),
                Err(e) => (text::sentence(&format!("{e:#}")), Phase::Failed),
            };
            w.set_trouble(why.into());
            w.set_phase(phase);
        }
    }
}

fn show_progress(w: &MainWindow, watch: &Watch) {
    let (repos, done) = (watch.repos.load(Relaxed), watch.repos_done.load(Relaxed));
    let (stage, progress, number) = match repos {
        0 => ("files and folders looked at so far", -1.0, count(watch.files.load(Relaxed), "")),
        _ => ("repositories asked what no server has", done as f32 / repos as f32, format!("{done} of {}", count(repos as u64, ""))),
    };
    w.set_stage(stage.into());
    w.set_progress(progress);
    w.set_number(number.into());
}

fn show_done(w: &MainWindow, s: &State, Done { found, warnings, with_backup, compared }: Done) {
    let answers = [text::secrets(&found), text::work(&found), text::files(&found, with_backup)];
    let [secrets, work, files] = answers.map(|text::Answer(number, text)| (SharedString::from(number), SharedString::from(text)));
    w.set_secrets_number(secrets.0);
    w.set_secrets_text(secrets.1);
    w.set_work_number(work.0);
    w.set_work_text(work.1);
    w.set_files_number(files.0);
    w.set_files_text(files.1);
    w.set_summary(summary(&found, with_backup, compared).into());
    w.set_warning(warnings.join("\n").into());
    w.set_skipped_text(match found.skipped() as u64 {
        0 => "Nothing was skipped".into(),
        n => format!("{} not searched", count(n, "place")).into(),
    });
    let found = Rc::new(found);
    *s.lists.borrow_mut() = PAGES.iter().map(|p| (List::new(&found, found.top(*p)), -1)).collect();
    // The first answer that is not nothing.
    let first = PAGES.iter().zip(s.lists.borrow().iter()).take(3).find(|(_, l)| l.0.row_count() > 0).map(|x| *x.0);
    w.set_page(Page::Secrets);
    turn_to(w, s, first.unwrap_or(Page::Secrets));
}

const PAGES: [Page; 4] = [Page::Secrets, Page::Work, Page::Files, Page::Skipped];
fn number(page: Page) -> usize {
    PAGES.iter().position(|p| *p == page).unwrap()
}
/// Shows another list, and finds back to the row that was current there.
fn turn_to(w: &MainWindow, s: &State, page: Page) {
    {
        let mut lists = s.lists.borrow_mut();
        if let Some(old) = lists.get_mut(number(w.get_page())) {
            old.1 = w.get_current();
        }
        let Some((list, row)) = lists.get(number(page)) else { return };
        w.set_page(page);
        w.set_lines(ModelRc::from(list.clone()));
        w.set_current(*row);
    }
    w.set_nothing(match page {
        Page::Secrets => "No key or secret was found that exists only here.",
        Page::Work => "No git work was found that exists only here.",
        Page::Files => "No other file was found that exists only here.",
        Page::Skipped => "Nothing was skipped, and everything could be read.",
    }.into());
    choose(w, s);
}
fn only(w: &MainWindow, s: &State, text: &str) {
    s.lists.borrow_mut().iter_mut().for_each(|(l, row)| {
        l.only(text);
        *row = -1;
    });
    w.set_current(-1);
    choose(w, s);
}
fn list(w: &MainWindow, s: &State) -> Option<Rc<List>> {
    s.lists.borrow().get(number(w.get_page())).map(|l| l.0.clone())
}
fn fold(w: &MainWindow, s: &State, row: i32, open: Option<bool>) {
    let Some(l) = list(w, s) else { return };
    w.set_current(l.set(row.max(0) as usize, open) as i32);
    choose(w, s);
}
/// Shows the full path of the current row below the list.
fn choose(w: &MainWindow, s: &State) {
    let picked = list(w, s).and_then(|l| {
        let (item, _) = l.rows.borrow().at(usize::try_from(w.get_current()).ok()?)?;
        Some((l.found.path(item)?, l.found.note(item)))
    });
    let (path, note) = picked.map_or((None, String::new()), |(p, n)| (Some(p), n));
    w.set_chosen(path.as_deref().map(show).unwrap_or_default());
    w.set_chosen_note(note.into());
    *s.chosen.borrow_mut() = path;
}
fn show_in_folder(w: &MainWindow, s: &State) {
    if let Some(Err(e)) = s.chosen.borrow().as_deref().map(reveal::reveal) {
        w.set_chosen_note(format!("Could not open the folder: {e}").into());
    }
}
