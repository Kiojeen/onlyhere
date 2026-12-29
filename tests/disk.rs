use onlyhere::disk::{plain, real};
use std::{fs, path::{Path, PathBuf}, process::Command};
use tempfile::{TempDir, tempdir};

struct World { dir: TempDir }
impl World {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        fs::create_dir_all(dir.path().join("home")).unwrap();
        fs::create_dir_all(dir.path().join("backup")).unwrap();
        World { dir }
    }
    fn at(&self, p: &str) -> PathBuf { plain(&real(self.dir.path()).unwrap().join(p)) }
    fn put(&self, p: &str, text: &str) {
        let f = self.at(p);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, text).unwrap();
    }
    fn git(&self, dir: &str, args: &[&str]) {
        let ok = Command::new("git").arg("-C").arg(self.at(dir)).args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "protocol.file.allow=always", "-c", "commit.gpgsign=false"]).args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
        assert!(ok.status.success(), "{args:?}: {}", String::from_utf8_lossy(&ok.stderr));
    }
    /// A repository whose remote looks like a server, with everything pushed.
    fn pushed(&self, name: &str) {
        self.put(&format!("home/{name}/a.txt"), "a");
        self.git(&format!("home/{name}"), &["init", "-qb", "main"]);
        self.git(&format!("home/{name}"), &["add", "."]);
        self.git(&format!("home/{name}"), &["commit", "-qm", "1"]);
        self.git(&format!("home/{name}"), &["remote", "add", "origin", "https://example.com/x.git"]);
        self.git(&format!("home/{name}"), &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    }
    /// The program with a made-up home, so that nothing of the real one is read.
    fn tool(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_onlyhere"));
        for var in ["HOME", "USERPROFILE"] { c.env(var, self.at("home")); }
        for var in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial", "XDG_CONFIG_HOME", "HOMEDRIVE", "HOMEPATH"] { c.env_remove(var); }
        c
    }
    fn run(&self, args: &[&str]) -> serde_json::Value {
        let out = self.tool().arg(self.at("home")).args(["--json", "--allow-same-disk"]).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn backup(&self) -> String { self.at("backup").display().to_string() }
    fn copy_all(&self) {
        self.copy_to("backup");
    }
    /// A copy that keeps the time of every file.
    fn copy_to(&self, to: &str) {
        fs::create_dir_all(self.at(to)).unwrap();
        #[cfg(unix)]
        assert!(Command::new("cp").arg("-a").arg(self.at("home/.")).arg(self.at(to)).status().unwrap().success());
        #[cfg(windows)]
        copy(&self.at("home"), &self.at(to));
    }
}
#[cfg(windows)]
fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap().flatten() {
        let to = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() { copy(&e.path(), &to) } else { fs::copy(e.path(), to).map(drop).unwrap() }
    }
}
fn shift(file: &Path, seconds: i64) {
    let f = fs::File::options().write(true).open(file).unwrap();
    let t = f.metadata().unwrap().modified().unwrap();
    let by = std::time::Duration::from_secs(seconds.unsigned_abs());
    f.set_modified(if seconds < 0 { t - by } else { t + by }).unwrap();
}
/// The names in a list of the report, with `/` on every system.
fn names(v: &serde_json::Value) -> Vec<String> { v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().replace('\\', "/")).collect() }
fn loose(v: &serde_json::Value) -> u64 { v["groups"].as_array().unwrap().iter().map(|g| g["files"].as_u64().unwrap()).sum() }
fn has(v: &serde_json::Value, end: &str) -> bool { v.as_array().unwrap().iter().any(|x| Path::new(x.as_str().or(x["path"].as_str()).unwrap()).ends_with(end)) }

#[test]
fn a_pushed_repository_is_safe_and_each_kind_of_local_work_is_not() {
    let w = World::new();
    w.pushed("p");
    let r = w.run(&[]);
    assert_eq!((&r["safe_repos"], loose(&r)), (&1.into(), 0));

    w.put("home/p/a.txt", "changed");
    w.put("home/p/sub/new file ü.txt", "n");
    let r = w.run(&[]);
    assert_eq!(names(&r["repos"][0]["files"]), ["a.txt", "sub/new file ü.txt"]);
    w.git("home/p", &["stash", "-q", "-u"]);
    w.put("home/p/a.txt", "again");
    w.git("home/p", &["stash", "-q"]);
    let r = w.run(&[]);
    assert_eq!((&r["repos"][0]["stashes"], &r["repos"][0]["commits"]), (&2.into(), &0.into()));
    assert_eq!(r["safe_repos"], 0);
}
#[test]
fn unpushed_branches_count_even_when_not_checked_out() {
    let w = World::new();
    w.pushed("p");
    w.git("home/p", &["checkout", "-qb", "idea"]);
    w.git("home/p", &["commit", "-q", "--allow-empty", "-m", "2"]);
    w.git("home/p", &["checkout", "-q", "main"]);
    let r = w.run(&[]);
    assert_eq!((&r["repos"][0]["commits"], &r["repos"][0]["branches"]), (&1.into(), &serde_json::json!(["idea"])));
    // Work on no branch at all.
    w.git("home/p", &["checkout", "-q", "--detach"]);
    w.git("home/p", &["commit", "-q", "--allow-empty", "-m", "3"]);
    assert_eq!(w.run(&[])["repos"][0]["commits"], 2);
}
#[test]
fn a_remote_on_this_computer_is_no_server() {
    let w = World::new();
    w.put("home/p/a", "a");
    w.git("home/p", &["init", "-qb", "main"]);
    w.git("home/p", &["add", "."]);
    w.git("home/p", &["commit", "-qm", "1"]);
    assert_eq!(w.run(&[])["repos"][0]["no_server"], "no remote");
    w.git("home", &["clone", "-q", "--bare", "p", "store.git"]);
    w.git("home/p", &["remote", "add", "origin", "../store.git"]);
    w.git("home/p", &["push", "-q", "origin", "main"]);
    let r = w.run(&[]);
    let repo = |n: &str| r["repos"].as_array().unwrap().iter().find(|x| names(&serde_json::json!([x["path"]]))[0].ends_with(n)).unwrap().clone();
    assert_eq!((&repo("/p")["commits"], r["safe_repos"].as_u64()), (&1.into(), Some(0)));
    assert_eq!(repo("/store.git")["commits"], 1);
}
#[test]
fn worktrees_and_nested_repositories_are_each_checked() {
    let w = World::new();
    w.pushed("p");
    w.git("home/p", &["worktree", "add", "-qb", "side", "../side"]);
    w.git("home/side", &["commit", "-q", "--allow-empty", "-m", "2"]);
    w.put("home/side/note", "n");
    w.pushed("p/inner");
    w.put("home/p/inner/x", "x");
    let r = w.run(&[]);
    assert_eq!(r["repos"].as_array().unwrap().iter().map(|x| x["commits"].as_u64().unwrap()).sum::<u64>(), 1);
    assert_eq!(r["repos"].as_array().unwrap().iter().map(|x| x["files"].as_array().unwrap().len()).sum::<usize>(), 2);
}
#[test]
fn secrets_are_listed_unless_git_or_a_backup_has_them() {
    let w = World::new();
    w.put("home/.ssh/id_x", "-----BEGIN OPENSSH PRIVATE KEY-----\n");
    w.put("home/.ssh/known_hosts", "h");
    w.pushed("p");
    w.put("home/p/.gitignore", ".env\n*.jks\nnode_modules\ndata/\n");
    w.put("home/p/.env", "A=1");
    w.put("home/p/.env.example", "A=");
    w.put("home/p/app/release.jks", "k");
    w.put("home/p/node_modules/x/test.jks", "k");
    w.put("home/p/data/one", "1");
    let r = w.run(&[]);
    assert_eq!(r["keys"].as_array().unwrap().len(), 3, "{}", r["keys"]);
    assert!(has(&r["keys"], ".ssh/id_x") && has(&r["keys"], "p/.env") && has(&r["keys"], "app/release.jks"));
    assert_eq!(names(&r["repos"][0]["ignored"]), ["app/", "data/"]);
    w.git("home/p", &["add", "-f", ".env"]);
    w.git("home/p", &["commit", "-qm", "2"]);
    assert_eq!(w.run(&[])["keys"].as_array().unwrap().len(), 2);
    w.copy_all();
    let r = w.run(&["--backup", &w.backup()]);
    assert!(r["keys"].as_array().unwrap().is_empty());
}
#[test]
fn a_backup_counts_only_when_the_copy_is_current() {
    let w = World::new();
    for n in ["same", "grown", "newer", "linked", "gone", "rotten"] { w.put(&format!("home/Docs/{n}"), "12345"); }
    w.copy_all();
    w.put("home/Docs/grown", "123456");
    w.put("home/Docs/newer", "54321");
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    fs::File::options().write(true).open(w.at("home/Docs/newer")).unwrap().set_modified(later).unwrap();
    fs::remove_file(w.at("backup/Docs/gone")).unwrap();
    fs::remove_file(w.at("backup/Docs/linked")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(w.at("home/Docs/linked"), w.at("backup/Docs/linked")).unwrap();
    // Windows allows this only to some users. Without it the file is simply gone, which counts the same.
    #[cfg(windows)]
    let _ = std::os::windows::fs::symlink_file(w.at("home/Docs/linked"), w.at("backup/Docs/linked"));
    let time = fs::metadata(w.at("backup/Docs/rotten")).unwrap().modified().unwrap();
    w.put("backup/Docs/rotten", "1x345");
    fs::File::options().write(true).open(w.at("backup/Docs/rotten")).unwrap().set_modified(time).unwrap();
    let r = w.run(&["--backup", &w.backup()]);
    assert_eq!((loose(&r), r["backed_up"].as_u64()), (4, Some(2)), "{r:#}");
    let r = w.run(&["--backup", &w.backup(), "--verify"]);
    assert_eq!((loose(&r), r["backed_up"].as_u64()), (5, Some(1)));
}
#[test]
fn a_repository_in_the_backup_counts_as_far_as_it_reaches() {
    let w = World::new();
    w.put("home/p/a", "a");
    w.git("home/p", &["init", "-qb", "main"]);
    w.git("home/p", &["add", "."]);
    w.git("home/p", &["commit", "-qm", "1"]);
    w.put("home/p/a", "b");
    w.git("home/p", &["stash", "-q"]);
    w.copy_all();
    let r = w.run(&["--backup", &w.backup()]);
    assert_eq!(r["safe_repos"], 1, "{r:#}");
    w.git("home/p", &["commit", "-q", "--allow-empty", "-m", "2"]);
    let r = w.run(&["--backup", &w.backup()]);
    assert_eq!((&r["repos"][0]["commits"], &r["repos"][0]["stashes"]), (&1.into(), &0.into()));
    // A broken backup protects nothing.
    fs::remove_dir_all(w.at("backup/p/.git/objects")).unwrap();
    let r = w.run(&["--backup", &w.backup()]);
    assert_eq!(r["repos"][0]["commits"], 2);
}
#[test]
fn what_can_be_rebuilt_is_skipped_but_lookalikes_are_not() {
    let w = World::new();
    for f in [".cache/x", ".local/share/Trash/files/x", "app/node_modules/x", "rs/target/debug/x", ".config/browser/Default/Cache/x"] { w.put(&format!("home/{f}"), "x"); }
    w.put("home/rs/Cargo.toml", "");
    w.put("home/Photos/target/me.jpg", "x");
    w.put("home/Photos/Cache/me.jpg", "x");
    w.put("home/Photos/build/me.jpg", "x");
    let r = w.run(&[]);
    assert_eq!((loose(&r), r["skipped"].as_array().unwrap().len()), (4, 5), "{r:#}");
}
#[test]
fn programs_named_by_a_repository_never_run_and_nothing_is_written() {
    let w = World::new();
    w.pushed("p");
    let trap = w.at("ran");
    let run = format!("touch '{}'; cat", trap.display().to_string().replace('\\', "/"));
    w.put("home/p/.gitattributes", "* filter=evil diff=evil\n");
    for (k, v) in [("filter.evil.clean", run.as_str()), ("filter.evil.process", &run), ("filter.evil.required", "true"), ("core.fsmonitor", &run), ("diff.evil.textconv", &run)] { w.git("home/p", &["config", k, v]); }
    w.put("home/p/a.txt", "b");
    let index = fs::metadata(w.at("home/p/.git/index")).unwrap().modified().unwrap();
    let r = w.run(&[]);
    assert!(has(&r["repos"][0]["files"], "a.txt"), "{r:#}");
    assert!(!trap.exists());
    assert_eq!(fs::metadata(w.at("home/p/.git/index")).unwrap().modified().unwrap(), index);
}
#[test]
fn hidden_changes_and_broken_repositories_are_not_called_safe() {
    let w = World::new();
    w.pushed("p");
    w.git("home/p", &["update-index", "--assume-unchanged", "a.txt"]);
    w.put("home/q/.git/HEAD", "broken");
    let r = w.run(&[]);
    assert_eq!((r["safe_repos"].as_u64(), r["repos"].as_array().unwrap().len()), (Some(0), 2), "{r:#}");
    // Broken inside a good one: the good one must not answer for it.
    w.put("home/p/deep/.git/HEAD", "broken");
    assert_eq!(w.run(&[])["repos"].as_array().unwrap().iter().filter(|x| x["problem"].is_string()).count(), 2);
}
#[test]
fn a_worktree_without_its_repository_is_counted_as_loose_files() {
    let w = World::new();
    w.put("home/w/.git", "gitdir: /nowhere/.git/worktrees/w\n");
    w.put("home/w/code.rs", "x");
    assert_eq!(loose(&w.run(&[])), 2);
}
#[test]
fn a_backup_on_the_same_disk_is_refused() {
    let w = World::new();
    let out = w.tool().arg(w.at("home")).arg("--backup").arg(w.at("backup")).output().unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("same disk"));
}
#[test]
fn tells_servers_from_folders() {
    use onlyhere::git::on_this_computer as here;
    for u in ["https://github.com/a/b", "git@github.com:a/b", "ssh://me@host:22/x", "host:x"] { assert!(!here(u), "{u}"); }
    for u in ["/srv/x", "../x", "x", "file:///x", "http://localhost:3000/x", "./a:b", "ssh://git@127.0.0.1/x"] { assert!(here(u), "{u}"); }
}
#[test]
fn a_linked_folder_in_the_backup_or_out_of_the_tree_is_not_followed() {
    let w = World::new();
    w.put("home/Docs/a", "a");
    w.put("elsewhere/b", "b");
    link_dir(&w.at("home/Docs"), &w.at("backup/Docs"));
    link_dir(&w.at("elsewhere"), &w.at("home/out"));
    link_dir(&w.at("home/Docs"), &w.at("home/Documents and Settings"));
    let r = w.run(&["--backup", &w.backup()]);
    assert_eq!((loose(&r), r["backed_up"].as_u64()), (1, Some(0)), "{r:#}");
    assert_eq!(r["not_seen"].as_array().unwrap().len(), 1);
    assert!(has(&r["not_seen"], "out"));
}
#[cfg(unix)]
fn link_dir(to: &Path, at: &Path) { std::os::unix::fs::symlink(to, at).unwrap() }
#[cfg(windows)]
fn link_dir(to: &Path, at: &Path) { assert!(Command::new("cmd").args(["/c", "mklink", "/J"]).arg(at).arg(to).output().unwrap().status.success()) }
#[test]
fn a_backup_may_hold_the_folder_the_user_or_the_whole_path() {
    let w = World::new();
    w.put("home/Docs/a", "a");
    let whole = w.at("home").components().filter_map(|c| match c { std::path::Component::Normal(n) => Some(n.to_str().unwrap().to_owned()), _ => None }).collect::<Vec<_>>().join("/");
    let mut layouts = vec!["".to_string(), "home".into(), whole.clone()];
    if cfg!(windows) { layouts.push(format!("{}/{whole}", w.at("").display().to_string().chars().next().unwrap())); }
    for layout in layouts {
        w.copy_to(&format!("backup/{layout}"));
        assert_eq!(w.run(&["--backup", &w.backup()])["backed_up"], 1, "{layout}");
        fs::remove_dir_all(w.at("backup")).unwrap();
        fs::create_dir(w.at("backup")).unwrap();
    }
}
#[test]
fn a_time_shifted_by_whole_hours_counts_only_with_equal_content() {
    let w = World::new();
    for n in ["same", "other", "minutes"] { w.put(&format!("home/Docs/{n}"), "12345"); }
    w.copy_all();
    w.put("backup/Docs/other", "54321");
    let t = fs::metadata(w.at("home/Docs/other")).unwrap().modified().unwrap();
    fs::File::options().write(true).open(w.at("backup/Docs/other")).unwrap().set_modified(t).unwrap();
    for (n, by) in [("same", 3600), ("other", -3600), ("minutes", 1800)] { shift(&w.at(&format!("backup/Docs/{n}")), by); }
    let r = w.run(&["--backup", &w.backup()]);
    assert_eq!((loose(&r), r["backed_up"].as_u64()), (2, Some(1)), "{r:#}");
}
#[test]
fn a_copy_that_leans_on_the_original_protects_nothing() {
    let w = World::new();
    // The main repository is outside the folder that is searched, so only the worktree can report its commits.
    fs::create_dir_all(w.at("main")).unwrap();
    w.git("main", &["init", "-qb", "main"]);
    w.git("main", &["commit", "-q", "--allow-empty", "-m", "1"]);
    w.git("main", &["worktree", "add", "-qb", "side", "../home/side"]);
    w.copy_all();
    let r = w.run(&["--backup", &w.backup()]);
    assert_eq!((r["safe_repos"].as_u64(), &r["repos"][0]["commits"]), (Some(0), &1.into()), "{r:#}");

    let w = World::new();
    w.put("home/p/a", "a");
    w.git("home/p", &["init", "-qb", "main"]);
    w.git("home/p", &["add", "."]);
    w.git("home/p", &["commit", "-qm", "1"]);
    w.git("backup", &["clone", "-q", "--shared", w.at("home/p").to_str().unwrap(), "p"]);
    assert_eq!(w.run(&["--backup", &w.backup()])["repos"][0]["commits"], 1);
}
#[test]
fn thousands_of_tags_in_the_backup_are_no_problem() {
    let w = World::new();
    w.put("home/p/a", "a");
    w.git("home/p", &["init", "-qb", "main"]);
    w.git("home/p", &["add", "."]);
    w.git("home/p", &["commit", "-qm", "1"]);
    // Each tag is a commit of its own, so that every one has to be named.
    let head = Command::new("git").arg("-C").arg(w.at("home/p")).args(["rev-parse", "HEAD^{tree}"]).output().unwrap();
    let tree = String::from_utf8(head.stdout).unwrap();
    let import: String = (0..2000).map(|i| format!("commit refs/tags/t{i}\ncommitter t <t@t> {} +0000\ndata 1\nx\nM 040000 {} \n\n", 1_000_000 + i, tree.trim())).collect();
    fs::write(w.at("import"), import.replace(" \n\n", " \"\"\n\n")).unwrap();
    let ok = Command::new("git").arg("-C").arg(w.at("home/p")).args(["fast-import", "--quiet"]).stdin(fs::File::open(w.at("import")).unwrap()).output().unwrap();
    assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
    assert_eq!(w.run(&[])["repos"][0]["commits"], 2001);
    w.copy_all();
    let r = w.run(&["--backup", &w.backup()]);
    assert_eq!(r["safe_repos"], 1, "{r:#}");
}
#[test]
fn a_filter_with_a_name_that_cannot_be_switched_off_stops_the_check() {
    let w = World::new();
    w.pushed("p");
    w.put("home/p/.git/info/attributes", "* filter=a=b\n");
    w.git("home/p", &["config", "filter.a=b.clean", "touch ran; cat"]);
    // The same size, so that git has to look inside.
    w.put("home/p/a.txt", "b");
    let r = w.run(&[]);
    assert!(r["repos"][0]["problem"].as_str().unwrap().contains("switched off"), "{r:#}");
    assert!(!w.at("home/p/ran").exists());
}
#[test]
fn settings_kept_for_one_worktree_run_nothing_either() {
    let w = World::new();
    w.pushed("p");
    w.git("home/p", &["config", "extensions.worktreeConfig", "true"]);
    w.git("home/p", &["config", "--worktree", "filter.evil.clean", "touch ran; cat"]);
    w.put("home/p/.git/info/attributes", "* filter=evil\n");
    w.put("home/p/a.txt", "b");
    assert!(has(&w.run(&[])["repos"][0]["files"], "a.txt"));
    assert!(!w.at("home/p/ran").exists());
}
#[test]
fn without_git_no_repository_is_called_pushed() {
    let w = World::new();
    w.pushed("p");
    // Windows sets ProgramFiles again for every new program, as long as it knows ProgramW6432.
    let out = w.tool().arg(w.at("home")).arg("--json").env("PATH", w.at("backup")).env_remove("ProgramW6432").env("ProgramFiles", w.at("none")).env("LOCALAPPDATA", w.at("none")).output().unwrap();
    let r: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    if cfg!(target_os = "macos") { return } // Homebrew's folders are searched as well.
    assert_eq!(r["safe_repos"], 0);
    assert!(r["repos"][0]["problem"].as_str().unwrap().contains("git was not found") && String::from_utf8_lossy(&out.stderr).contains("git was not found"));
}
#[test]
fn a_name_that_is_not_text_is_counted_and_does_not_break_the_report() {
    let w = World::new();
    #[cfg(unix)]
    let name: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(b"a\xff.txt".to_vec());
    #[cfg(windows)]
    let name: std::ffi::OsString = std::os::windows::ffi::OsStringExt::from_wide(&[0x61, 0xd800, 0x2e]);
    fs::create_dir(w.at("home/Docs")).unwrap();
    // Some file systems refuse such a name.
    if fs::write(real(&w.at("home/Docs")).unwrap().join(name), "x").is_err() { return }
    let r = w.run(&[]);
    assert_eq!((loose(&r), r["groups"][0]["names"].as_array().unwrap().len()), (1, 1));
}
#[test]
fn a_path_longer_than_windows_likes_is_still_checked() {
    let w = World::new();
    let deep = format!("home/Docs/{}", ["a very long folder name to get past the limit"; 8].join("/"));
    let inside = real(&w.at("home")).unwrap().join(deep.strip_prefix("home/").unwrap());
    fs::create_dir_all(&inside).unwrap();
    fs::write(inside.join("id.pem"), "-----BEGIN PRIVATE KEY-----\n").unwrap();
    let r = w.run(&[]);
    assert_eq!((loose(&r), r["keys"].as_array().unwrap().len()), (1, 1));
    w.copy_all();
    assert_eq!(w.run(&["--backup", &w.backup()])["backed_up"], 1);
}
#[test]
fn a_search_can_be_stopped() {
    let w = World::new();
    w.put("home/a", "a");
    let ready = onlyhere::ask::Ask { dir: Some(w.at("home")), ..Default::default() }.check().unwrap();
    let watch: std::sync::Arc<onlyhere::watch::Watch> = Default::default();
    assert!(ready.run(&watch).is_some());
    watch.stop();
    assert!(ready.run(&watch).is_none());
}
#[cfg(windows)]
mod windows {
    use super::*;
    #[test]
    fn app_data_is_searched_without_its_caches_and_grouped_by_program() {
        let w = World::new();
        for f in ["AppData/Local/Temp/x", "AppData/Local/Browser/User Data/Default/Cache/x", "AppData/Roaming/Notes/notes.db", "AppData/Local/Packages/Linux_1/LocalState/ext4.vhdx"] { w.put(&format!("home/{f}"), "x"); }
        w.put("home/AppData/Roaming/gnupg/private-keys-v1.d/A1.key", "(private-key");
        w.put("home/.android/debug.keystore", "k");
        let r = w.run(&[]);
        assert_eq!((loose(&r), r["skipped"].as_array().unwrap().len(), r["keys"].as_array().unwrap().len()), (4, 2, 2), "{r:#}");
        assert!(r["groups"].as_array().unwrap().iter().all(|g| g["app"] == true));
        assert!(r["groups"].as_array().unwrap().iter().any(|g| g["path"].as_str().unwrap().ends_with(r"AppData\Roaming\Notes")));
    }
    #[test]
    fn paths_are_shown_as_people_write_them_and_capitals_do_not_matter() {
        let w = World::new();
        w.put("home/Docs/a", "a");
        w.copy_all();
        let out = w.tool().arg(w.at("home").to_str().unwrap().to_uppercase()).args(["--allow-same-disk", "--json", "--backup"]).arg(w.backup().to_lowercase()).output().unwrap();
        let r: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(r["backed_up"], 1);
        let out = w.tool().arg("--all").output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(text.contains(r"~\Docs") && !text.contains(r"\\?\"), "{text}");
    }
    #[test]
    fn a_file_marked_offline_is_not_opened_and_not_called_safe() {
        let w = World::new();
        w.put("home/Docs/a.pem", "no key in here");
        w.pushed("p");
        w.put("home/p/b", "b");
        for f in ["home/Docs/a.pem", "home/p/b"] { assert!(Command::new("attrib").arg("+o").arg(w.at(f)).status().unwrap().success()); }
        let r = w.run(&[]);
        // It would not be a key if its content had been looked at.
        assert_eq!((loose(&r), r["keys"].as_array().unwrap().len(), r["safe_repos"].as_u64()), (1, 1, Some(0)), "{r:#}");
        assert!(r["repos"][0]["problem"].as_str().unwrap().contains("cloud"));
    }
    #[test]
    fn windows_paths_are_folders_and_not_servers() {
        use onlyhere::git::on_this_computer as here;
        for u in [r"C:\code\x.git", "C:/code/x.git", "d:x", r"\\localhost\code", "//127.0.0.1/code", r"\\wsl.localhost\Ubuntu\x", "file:///C:/x", r"..\x"] { assert!(here(u), "{u}"); }
        for u in [r"\\nas\code\x.git", "//nas/code/x.git", "git@github.com:a/b", "https://github.com/a/b"] { assert!(!here(u), "{u}"); }
    }
}
