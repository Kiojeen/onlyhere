//! Asks git what a repository holds that no server has. Only local, read-only questions.
use crate::{backup::Backups, disk, plural, rules, shown, watch::Watch};
use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
};

#[derive(Default, Serialize, Debug)]
pub struct Repo {
    #[serde(serialize_with = "shown::path")]
    pub path: PathBuf,
    /// Why no server has it: no remote at all, or only a folder on this computer.
    pub no_server: Option<&'static str>,
    pub commits: u64,
    /// Commits that only a tag leads to. They may be on the server.
    pub tag_commits: u64,
    pub branches: Vec<String>,
    pub stashes: usize,
    #[serde(serialize_with = "shown::paths")]
    pub files: Vec<PathBuf>,
    #[serde(serialize_with = "shown::named")]
    pub precious: Vec<(PathBuf, &'static str)>,
    /// Ignored by git and not known to be rebuildable, so a person should look.
    #[serde(serialize_with = "shown::paths")]
    pub ignored: Vec<PathBuf>,
    /// Files whose changes git was told to hide.
    #[serde(serialize_with = "shown::paths")]
    pub hidden: Vec<PathBuf>,
    pub problem: Option<String>,
}
impl Repo {
    pub fn safe(&self) -> bool {
        self.commits == 0 && self.stashes == 0 && self.files.is_empty() && self.problem.is_none() && self.hidden.is_empty()
    }
    /// What would be lost, in one line.
    pub fn describe(&self) -> String {
        let mut parts = vec![];
        if let Some(p) = &self.problem {
            parts.push(format!("could not be checked ({p})"));
        }
        if self.commits > 0 {
            let commits = plural(self.commits, "commit");
            parts.push(match self.no_server {
                Some(why) => format!("{why}: {commits} only here"),
                None if self.branches.is_empty() => format!("{commits} not pushed"),
                None => format!("{commits} not pushed ({}{})", self.branches.iter().take(3).cloned().collect::<Vec<_>>().join(", "), if self.branches.len() > 3 { ", …" } else { "" }),
            });
        }
        if let (0, Some(why), false) = (self.commits, self.no_server, self.safe()) {
            parts.push(why.into());
        }
        if self.stashes > 0 {
            parts.push(plural(self.stashes as u64, "stash"));
        }
        if !self.files.is_empty() {
            parts.push(plural(self.files.len() as u64, "uncommitted file"));
        }
        if !self.hidden.is_empty() {
            parts.push(format!("{} git was told not to watch", plural(self.hidden.len() as u64, "file")));
        }
        parts.join(", ")
    }
    /// Losing history nobody else has is worse than losing today's edits.
    pub fn weight(&self) -> (bool, bool, u64) {
        (self.no_server.is_some() && !self.safe(), self.commits > 0, self.commits + 5 * self.stashes as u64 + self.files.len() as u64)
    }
}

/// Where git is. Looked up once, and never in the folder the program was started from.
pub fn program() -> Option<&'static Path> {
    static FOUND: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOUND.get_or_init(find).as_deref()
}
fn find() -> Option<PathBuf> {
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").iter().flat_map(std::env::split_paths).collect();
    // A window started from the desktop may not get the PATH of the terminal.
    if cfg!(windows) {
        dirs.extend([("ProgramFiles", r"Git\cmd"), ("LOCALAPPDATA", r"Programs\Git\cmd")].iter().filter_map(|(var, rest)| Some(Path::new(&std::env::var_os(var)?).join(rest))));
    } else if cfg!(target_os = "macos") {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(Into::into));
    }
    let mut all = dirs.iter().filter(|d| d.is_absolute()).map(|d| d.join(name)).filter(|p| p.is_file());
    // Without Apple's developer tools this one is only a stand-in that opens a window asking to install them.
    let stand_in = |p: &PathBuf| cfg!(target_os = "macos") && p == Path::new("/usr/bin/git") && !Command::new("/usr/bin/xcode-select").arg("-p").output().is_ok_and(|o| o.status.success());
    let found = all.find(|p| !stand_in(p))?;
    // Git for Windows puts a starter in the PATH. The program itself is quicker, and ends when it is told to.
    let itself = |kind: &str| Some(found.parent()?.parent()?.join(kind).join(r"bin\git.exe")).filter(|p| cfg!(windows) && p.is_file());
    Some(["ucrt64", "mingw64", "clangarm64", "mingw32"].into_iter().find_map(itself).unwrap_or(found))
}
pub const MISSING: &str = "git was not found on this computer, so it is not known what was pushed";
const ONLINE: &str = "part of it is only in the cloud, and asking git would download it";

struct Git<'a> {
    dir: &'a Path,
    off: Vec<String>,
    watch: &'a Watch,
}
impl<'a> Git<'a> {
    fn new(dir: &'a Path, watch: &'a Watch) -> Result<Self> {
        let mut git = Git { dir, off: vec![], watch };
        // A repository can carry filter programs in its own settings. Status would run them.
        for place in ["--local", "--worktree"] {
            for line in git.lines(&["config", place, "--includes", "--name-only", "--get-regexp", r"^filter\."]).unwrap_or_default() {
                if let Some((name, _)) = line.rsplit_once('.') {
                    // `-c` would split such a name in the wrong place, and leave the program on.
                    if name.contains('=') {
                        bail!("it names filter programs in a way that cannot be switched off");
                    }
                    for (key, value) in [("clean", ""), ("smudge", ""), ("process", ""), ("required", "false")] {
                        git.off.push(format!("{name}.{key}={value}"));
                    }
                }
            }
        }
        git.off.sort();
        git.off.dedup();
        Ok(git)
    }
    /// A repository inside a backup. Disks formatted as FAT or exFAT do not record owners, and git for Windows then refuses
    /// everything on them. The person named this folder, and nothing below runs a program that the copy could name.
    fn copy(dir: &'a Path, watch: &'a Watch) -> Result<Self> {
        let mut git = Git::new(dir, watch)?;
        if cfg!(windows) {
            git.off.push("safe.directory=*".into());
        }
        Ok(git)
    }
    fn raw(&self, args: &[&str]) -> Result<Vec<u8>> {
        self.fed(args, vec![])
    }
    /// Runs git with something to read. A long list of commits does not fit on a Windows command line.
    fn fed(&self, args: &[&str], input: Vec<u8>) -> Result<Vec<u8>> {
        let Some(dir) = plain_for_git(self.dir) else { bail!("git cannot open a folder with this name") };
        let mut c = Command::new(program().context(MISSING)?);
        for (key, _) in std::env::vars_os().filter(|(k, _)| k.as_encoded_bytes().to_ascii_uppercase().starts_with(b"GIT_")) {
            c.env_remove(key);
        }
        c.env("GIT_OPTIONAL_LOCKS", "0").env("GIT_NO_LAZY_FETCH", "1").env("GIT_TERMINAL_PROMPT", "0").env("GIT_NO_REPLACE_OBJECTS", "1").env("LC_ALL", "C");
        // No way of reaching a server is on this list, so an older git that ignores the line above fails instead of fetching.
        c.env("GIT_ALLOW_PROTOCOL", "none");
        #[cfg(test)]
        if tests::ANOTHER_OWNER.get() {
            // The settings of this computer may trust every folder.
            c.env("GIT_TEST_ASSUME_DIFFERENT_OWNER", "1").env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null");
        }
        // Without this, a broken repository inside another one would be answered for by the outer one.
        if let Some(above) = dir.parent() {
            c.env("GIT_CEILING_DIRECTORIES", above);
        }
        c.args(["--no-pager", "-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null", "-c", "core.untrackedCache=false", "-c", "core.quotePath=false"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000 /* CREATE_NO_WINDOW */).args(["-c", "core.longPaths=true"]);
        }
        self.off.iter().for_each(|o| { c.arg("-c").arg(o); });
        c.arg("-C").arg(&dir).args(args).stdin(if input.is_empty() { Stdio::null() } else { Stdio::piped() }).stdout(Stdio::piped()).stderr(Stdio::piped());

        let mut child = c.spawn().context("git could not be started")?;
        let (feed, out, err) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let id = self.watch.running(child);
        let (mut answer, mut said) = (vec![], vec![]);
        std::thread::scope(|s| {
            // Git may answer before it has read everything, so the writing must not wait for the reading.
            s.spawn(|| feed.map(|mut f| f.write_all(&input)));
            s.spawn(|| err.map(|mut e| e.read_to_end(&mut said)));
            out.map(|mut o| o.read_to_end(&mut answer))
        }).transpose()?;
        let ok = self.watch.ended(id)?;
        if self.watch.stopped() {
            bail!("stopped");
        }
        if !ok {
            bail!("{}", explain(&String::from_utf8_lossy(&said)));
        }
        Ok(answer)
    }
    fn lines(&self, args: &[&str]) -> Result<Vec<String>> {
        Ok(String::from_utf8_lossy(&self.raw(args)?).lines().map(Into::into).collect())
    }
    /// How many commits these lead to that `not` does not.
    fn count(&self, options: &[&str], tips: &[&str], not: &Not) -> Result<u64> {
        let input: String = tips.iter().map(|t| format!("{t}\n")).chain(not.commits.iter().map(|t| format!("^{t}\n"))).collect();
        let mut args = vec!["rev-list", "--count"];
        args.extend((!input.is_empty()).then_some("--stdin"));
        args.extend(options);
        args.push("--not");
        args.extend(&not.refs);
        let out = self.fed(&args, input.into_bytes())?;
        String::from_utf8_lossy(&out).trim().parse().context("git gave no number")
    }
    /// Those of the commits that this repository has too.
    fn known(&self, commits: Vec<String>) -> Result<HashSet<String>> {
        if commits.is_empty() {
            return Ok(HashSet::new());
        }
        let out = self.fed(&["cat-file", "--batch-check"], commits.join("\n").into_bytes())?;
        let out = String::from_utf8_lossy(&out);
        let have: HashSet<&str> = out.lines().filter(|l| !l.ends_with(" missing")).filter_map(|l| l.split(' ').next()).collect();
        Ok(commits.into_iter().filter(|c| have.contains(c.as_str())).collect())
    }
    /// Stash entries. Asking the reference log directly works in bare repositories too.
    fn stashes(&self) -> Result<Vec<String>> {
        if self.raw(&["rev-parse", "--verify", "--quiet", "refs/stash"]).is_err() {
            return Ok(vec![]);
        }
        self.lines(&["reflog", "show", "--no-show-signature", "--format=%H", "refs/stash"])
    }
    fn common_dir(&self) -> Result<PathBuf> {
        let line = self.raw(&["rev-parse", "--git-common-dir"])?;
        Ok(disk::real(&self.dir.join(from_git(line.strip_suffix(b"\n").unwrap_or(&line))))?)
    }
}
struct Not<'a> {
    refs: Vec<&'a str>,
    commits: &'a HashSet<String>,
}

/// The first line git said, except where a person needs to know more.
fn explain(said: &str) -> String {
    if said.contains("dubious ownership") {
        return "git refuses it, because the folder belongs to another user or its disk does not record owners, so it is not known what was pushed".into();
    }
    let first = said.lines().find(|l| !l.starts_with("warning:")).or(said.lines().next());
    first.unwrap_or("git failed").trim().into()
}

/// Git does not know the `\\?\` that makes every name possible, and without it Windows turns `a.` into `a`, which is another folder.
fn plain_for_git(dir: &Path) -> Option<PathBuf> {
    let dir = disk::plain(dir);
    let odd = |name: &std::ffi::OsStr| {
        let Some(name) = name.to_str() else { return true };
        let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
        let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || ["COM", "LPT"].iter().any(|d| stem.strip_prefix(d).is_some_and(|n| n.chars().count() == 1 && !n.starts_with(|c: char| c.is_ascii_alphabetic())));
        name.ends_with(['.', ' ']) || device
    };
    let ok = !cfg!(windows) || !dir.components().any(|c| matches!(c, std::path::Component::Normal(n) if odd(n)));
    ok.then_some(dir)
}
/// A path as git prints it: always with `/`, and in UTF-8 on Windows.
fn from_git(bytes: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(bytes).into()
    }
    #[cfg(not(unix))]
    String::from_utf8_lossy(bytes).replace('/', "\\").into()
}

/// True when the address leads to this computer, where it would be lost together with everything else.
pub fn on_this_computer(url: &str) -> bool {
    if let Some((scheme, rest)) = url.split_once("://") {
        let host = rest.split('/').next().unwrap_or("").rsplit('@').next().unwrap_or("");
        let name = if host.starts_with('[') { host.split_inclusive(']').next().unwrap_or("") } else { host.split(':').next().unwrap_or("") };
        return scheme == "file" || disk::this_computer(name);
    }
    if cfg!(windows) {
        // `C:\code`, and `\\server\code` in both ways of writing it.
        if url.as_bytes().get(1) == Some(&b':') && url.as_bytes()[0].is_ascii_alphabetic() {
            return true;
        }
        if url.starts_with(r"\\") || url.starts_with("//") {
            return disk::server(Path::new(&url.replace('/', "\\"))).is_none_or(|s| disk::this_computer(&s));
        }
    }
    // Without a scheme, only "host:path" is a server, with no slash before the colon.
    match url.split_once(':') {
        Some((host, _)) => host.contains(['/', '\\']) || host.is_empty() || host.rsplit('@').next().is_some_and(disk::this_computer),
        None => true,
    }
}

/// `known` are key files the walk met inside this repository. `first` is false for extra worktrees of a repository already seen.
/// `online` is true when the walk met files of it that are only in the cloud.
pub fn look(dir: &Path, known: &[(PathBuf, &'static str)], first: bool, online: bool, backups: &Backups, home: &Path) -> Repo {
    let mut repo = Repo { path: dir.into(), ..Default::default() };
    if online || stored(dir).iter().any(|d| disk::partly_online(d)) {
        repo.problem = Some(ONLINE.into());
    } else if let Err(e) = fill(&mut repo, known, first, backups, home) {
        repo.problem = Some(e.to_string());
    }
    repo
}

/// The folder that worktrees of one repository share.
pub fn common_dir(dir: &Path, watch: &Watch) -> Option<PathBuf> {
    Git { dir, off: vec![], watch }.common_dir().ok()
}
/// Where git keeps the history of a folder, found without asking git.
fn stored(dir: &Path) -> Vec<PathBuf> {
    let git = dir.join(".git");
    if git.is_dir() {
        return vec![git];
    }
    let Some(own) = pointer(&git) else { return if git.exists() { vec![] } else { vec![dir.into()] } };
    let main = read(&own.join("commondir")).map(|to| own.join(to.trim_end()));
    [Some(own), main].into_iter().flatten().collect()
}
/// A worktree or submodule has a small file in place of the `.git` folder, that says where the real one is.
pub fn pointer(git: &Path) -> Option<PathBuf> {
    Some(git.with_file_name("").join(read(git)?.strip_prefix("gitdir: ")?.trim_end()))
}
fn read(file: &Path) -> Option<String> {
    let mut text = String::new();
    disk::open(file).ok()?.read_to_string(&mut text).ok()?;
    Some(text)
}

fn fill(repo: &mut Repo, known: &[(PathBuf, &'static str)], first: bool, backups: &Backups, home: &Path) -> Result<()> {
    let dir = repo.path.clone();
    let watch = &*backups.watch;
    let git = Git::new(&dir, watch)?;
    let bare = git.lines(&["rev-parse", "--is-bare-repository"])?.first().is_some_and(|b| b == "true");
    if !bare {
        let top = git.raw(&["rev-parse", "--show-toplevel"])?;
        if disk::real(&from_git(top.trim_ascii_end())).ok().as_ref() != Some(&dir) {
            bail!("its files are kept in another folder");
        }
    }

    let mut servers = vec![];
    let mut remotes = 0;
    for line in git.lines(&["remote", "-v"])? {
        let Some((name, url)) = line.split_once('\t') else { continue };
        let Some(url) = url.strip_suffix(" (fetch)") else { continue };
        remotes += 1;
        if !on_this_computer(url) {
            servers.push(format!("--remotes={name}/*"));
        }
    }
    if servers.is_empty() {
        repo.no_server = Some(if remotes == 0 { "no remote" } else { "its remote is a folder on this computer" });
    }

    let has_head = git.raw(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]).is_ok();
    let head: &[&str] = if has_head { &["HEAD"] } else { &[] };
    let servers: Vec<&str> = servers.iter().map(String::as_str).collect();
    let copies: Vec<PathBuf> = backups.places(&dir).filter(|p| p.join(".git").exists() || p.join("HEAD").exists()).filter(|p| stands_alone(p, backups)).collect();

    // What is in no server, minus what a backup of this repository can reach.
    let tips = |what: &[&str]| -> Result<Vec<String>> { git.lines(&[&["rev-list", "--no-walk=unsorted"], what].concat()) };
    let mut wanted = if first { tips(&[head, &["--branches"]].concat())? } else if has_head { tips(head)? } else { vec![] };
    wanted.sort();
    wanted.dedup();
    let covered = git.known(copies.iter().flat_map(|c| reaches(c, watch)).collect())?;
    let open: Vec<&str> = wanted.iter().filter(|t| !covered.contains(*t)).map(String::as_str).collect();
    let not = Not { refs: servers.clone(), commits: &covered };
    if !open.is_empty() {
        let mut others = not.refs.clone();
        others.extend((!first).then_some("--branches"));
        repo.commits = git.count(&[], &open, &Not { refs: others, ..not })?;
    }
    if first {
        if repo.commits > 0 {
            for line in git.lines(&["for-each-ref", "--format=%(objectname) %(refname)", "refs/heads"])? {
                let Some((tip, name)) = line.split_once(' ') else { continue };
                if open.contains(&tip) && git.count(&[], &[tip], &not)? > 0 {
                    repo.branches.push(name.trim_start_matches("refs/heads/").into());
                }
            }
        }
        let more: HashSet<String> = covered.iter().cloned().chain(open.iter().map(|t| t.to_string())).collect();
        let tags = git.count(&["--tags"], &[], &Not { commits: &more, ..not })?;
        if servers.is_empty() { repo.commits += tags } else { repo.tag_commits = tags }
        let kept: HashSet<String> = copies.iter().filter_map(|c| Git::copy(c, watch).ok()?.stashes().ok()).flatten().collect();
        repo.stashes = git.stashes()?.iter().filter(|s| !kept.contains(*s)).count();
    }
    if bare {
        return Ok(());
    }

    let top = dir.as_path();
    let mut memo = HashMap::new();
    let mut made = |rel: &Path| {
        rel.ancestors().filter(|a| !a.as_os_str().is_empty()).any(|a| {
            let full = top.join(a);
            *memo.entry(a.to_owned()).or_insert_with(|| full.is_dir() && rules::rebuildable(&full, full.strip_prefix(home).unwrap_or(Path::new(""))))
        })
    };
    let missing = |rel: &Path| !backups.has(&top.join(rel));

    let status = git.raw(&["status", "--porcelain=v1", "-z", "--untracked-files=all", "--no-renames", "--ignore-submodules=all"])?;
    for entry in status.split(|b| *b == 0).filter(|e| e.len() > 3) {
        let (index, tree, rel) = (entry[0], entry[1], from_git(&entry[3..]));
        // A deleted file is nothing to lose, unless a version of it was staged.
        if (tree == b'D' && index == b' ') || index == b'D' && tree == b' ' || entry.ends_with(b"/") || (index == b'?' && made(&rel)) {
            continue;
        }
        if missing(&rel) {
            repo.files.push(rel);
        }
    }
    let tracked = git.raw(&["ls-files", "-z", "-v"])?;
    let mut names = HashSet::new();
    for entry in tracked.split(|b| *b == 0).filter(|e| e.len() > 2) {
        let rel = from_git(&entry[2..]);
        if (entry[0].is_ascii_lowercase() || entry[0] == b'S') && top.join(&rel).is_file() && missing(&rel) {
            repo.hidden.push(rel.clone());
        }
        if !known.is_empty() {
            names.insert(rel);
        }
    }
    repo.precious = known.iter().filter_map(|(p, why)| Some((p.strip_prefix(top).ok()?.to_owned(), *why))).filter(|(p, _)| !names.contains(p.as_path()) && missing(p)).collect();
    let ignored = git.raw(&["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory"])?;
    for entry in ignored.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let rel = from_git(entry);
        let full = top.join(&rel);
        if !made(&rel) && !full.join(".git").exists() && !(full.is_file() && !missing(&rel)) && !repo.precious.iter().any(|p| p.0 == rel) {
            repo.ignored.push(rel);
        }
    }
    Ok(())
}

/// The commits a copy can restore. None at all when anything in it is missing or cut short.
fn reaches(copy: &Path, watch: &Watch) -> Vec<String> {
    let ask = || -> Result<Vec<String>> {
        let g = Git::copy(copy, watch)?;
        if g.lines(&["rev-parse", "--is-shallow-repository"])?.first().is_none_or(|l| l != "false") {
            bail!("shallow");
        }
        g.raw(&["rev-list", "--objects", "--quiet", "--all"])?;
        g.lines(&["for-each-ref", "--format=%(objectname)", "refs/heads", "refs/tags"])
    };
    ask().unwrap_or_default()
}
/// A copied worktree still points at the original repository, and a clone made with `--shared` borrows commits from another one.
/// Both answer as if they had everything, until the original is gone.
fn stands_alone(copy: &Path, backups: &Backups) -> bool {
    if stored(copy).iter().any(|d| disk::partly_online(d)) {
        return false;
    }
    let Ok(common) = Git::copy(copy, &backups.watch).and_then(|g| g.common_dir()) else { return false };
    let borrows = not_empty(&common.join("objects/info/alternates"));
    backups.roots.iter().any(|r| common.starts_with(r)) && !borrows
}
fn not_empty(file: &Path) -> bool {
    std::fs::metadata(file).is_ok_and(|m| m.len() > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, sync::Arc};
    thread_local!(pub static ANOTHER_OWNER: Cell<bool> = const { Cell::new(false) });

    #[test]
    fn a_repository_git_refuses_because_of_its_owner_is_not_called_pushed() {
        let dir = tempfile::tempdir().unwrap();
        let at = disk::real(dir.path()).unwrap();
        let git = |args: &[&str]| assert!(Command::new("git").arg("-C").arg(disk::plain(&at)).args(args).output().unwrap().status.success());
        git(&["init", "-q"]);
        let look = || look(&at, &[], true, false, &Backups::new(vec![], &at, &at, false, Arc::default()), &at);
        assert!(look().safe());
        ANOTHER_OWNER.set(true);
        let refused = look();
        let copy = Git::copy(&at, &Watch::default()).unwrap().raw(&["rev-parse", "--git-dir"]);
        ANOTHER_OWNER.set(false);
        assert_eq!(copy.is_ok(), cfg!(windows), "a backup disk without owners can still be read");
        assert!(!refused.safe() && refused.problem.as_ref().unwrap().contains("another user"), "{refused:?}");
    }
    #[test]
    fn stopping_ends_a_git_that_is_still_busy() {
        let dir = tempfile::tempdir().unwrap();
        let (watch, start) = (Watch::default(), std::time::Instant::now());
        std::thread::scope(|s| {
            // It reads until the pipe is closed, which does not happen here.
            let mut c = Command::new(program().unwrap());
            let mut child = c.current_dir(&dir).args(["hash-object", "--stdin"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            let (_open, mut out) = (child.stdin.take(), child.stdout.take().unwrap());
            let id = watch.running(child);
            s.spawn(|| { std::thread::sleep(std::time::Duration::from_millis(300)); watch.stop(); });
            out.read_to_end(&mut vec![]).unwrap();
            assert!(!watch.ended(id).unwrap());
        });
        assert!(start.elapsed().as_secs() < 20);
    }
    #[test]
    fn names_that_windows_would_change_are_not_given_to_git() {
        for name in ["a", "com", "COMX", "console", "a.b", "nul-2"] { assert!(plain_for_git(Path::new(name)).is_some(), "{name}"); }
        for name in ["a.", "a ", "NUL", "con.git", "COM1", "lpt9.x"] { assert_eq!(plain_for_git(Path::new(name)).is_none(), cfg!(windows), "{name}"); }
    }
}
