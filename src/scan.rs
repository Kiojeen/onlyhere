//! One walk over the folder: finds repositories, sorts loose files into groups, and notes what it did not look at.
use crate::{backup::Backups, disk::{self, Content}, git::{self, Repo}, rules, shown};
use rayon::prelude::*;
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, atomic::Ordering::Relaxed},
};

#[derive(Default, Serialize, Debug)]
pub struct Group {
    #[serde(serialize_with = "shown::path")]
    pub path: PathBuf,
    pub files: u64,
    pub bytes: u64,
    /// Settings and program data, as opposed to a person's own folders.
    pub app: bool,
    /// Only filled when all files are asked for.
    #[serde(serialize_with = "shown::paths")]
    pub names: Vec<PathBuf>,
    /// How large each of those is.
    #[serde(skip)]
    pub sizes: Vec<u64>,
}
#[derive(Serialize, Debug)]
pub struct Key {
    #[serde(serialize_with = "shown::path")]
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
    #[serde(serialize_with = "shown::paths")]
    pub skipped: Vec<PathBuf>,
    #[serde(serialize_with = "shown::paths")]
    pub not_seen: Vec<PathBuf>,
    /// Outside git, and only in the cloud. Not opened and not counted as only here. Linux has no such files.
    #[serde(serialize_with = "shown::paths", skip_serializing_if = "Vec::is_empty")]
    pub online: Vec<PathBuf>,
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
    /// Repositories with files that are only in the cloud.
    online: HashSet<PathBuf>,
    report: Report,
    groups: BTreeMap<PathBuf, Group>,
}

impl Scan<'_> {
    pub fn run(&self) -> Report {
        let found = Mutex::new(Found::default());
        self.walk(self.root, None, &found);
        let mut found = found.into_inner().unwrap();
        found.repos.sort();
        let watch = &*self.backups.watch;
        watch.repos.store(found.repos.len(), Relaxed);

        let mut known: HashMap<PathBuf, Vec<(PathBuf, &'static str)>> = HashMap::new();
        for (repo, file, what) in found.in_repos {
            known.entry(repo).or_default().push((file, what));
        }
        let mut seen = HashSet::new();
        // The main folder of a repository comes before its extra worktrees.
        found.repos.sort_by_key(|r| r.join(".git").is_file());
        let jobs: Vec<_> = found.repos.iter().map(|r| (r, git::common_dir(r, watch).is_none_or(|c| seen.insert(c)))).collect();
        let look = |(r, first): &(&PathBuf, bool)| {
            let repo = git::look(r, known.get(*r).map_or(&[], |k| k), *first, found.online.contains(*r), self.backups, self.home);
            watch.repos_done.fetch_add(1, Relaxed);
            repo
        };
        let repos: Vec<Repo> = jobs.par_iter().map(look).collect();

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
        report.not_seen.dedup();
        report.online.sort();
        report
    }

    fn walk<'p>(&self, dir: &'p Path, mut repo: Option<&'p Path>, found: &Mutex<Found>) {
        let watch = &*self.backups.watch;
        if watch.stopped() {
            return;
        }
        let not_seen = |path: &Path| found.lock().unwrap().report.not_seen.push(path.into());
        let Ok(all) = fs::read_dir(dir) else { return not_seen(dir) };
        let mut entries = vec![];
        for e in all {
            match e {
                Ok(e) => entries.push(e),
                Err(_) => not_seen(dir),
            }
        }
        watch.files.fetch_add(entries.len() as u64, Relaxed);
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
        let copies: Vec<PathBuf> = if repo.is_none() { self.backups.places(dir).collect() } else { vec![] };
        let mut dirs = vec![];
        let mut files = vec![];
        let mut backed = 0;
        for e in entries {
            let path = e.path();
            if self.leave.contains(&path) {
                continue;
            }
            let Ok(kind) = e.file_type() else {
                not_seen(&path);
                continue;
            };
            let content = disk::content_of(&e);
            if content != Content::Here && let Some(r) = repo {
                found.lock().unwrap().online.insert(r.into());
            }
            if content == Content::Online {
                if repo.is_none() {
                    found.lock().unwrap().report.online.push(path);
                }
                continue;
            }
            if self.other_disks.contains(&path) {
                not_seen(&path);
            } else if kind.is_dir() {
                if work && e.file_name() == ".git" {
                    continue;
                }
                if rules::rebuildable(&path, path.strip_prefix(self.home).unwrap_or(Path::new(""))) {
                    // Not searched, but git may still read what is in there.
                    if let Some(r) = repo && disk::cloud_folder(&e) && disk::partly_online(&path) {
                        found.lock().unwrap().online.insert(r.into());
                    }
                    found.lock().unwrap().report.skipped.push(path);
                } else {
                    dirs.push(path);
                }
            } else if kind.is_file() {
                if rules::made_by_system(&path) {
                    found.lock().unwrap().report.skipped.push(path);
                    continue;
                }
                let what = rules::precious(&path, content != Content::Here);
                if let Some(r) = repo {
                    if let Some(what) = what {
                        found.lock().unwrap().in_repos.push((r.into(), path, what));
                    }
                } else if self.backups.has_in(&copies, &path) {
                    backed += 1;
                } else {
                    let bytes = e.metadata().map_or(0, |m| m.len());
                    files.push((path, bytes, what));
                }
            } else if kind.is_symlink() && fs::metadata(&path).is_ok_and(|m| m.is_dir()) && (disk::other_volume(&path) || path.canonicalize().map_or(true, |p| !p.starts_with(self.root))) {
                not_seen(&path);
            }
        }
        if backed > 0 || !files.is_empty() {
            let mut f = found.lock().unwrap();
            f.report.backed_up += backed;
            if !files.is_empty() {
                let key = self.group_of(dir);
                let app = key.strip_prefix(self.root).is_ok_and(|r| rules::app_data(r, rules::HERE));
                let g = f.groups.entry(key.clone()).or_insert_with(|| Group { path: key, app, ..Default::default() });
                g.files += files.len() as u64;
                g.bytes += files.iter().map(|x| x.1).sum::<u64>();
                if self.names {
                    g.names.extend(files.iter().map(|x| x.0.clone()));
                    g.sizes.extend(files.iter().map(|x| x.1));
                }
            }
            f.report.keys.extend(files.into_iter().filter_map(|(path, _, what)| Some(Key { path, what: what? })));
        }
        dirs.par_iter().for_each(|d| self.walk(d, repo, found));
    }

    /// A person's own repositories come before those that programs keep in hidden folders.
    fn weight(&self, r: &Repo) -> (bool, (bool, bool, u64)) {
        (!r.path.strip_prefix(self.root).is_ok_and(|p| rules::app_data(p, rules::HERE)), r.weight())
    }

    /// `Documents`, but `.config/app` and `.local/share/app`.
    fn group_of(&self, dir: &Path) -> PathBuf {
        let rel = dir.strip_prefix(self.root).unwrap_or(dir);
        self.root.join(rel.components().take(group_depth(rel, rules::HERE)).collect::<PathBuf>())
    }
}
fn group_depth(rel: &Path, os: rules::Os) -> usize {
    use rules::Os;
    let mut names = rel.components().map(|c| c.as_os_str().to_string_lossy());
    let (first, second, third) = (names.next().unwrap_or_default(), names.next().unwrap_or_default(), names.next().unwrap_or_default());
    match &*first {
        ".local" | ".var" => 3,
        ".config" => 2,
        // Many programs share one folder named after their maker.
        a if os == Os::Windows && a.eq_ignore_ascii_case("AppData") => if ["Microsoft", "Packages", "Google", "JetBrains", "Programs"].iter().any(|n| n.eq_ignore_ascii_case(&third)) { 4 } else { 3 },
        "Library" if os == Os::Mac => if ["Application Support", "Containers", "Group Containers"].contains(&&*second) { 3 } else { 2 },
        _ => 1,
    }
}

/// A worktree whose repository was deleted is only a folder of files, and they are counted as such.
fn real_repo(git: &Path) -> bool {
    if git.is_dir() {
        return git.join("HEAD").exists();
    }
    git::pointer(git).is_some_and(|to| to.join("HEAD").exists())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rules::Os;
    #[test]
    fn program_data_is_grouped_by_program() {
        for (os, path, want) in [
            (Os::Linux, ".config/app/x", 2), (Os::Linux, ".local/share/app/x", 3), (Os::Linux, "Documents/a/b", 1), (Os::Linux, "AppData/Local/x", 1),
            (Os::Windows, "AppData/Roaming/App/x", 3), (Os::Windows, "AppData/Local/Packages/Some.App/x", 4), (Os::Windows, "Documents/a", 1),
            (Os::Mac, "Library/Application Support/App/x", 3), (Os::Mac, "Library/Mail/x", 2),
        ] {
            assert_eq!(group_depth(Path::new(path), os), want, "{path}");
        }
    }
}
