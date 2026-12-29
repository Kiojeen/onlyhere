//! Drives the real window with real keys, but without a screen: it is drawn into memory.
use super::*;
use onlyhere::{git::Repo, scan::{Group, Key as Secret, Report}};
use slint::{
    PhysicalSize,
    language::ColorScheme,
    platform::{Key, Platform, PlatformError, WindowAdapter, WindowEvent, software_renderer::{MinimalSoftwareWindow, RepaintBufferType}},
};
use std::{fs::{self, File}, time::Instant};

struct Memory(Rc<MinimalSoftwareWindow>, Instant);
impl Platform for Memory {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }
    fn duration_since_start(&self) -> Duration {
        self.1.elapsed()
    }
}

struct Stage {
    gui: Gui,
    dir: tempfile::TempDir,
}
impl Stage {
    fn new(scale: f32) -> Stage {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        // One for each thread, and each test has its own thread.
        slint::platform::set_platform(Box::new(Memory(window.clone(), Instant::now()))).unwrap();
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("home")).unwrap();
        let gui = Gui::new(Some(dir.path().join("home"))).unwrap();
        gui.window.window().dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale });
        window.set_size(PhysicalSize::new((960.0 * scale) as u32, (680.0 * scale) as u32));
        gui.window.show().unwrap();
        Stage { gui, dir }
    }
    fn put(&self, file: &str, text: &str) {
        let file = self.dir.path().join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    fn w(&self) -> &MainWindow {
        &self.gui.window
    }
    fn wait(&self, done: impl Fn(&MainWindow) -> bool) {
        let start = Instant::now();
        while !done(self.w()) {
            assert!(start.elapsed() < Duration::from_secs(60), "it never happened");
            std::thread::sleep(Duration::from_millis(5));
            slint::platform::update_timers_and_animations();
        }
    }
    fn scan(&self) -> Phase {
        self.w().invoke_begin();
        self.wait(|w| w.get_phase() != Phase::Working);
        self.w().get_phase()
    }
    fn press(&self, key: impl Into<SharedString>) {
        // Drawing first, as only then are new parts of the window there.
        let text = key.into();
        self.w().window().take_snapshot().unwrap();
        self.w().window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.w().window().dispatch_event(WindowEvent::KeyReleased { text });
        self.w().window().take_snapshot().unwrap();
    }
    /// The rows of one of the lists.
    fn names(&self, page: Page) -> Vec<String> {
        self.w().invoke_turn_to(page);
        self.w().get_lines().iter().map(|l| l.name.into()).collect()
    }
    fn numbers(&self) -> [String; 3] {
        [self.w().get_secrets_number(), self.w().get_work_number(), self.w().get_files_number()].map(Into::into)
    }
}

#[test]
fn a_scan_shows_what_is_only_here_and_the_keys_walk_through_it() {
    let s = Stage::new(1.0);
    s.put("home/Docs/تقرير المبيعات.pdf", "12345");
    s.put("home/Docs/b.txt", "1");
    s.put("home/.ssh/id_x", "-----BEGIN OPENSSH PRIVATE KEY-----\nvery secret");
    s.put("home/app/node_modules/x", "x");
    assert!(s.scan() == Phase::Done);
    assert_eq!((s.numbers(), s.w().get_skipped_text().as_str()), (["1".into(), "0".into(), "53 B".into()], "1 place not searched"));
    assert_eq!((s.w().get_page(), s.names(Page::Secrets)), (Page::Secrets, vec!["id_x".into()]), "the first answer that is not nothing");

    // From the sentence over the three answers and the filter to the list.
    s.w().invoke_turn_to(Page::Files);
    for _ in 0..20 {
        if s.w().get_current() >= 0 { break }
        s.press(Key::Tab);
    }
    assert_eq!((s.w().get_current(), s.w().get_chosen().as_str()), (0, ""));
    s.press(Key::DownArrow);
    s.press(Key::RightArrow);
    assert_eq!(s.names(Page::Files), ["Your files", "Docs", "\u{200e}تقرير المبيعات.pdf", "b.txt", "Settings and app data", ".ssh"], "the largest first");
    s.press(Key::DownArrow);
    assert_eq!(s.w().get_lines().row_data(2).unwrap().end, "5 B");
    assert!(s.w().get_chosen().ends_with("تقرير المبيعات.pdf"));
    // The other lists do not lose the place in this one.
    s.w().invoke_turn_to(Page::Secrets);
    assert_eq!(s.w().get_current(), -1);
    s.w().invoke_turn_to(Page::Files);
    assert_eq!(s.w().get_current(), 2);
    // The first press goes up to the folder, and the second closes it.
    s.press(Key::LeftArrow);
    s.press(Key::LeftArrow);
    assert_eq!((s.names(Page::Files).len(), s.w().get_current()), (4, 1));
}
#[test]
fn the_filter_waits_for_a_pause_and_then_leaves_what_fits() {
    let s = Stage::new(1.0);
    for f in ["home/a/one.txt", "home/a/two.txt", "home/b/three.txt"] { s.put(f, "x") }
    s.scan();
    let filter = |t: &str| {
        s.w().set_filter(t.into());
        s.w().invoke_filter_changed(t.into());
    };
    filter("TWO");
    assert_eq!(s.names(Page::Files), ["Your files", "a", "b"]);
    s.wait(|_| s.names(Page::Files) == ["Your files", "a", "two.txt"]);
    filter("nothing like it");
    s.wait(|_| s.names(Page::Files).is_empty());
    assert_eq!(s.numbers()[2], "3 B", "the answers are not filtered");
}
#[test]
fn a_backup_on_the_same_disk_is_refused_until_the_person_insists() {
    let s = Stage::new(1.0);
    s.put("home/Docs/a", "a");
    fs::create_dir_all(s.dir.path().join("backup/Docs")).unwrap();
    fs::copy(s.dir.path().join("home/Docs/a"), s.dir.path().join("backup/Docs/a")).unwrap();
    #[cfg(unix)]
    File::options().write(true).open(s.dir.path().join("backup/Docs/a")).unwrap().set_modified(fs::metadata(s.dir.path().join("home/Docs/a")).unwrap().modified().unwrap()).unwrap();
    s.gui.state.backups.add(&s.dir.path().join("backup"));
    refresh(s.w(), &s.gui.state);
    assert!(s.w().get_backup_text().ends_with("backup"));
    assert!(s.scan() == Phase::Refused);
    assert!(s.w().get_trouble().contains("same disk") && !s.w().get_trouble().contains("--allow"));
    s.w().invoke_begin_anyway();
    s.wait(|w| w.get_phase() != Phase::Working);
    assert_eq!((s.numbers(), s.names(Page::Files).len(), s.w().get_warning().as_str()), (["0".into(), "0".into(), "0 B".into()], 0, ""));
    // Without the backup the old answer would be a lie.
    s.w().invoke_remove_backup(0);
    assert!(s.w().get_phase() == Phase::Ready && s.names(Page::Files).is_empty());
    s.scan();
    assert_eq!((s.names(Page::Files), s.w().get_backup_text().as_str()), (vec!["Your files".into(), "Docs".into()], "no backup"));
}
#[test]
fn cancelling_leaves_no_half_result_and_a_missing_folder_is_said() {
    let s = Stage::new(1.0);
    s.put("home/a", "a");
    s.w().invoke_begin();
    s.w().invoke_stop();
    assert!(s.w().get_phase() == Phase::Stopped && s.w().get_lines().row_count() == 0);
    // An answer that comes too late is not shown.
    std::thread::sleep(Duration::from_millis(300));
    slint::platform::update_timers_and_animations();
    assert!(s.w().get_phase() == Phase::Stopped);
    assert!(s.scan() == Phase::Done);
    *s.gui.state.folder.borrow_mut() = Some(s.dir.path().join("gone"));
    assert!(s.scan() == Phase::Failed && s.w().get_trouble().contains("Cannot open"));
}
#[test]
fn a_folder_called_synced_is_left_out_and_listed() {
    let s = Stage::new(1.0);
    s.put("home/Cloud/a", "a");
    s.put("home/b/c", "c");
    let cloud = disk::real(&s.dir.path().join("home/Cloud")).unwrap();
    *s.gui.state.maybe_synced.borrow_mut() = vec![cloud];
    refresh(s.w(), &s.gui.state);
    // Only suggested, so it still counts.
    s.scan();
    assert_eq!(s.names(Page::Files), ["Your files", "Cloud", "b"]);
    s.w().invoke_add_maybe_synced();
    assert_eq!(s.w().get_maybe_synced(), "");
    s.scan();
    assert_eq!(s.names(Page::Files), ["Your files", "b"]);
    assert_eq!(s.names(Page::Skipped), ["Left out, as you said it is kept elsewhere", "Cloud"]);
}

/// A made-up computer. The paths need not exist, as nothing is read any more once the result is there.
fn made_up() -> (PathBuf, Report) {
    let root = PathBuf::from(if cfg!(windows) { r"C:\Users\me" } else { "/home/me" });
    let at = |p: &str| root.join(p.replace('/', std::path::MAIN_SEPARATOR_STR));
    let mb = 1_000_000;
    let group = |name: &str, app, files: &[(&str, u64)]| Group {
        path: at(name),
        files: files.len() as u64,
        bytes: files.iter().map(|f| f.1).sum(),
        app,
        names: files.iter().map(|f| at(&format!("{name}/{}", f.0))).collect(),
        sizes: files.iter().map(|f| f.1).collect(),
    };
    let key = |p: &str, what| Secret { path: at(p), what };
    let repo = |p: &str| Repo { path: at(p), ..Default::default() };
    let report = Report {
        keys: vec![key(".ssh/id_ed25519", "SSH private key"), key("Documents/كلمات المرور.kdbx", "password database"), key("Projects/prayer-times/app/release.jks", "Android signing key"), key("Projects/shop/.env", "settings with secrets")],
        repos: vec![
            Repo { no_server: Some("no remote"), commits: 48, files: vec!["src/main.rs".into(), "notes.md".into()], ..repo("Projects/prayer-times") },
            Repo { commits: 3, branches: vec!["new-checkout".into()], stashes: 1, ..repo("Projects/shop") },
            Repo { files: vec!["مسودة المقال.md".into()], ignored: vec!["data/".into()], ..repo("Projects/blog") },
            repo("Projects/dotfiles"),
            repo("Projects/website"),
        ],
        safe_repos: 2,
        groups: vec![
            group("Pictures", false, &[("رحلة الصيف/IMG_0412.jpg", 9 * mb), ("رحلة الصيف/IMG_0413.jpg", 8 * mb), ("scan.tiff", 41 * mb)]),
            group("Documents", false, &[("تقرير المبيعات 2024 (1).pdf", 3 * mb), ("العائلة/شهادة الميلاد.pdf", 2 * mb), ("Thesis/final draft.docx", 6 * mb), ("كلمات المرور.kdbx", 41_000), ("budget.xlsx", 310_000)]),
            group("Desktop", false, &[("ideas.txt", 2_100)]),
            group("AppData/Roaming/Notes", true, &[("notes.db", 12 * mb), ("settings.json", 900)]),
        ],
        backed_up: 18_204,
        skipped: vec![at("AppData/Local/Temp"), at("AppData/Local/Browser/User Data/Default/Cache"), at("Projects/website/node_modules")],
        not_seen: vec![at("Games")],
        ..Default::default()
    };
    (root, report)
}

/// Draws the window with made-up files. Writes the pictures when ONLYHERE_SHOTS names a folder.
#[test]
fn every_page_can_be_drawn_in_light_and_dark() {
    let shots = std::env::var_os("ONLYHERE_SHOTS").map(PathBuf::from);
    let s = Stage::new(if shots.is_some() { 1.5 } else { 1.0 });
    let w = s.w();
    let draw = |name: &str| {
        for (scheme, end) in [(ColorScheme::Light, "light"), (ColorScheme::Dark, "dark")] {
            w.global::<Look>().invoke_use_colors(scheme);
            // The colours take a moment to change.
            for _ in 0..if shots.is_some() { 12 } else { 1 } {
                std::thread::sleep(Duration::from_millis(30));
                slint::platform::update_timers_and_animations();
                w.window().take_snapshot().unwrap();
            }
            let picture = w.window().take_snapshot().unwrap();
            assert!(picture.as_bytes().chunks(4).any(|p| p != &picture.as_bytes()[..4]), "{name}: empty");
            let Some(to) = &shots else { continue };
            fs::create_dir_all(to).unwrap();
            let mut png = png::Encoder::new(File::create(to.join(format!("{name}-{end}.png"))).unwrap(), picture.width(), picture.height());
            png.set_color(png::ColorType::Rgb);
            png.set_compression(png::Compression::High);
            let rgb: Vec<u8> = picture.as_bytes().chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
            png.write_header().unwrap().write_image_data(&rgb).unwrap();
        }
    };
    let (root, report) = made_up();
    let state = &s.gui.state;
    *state.folder.borrow_mut() = Some(root.clone());
    *state.maybe_synced.borrow_mut() = vec![];
    refresh(w, state);
    draw("1-start");
    state.backups.add(Path::new(if cfg!(windows) { r"E:\نسخة احتياطية" } else { "/media/me/نسخة احتياطية" }));
    refresh(w, state);
    w.set_maybe_synced(root.join("OneDrive").to_string_lossy().as_ref().into());
    draw("2-backup");
    w.set_part(Part::Backups);
    draw("3-change-backup");
    w.set_part(Part::None);
    state.synced.add(&root.join("OneDrive"));
    refresh(w, state);

    show_done(w, state, Done { found: Found::new(report, root.clone(), vec![root.join("OneDrive")]), warnings: vec![], with_backup: true, compared: false });
    w.set_phase(Phase::Done);
    draw("4-secrets");
    let go = |page, name: &str, open: bool| {
        let row = s.names(page).iter().position(|n| n.contains(name)).unwrap() as i32;
        if open { fold(w, state, row, Some(true)) } else { w.set_current(row) }
        choose(w, state);
    };
    go(Page::Work, "prayer-times", true);
    draw("5-git");
    go(Page::Files, "Documents", true);
    go(Page::Files, "تقرير", false);
    draw("6-files");
    go(Page::Skipped, "Ignored", false);
    w.set_warning("E:\\ is on a network drive, and it cannot be checked which disk that is. Make sure yourself that the backup is on another disk.".into());
    draw("7-not-searched");
    w.set_warning("".into());
    w.invoke_turn_to(Page::Files);
    w.set_filter("المبيعات".into());
    only(w, state, "المبيعات");
    draw("8-filter");
    w.set_filter("xyz".into());
    only(w, state, "xyz");
    draw("9-no-match");
    show_done(w, state, Done { found: Found::new(Report { backed_up: 40, ..Default::default() }, root.clone(), vec![]), warnings: vec![], with_backup: true, compared: true });
    w.set_filter("".into());
    draw("10-nothing");
    let watch = Watch::default();
    watch.repos.store(12, Relaxed);
    watch.repos_done.store(5, Relaxed);
    show_progress(w, &watch);
    w.set_phase(Phase::Working);
    draw("11-working");
    w.set_trouble(r"D:\Backup is on the same disk (disk 0) as C:\Users\me. It would be lost too, so it is not a backup.".into());
    w.set_phase(Phase::Refused);
    draw("12-refused");
    w.set_phase(Phase::Stopped);
    draw("13-cancelled");
    w.set_trouble("Cannot open F:\\: The system cannot find the path specified.".into());
    w.set_phase(Phase::Failed);
    draw("14-failed");
    // The smallest window, with names that do not fit.
    let scale = w.window().scale_factor();
    w.window().set_size(PhysicalSize::new((820.0 * scale) as u32, (560.0 * scale) as u32));
    let long = root.join("OneDrive - Company with a Very Long Name").join("مشاريع").join("a folder with a name that nobody would type").join("2024");
    *state.folder.borrow_mut() = Some(long.clone());
    state.backups.add(&long);
    refresh(w, state);
    w.set_phase(Phase::Ready);
    draw("15-narrow-start");
    show_done(w, state, Done { found: Found::new(made_up().1, root.clone(), vec![]), warnings: vec![], with_backup: false, compared: false });
    w.set_files_number("999 GB".into());
    w.set_files_text("1,234,567 files outside git".into());
    w.set_phase(Phase::Done);
    draw("16-narrow-results");
}
