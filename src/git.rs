//! Asks git what a repository holds that no server has. Only local, read-only questions.
use crate::{backup::Backups, rules};
use anyhow::{Result, bail};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Default, Serialize, Debug)]
pub struct Repo {
    pub path: PathBuf,
    /// Why no server has it: no remote at all, or only a folder on this computer.
    pub no_server: Option<&'static str>,
    pub commits: u64,
    /// Commits that only a tag leads to. They may be on the server.
    pub tag_commits: u64,
    pub branches: Vec<String>,
    pub stashes: usize,
    pub files: Vec<PathBuf>,
    pub precious: Vec<(PathBuf, &'static str)>,
    /// Ignored by git and not known to be rebuildable, so a person should look.
    pub ignored: Vec<PathBuf>,
    /// Files whose changes git was told to hide.
    pub hidden: Vec<PathBuf>,
    pub problem: Option<String>,
}
impl Repo {
    pub fn safe(&self) -> bool {
        self.commits == 0 && self.stashes == 0 && self.files.is_empty() && self.problem.is_none() && self.hidden.is_empty()
    }
    /// Losing history nobody else has is worse than losing today's edits.
    pub fn weight(&self) -> (bool, bool, u64) {
        (self.no_server.is_some() && !self.safe(), self.commits > 0, self.commits + 5 * self.stashes as u64 + self.files.len() as u64)
    }
}

struct Git<'a> {
    dir: &'a Path,
    off: Vec<String>,
}
impl<'a> Git<'a> {
    fn new(dir: &'a Path) -> Result<Self> {
        let mut git = Git { dir, off: vec![] };
        // A repository can carry filter programs in its own settings. Status would run them.
        for line in git.lines(&["config", "--local", "--includes", "--name-only", "--get-regexp", r"^filter\."]).unwrap_or_default() {
            if let Some((name, _)) = line.rsplit_once('.') {
                for (key, value) in [("clean", ""), ("smudge", ""), ("process", ""), ("required", "false")] {
                    git.off.push(format!("{name}.{key}={value}"));
                }
            }
        }
        git.off.sort();
        git.off.dedup();
        Ok(git)
    }
    fn raw(&self, args: &[&str]) -> Result<Vec<u8>> {
        let mut c = Command::new("git");
        for (key, _) in std::env::vars_os().filter(|(k, _)| k.as_bytes().starts_with(b"GIT_")) {
            c.env_remove(key);
        }
        c.env("GIT_OPTIONAL_LOCKS", "0").env("GIT_NO_LAZY_FETCH", "1").env("GIT_TERMINAL_PROMPT", "0").env("GIT_NO_REPLACE_OBJECTS", "1").env("LC_ALL", "C");
        // Without this, a broken repository inside another one would be answered for by the outer one.
        if let Some(above) = self.dir.parent() {
            c.env("GIT_CEILING_DIRECTORIES", above);
        }
        c.args(["--no-pager", "-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null", "-c", "core.untrackedCache=false", "-c", "core.quotePath=false"]);
        self.off.iter().for_each(|o| { c.arg("-c").arg(o); });
        let out = c.arg("-C").arg(self.dir).args(args).output()?;
        if !out.status.success() {
            bail!("{}", String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or("git failed").trim());
        }
        Ok(out.stdout)
    }
    fn lines(&self, args: &[&str]) -> Result<Vec<String>> {
        Ok(String::from_utf8_lossy(&self.raw(args)?).lines().map(Into::into).collect())
    }
    fn count(&self, args: &[&str]) -> Result<u64> {
        Ok(self.lines(&[&["rev-list", "--count"], args].concat())?.first().and_then(|n| n.parse().ok()).unwrap_or(0))
    }
    /// Stash entries. Asking the reference log directly works in bare repositories too.
    fn stashes(&self) -> Result<Vec<String>> {
        if self.raw(&["rev-parse", "--verify", "--quiet", "refs/stash"]).is_err() {
            return Ok(vec![]);
        }
        self.lines(&["reflog", "show", "--no-show-signature", "--format=%H", "refs/stash"])
    }
}

/// True when the address leads to this computer, where it would be lost together with everything else.
pub fn on_this_computer(url: &str) -> bool {
    if let Some((scheme, rest)) = url.split_once("://") {
        let host = rest.split('/').next().unwrap_or("").rsplit('@').next().unwrap_or("");
        let name = if host.starts_with('[') { host } else { host.split(':').next().unwrap_or("") };
        return scheme == "file" || matches!(name, "localhost" | "127.0.0.1") || host.starts_with("[::1]");
    }
    // Without a scheme, only "host:path" is a server, with no slash before the colon.
    match url.split_once(':') {
        Some((host, _)) => host.contains('/') || host.is_empty() || host.rsplit('@').next() == Some("localhost"),
        None => true,
    }
}

/// `known` are key files the walk met inside this repository. `first` is false for extra worktrees of a repository already seen.
pub fn look(dir: &Path, known: &[(PathBuf, &'static str)], first: bool, backups: &Backups, home: &Path) -> Repo {
    let mut repo = Repo { path: dir.into(), ..Default::default() };
    if let Err(e) = fill(&mut repo, known, first, backups, home) {
        repo.problem = Some(e.to_string());
    }
    repo
}

pub fn common_dir(dir: &Path) -> Option<PathBuf> {
    let line = Git { dir, off: vec![] }.raw(&["rev-parse", "--git-common-dir"]).ok()?;
    dir.join(OsStr::from_bytes(line.strip_suffix(b"\n")?)).canonicalize().ok()
}

fn fill(repo: &mut Repo, known: &[(PathBuf, &'static str)], first: bool, backups: &Backups, home: &Path) -> Result<()> {
    let dir = repo.path.clone();
    let git = Git::new(&dir)?;
    let bare = git.lines(&["rev-parse", "--is-bare-repository"])?.first().is_some_and(|b| b == "true");
    if !bare {
        let top = git.raw(&["rev-parse", "--show-toplevel"])?;
        if Path::new(OsStr::from_bytes(top.trim_ascii_end())) != dir {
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
    let copies: Vec<PathBuf> = backups.places(&dir).filter(|p| p.join(".git").exists() || p.join("HEAD").exists()).collect();

    // What is in no server, minus what a backup of this repository can reach.
    let tips = |what: &[&str]| -> Result<Vec<String>> { git.lines(&[&["rev-list", "--no-walk=unsorted"], what].concat()) };
    let mut wanted = if first { tips(&[head, &["--branches"]].concat())? } else if has_head { tips(head)? } else { vec![] };
    wanted.sort();
    wanted.dedup();
    let covered: HashSet<String> = copies.iter().flat_map(|c| reaches(c.as_path())).filter(|t| git.raw(&["cat-file", "-e", t]).is_ok()).collect();
    let open: Vec<&str> = wanted.iter().filter(|t| !covered.contains(*t)).map(String::as_str).collect();
    let mut not: Vec<&str> = vec!["--not"];
    not.extend(&servers);
    not.extend(covered.iter().map(String::as_str));
    if !open.is_empty() {
        let extra: &[&str] = if first { &[] } else { &["--branches"] };
        repo.commits = git.count(&[&open, &not[..], extra].concat())?;
    }
    if first {
        if repo.commits > 0 {
            for line in git.lines(&["for-each-ref", "--format=%(objectname) %(refname)", "refs/heads"])? {
                let Some((tip, name)) = line.split_once(' ') else { continue };
                if open.contains(&tip) && git.count(&[&[tip], &not[..]].concat())? > 0 {
                    repo.branches.push(name.trim_start_matches("refs/heads/").into());
                }
            }
        }
        let tags = git.count(&[&["--tags"], &not[..], &open].concat())?;
        if servers.is_empty() { repo.commits += tags } else { repo.tag_commits = tags }
        let kept: HashSet<String> = copies.iter().filter_map(|c| Git::new(c).ok()?.stashes().ok()).flatten().collect();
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
        let (index, tree, rel) = (entry[0], entry[1], Path::new(OsStr::from_bytes(&entry[3..])));
        // A deleted file is nothing to lose, unless a version of it was staged.
        if (tree == b'D' && index == b' ') || index == b'D' && tree == b' ' || entry.ends_with(b"/") || (index == b'?' && made(rel)) {
            continue;
        }
        if missing(rel) {
            repo.files.push(rel.into());
        }
    }
    let tracked = git.raw(&["ls-files", "-z", "-v"])?;
    let mut names = HashSet::new();
    for entry in tracked.split(|b| *b == 0).filter(|e| e.len() > 2) {
        let rel = Path::new(OsStr::from_bytes(&entry[2..]));
        if !known.is_empty() {
            names.insert(rel);
        }
        if (entry[0].is_ascii_lowercase() || entry[0] == b'S') && top.join(rel).is_file() && missing(rel) {
            repo.hidden.push(rel.into());
        }
    }
    repo.precious = known.iter().filter_map(|(p, why)| Some((p.strip_prefix(top).ok()?.to_owned(), *why))).filter(|(p, _)| !names.contains(p.as_path()) && missing(p)).collect();
    let ignored = git.raw(&["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory"])?;
    for entry in ignored.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let rel = Path::new(OsStr::from_bytes(entry));
        let full = top.join(rel);
        if !made(rel) && !full.join(".git").exists() && !(full.is_file() && !missing(rel)) && !repo.precious.iter().any(|p| p.0 == rel) {
            repo.ignored.push(rel.into());
        }
    }
    Ok(())
}

/// The commits a copy can restore. None at all when anything in it is missing or cut short.
fn reaches(copy: &Path) -> Vec<String> {
    let ask = || -> Result<Vec<String>> {
        let g = Git::new(copy)?;
        if g.lines(&["rev-parse", "--is-shallow-repository"])?.first().is_none_or(|l| l != "false") {
            bail!("shallow");
        }
        g.raw(&["rev-list", "--objects", "--quiet", "--all"])?;
        g.lines(&["for-each-ref", "--format=%(objectname)", "refs/heads", "refs/tags"])
    };
    ask().unwrap_or_default()
}
