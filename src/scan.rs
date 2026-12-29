//! One walk over the folder: finds repositories, sorts loose files into groups, and notes what it did not look at.
use crate::{backup::Backups, git::{self, Repo}, rules};
use rayon::prelude::*;
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

#[derive(Default, Serialize, Debug)]
pub struct Group {
    pub path: PathBuf,
    pub files: u64,
    pub bytes: u64,
    /// Settings and program data, as opposed to a person's own folders.
    pub app: bool,
    /// Only filled when all files are asked for.
    pub names: Vec<PathBuf>,
}
#[derive(Serialize, Debug)]
pub struct Key {
    pub path: PathBuf,
    pub what: &'static str,
}
#[derive(Default, Serialize, Debug)]
pub struct Report {
    pub keys: Vec<Key>,
    pub repos: Vec<Repo>,
    pub safe_repos: usize,
    pub groups: Vec<Group>,
    pub backed_up: u64,
    pub skipped: Vec<PathBuf>,
    pub not_seen: Vec<PathBuf>,
}

pub struct Scan<'a> {
    pub root: &'a Path,
    pub home: &'a Path,
    pub backups: &'a Backups,
    /// Not entered: folders the person called safe, the backups themselves, and other disks.
    pub leave: &'a HashSet<PathBuf>,
    pub other_disks: &'a HashSet<PathBuf>,
    pub names: bool,
}
#[derive(Default)]
struct Found {
    repos: Vec<PathBuf>,
    in_repos: Vec<(PathBuf, PathBuf, &'static str)>,
    report: Report,
    groups: BTreeMap<PathBuf, Group>,
}

impl Scan<'_> {
    pub fn run(&self) -> Report {
        let found = Mutex::new(Found::default());
        self.walk(self.root, None, &found);
        let mut found = found.into_inner().unwrap();
        found.repos.sort();

        let mut known: HashMap<PathBuf, Vec<(PathBuf, &'static str)>> = HashMap::new();
        for (repo, file, what) in found.in_repos {
            known.entry(repo).or_default().push((file, what));
        }
        let mut seen = HashSet::new();
        // The main folder of a repository comes before its extra worktrees.
        found.repos.sort_by_key(|r| r.join(".git").is_file());
        let jobs: Vec<_> = found.repos.iter().map(|r| (r, git::common_dir(r).is_none_or(|c| seen.insert(c)))).collect();
        let repos: Vec<Repo> = jobs.par_iter().map(|(r, first)| git::look(r, known.get(*r).map_or(&[], |k| k), *first, self.backups, self.home)).collect();

        let mut report = found.report;
        for repo in &repos {
            report.keys.extend(repo.precious.iter().map(|(p, what)| Key { path: repo.path.join(p), what }));
        }
        report.safe_repos = repos.iter().filter(|r| r.safe()).count();
        report.repos = repos;
        report.repos.sort_by(|a, b| self.weight(b).cmp(&self.weight(a)).then(a.path.cmp(&b.path)));
        report.groups = found.groups.into_values().collect();
        report.groups.sort_by(|a, b| a.app.cmp(&b.app).then(b.bytes.cmp(&a.bytes)));
        // The debug key is made again by itself, but apps signed with the old one must be removed first.
        report.keys.sort_by_key(|k| (k.what.contains("debug"), k.what == "settings with secrets", k.path.clone()));
        report.skipped.sort();
        report.not_seen.sort();
        report
    }

    fn walk<'p>(&self, dir: &'p Path, mut repo: Option<&'p Path>, found: &Mutex<Found>) {
        let Ok(entries) = fs::read_dir(dir) else {
            found.lock().unwrap().report.not_seen.push(dir.into());
            return;
        };
        let entries: Vec<_> = entries.flatten().collect();
        let named = |n: &str| entries.iter().any(|e| e.file_name() == n);
        let bare = named("HEAD") && named("objects") && named("refs");
        let work = named(".git") && real_repo(&dir.join(".git"));
        if bare || work {
            found.lock().unwrap().repos.push(dir.into());
            repo = Some(dir);
        }
        if bare {
            return;
        }
        let mut dirs = vec![];
        let mut files = vec![];
        let mut backed = 0;
        for e in entries {
            let path = e.path();
            let Ok(kind) = e.file_type() else { continue };
            if self.leave.contains(&path) {
                continue;
            }
            if self.other_disks.contains(&path) {
                found.lock().unwrap().report.not_seen.push(path);
            } else if kind.is_dir() {
                if work && e.file_name() == ".git" {
                    continue;
                }
                if rules::rebuildable(&path, path.strip_prefix(self.home).unwrap_or(Path::new(""))) {
                    found.lock().unwrap().report.skipped.push(path);
                } else {
                    dirs.push(path);
                }
            } else if kind.is_file() {
                let what = rules::precious(&path);
                if let Some(r) = repo {
                    if let Some(what) = what {
                        found.lock().unwrap().in_repos.push((r.into(), path, what));
                    }
                } else if self.backups.has(&path) {
                    backed += 1;
                } else {
                    let bytes = e.metadata().map_or(0, |m| m.len());
                    files.push((path, bytes, what));
                }
            } else if kind.is_symlink() && fs::metadata(&path).is_ok_and(|m| m.is_dir()) && path.canonicalize().is_ok_and(|p| !p.starts_with(self.root)) {
                found.lock().unwrap().report.not_seen.push(path);
            }
        }
        if backed > 0 || !files.is_empty() {
            let mut f = found.lock().unwrap();
            f.report.backed_up += backed;
            if !files.is_empty() {
                let key = self.group_of(dir);
                let app = key.strip_prefix(self.root).is_ok_and(|r| r.to_string_lossy().starts_with('.'));
                let g = f.groups.entry(key.clone()).or_insert_with(|| Group { path: key, app, ..Default::default() });
                g.files += files.len() as u64;
                g.bytes += files.iter().map(|x| x.1).sum::<u64>();
                if self.names {
                    g.names.extend(files.iter().map(|x| x.0.clone()));
                }
            }
            f.report.keys.extend(files.into_iter().filter_map(|(path, _, what)| Some(Key { path, what: what? })));
        }
        dirs.par_iter().for_each(|d| self.walk(d, repo, found));
    }

    /// A person's own repositories come before those that programs keep in hidden folders.
    fn weight(&self, r: &Repo) -> (bool, (bool, bool, u64)) {
        (!r.path.strip_prefix(self.root).is_ok_and(|p| p.to_string_lossy().starts_with('.')), r.weight())
    }

    /// `Documents`, but `.config/app` and `.local/share/app`.
    fn group_of(&self, dir: &Path) -> PathBuf {
        let rel = dir.strip_prefix(self.root).unwrap_or(dir);
        let depth = match rel.components().next().and_then(|c| c.as_os_str().to_str()) {
            Some(".local" | ".var") => 3,
            Some(".config") => 2,
            _ => 1,
        };
        self.root.join(rel.components().take(depth).collect::<PathBuf>())
    }
}

/// A worktree whose repository was deleted is only a folder of files, and they are counted as such.
fn real_repo(git: &Path) -> bool {
    if git.is_dir() {
        return git.join("HEAD").exists();
    }
    let Ok(text) = fs::read_to_string(git) else { return false };
    text.strip_prefix("gitdir: ").is_some_and(|to| git.with_file_name("").join(to.trim_end()).join("HEAD").exists())
}
