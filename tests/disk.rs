use std::{fs, path::Path, process::Command};
use tempfile::{TempDir, tempdir};

struct World { dir: TempDir }
impl World {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        fs::create_dir_all(dir.path().join("home")).unwrap();
        fs::create_dir_all(dir.path().join("backup")).unwrap();
        World { dir }
    }
    fn at(&self, p: &str) -> std::path::PathBuf { self.dir.path().canonicalize().unwrap().join(p) }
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
    fn run(&self, args: &[&str]) -> serde_json::Value {
        let out = Command::new(env!("CARGO_BIN_EXE_onlyhere")).arg(self.at("home")).args(["--json", "--allow-same-disk"]).args(args)
            .env("HOME", self.at("home")).env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn backup(&self) -> String { self.at("backup").display().to_string() }
    fn copy_all(&self) {
        assert!(Command::new("cp").arg("-a").arg(self.at("home/.")).arg(self.at("backup")).status().unwrap().success());
    }
}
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
    assert_eq!(r["repos"][0]["files"], serde_json::json!(["a.txt", "sub/new file ü.txt"]));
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
    let repo = |n: &str| r["repos"].as_array().unwrap().iter().find(|x| x["path"].as_str().unwrap().ends_with(n)).unwrap().clone();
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
    assert_eq!(r["repos"][0]["ignored"], serde_json::json!(["app/", "data/"]));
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
    std::os::unix::fs::symlink(w.at("home/Docs/linked"), w.at("backup/Docs/linked")).unwrap();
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
    let run = format!("touch {}; cat", trap.display());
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
    let out = Command::new(env!("CARGO_BIN_EXE_onlyhere")).arg(w.at("home")).arg("--backup").arg(w.at("backup")).output().unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("same disk"));
}
#[test]
fn tells_servers_from_folders() {
    use onlyhere::git::on_this_computer as here;
    for u in ["https://github.com/a/b", "git@github.com:a/b", "ssh://me@host:22/x", "host:x"] { assert!(!here(u), "{u}"); }
    for u in ["/srv/x", "../x", "x", "file:///x", "http://localhost:3000/x", "./a:b", "ssh://git@127.0.0.1/x"] { assert!(here(u), "{u}"); }
}
