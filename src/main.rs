use anyhow::{Context, Result, bail};
use clap::Parser;
use onlyhere::{backup::{self, Backups}, git::Repo, scan::{Report, Scan}, size};
use std::{collections::HashSet, io::{self, Write}, path::{Path, PathBuf}};

/// If this disk died today, what would be gone for good?
///
/// Lists keys, git work no server has, and files that are in no backup. Only reads. Never uses the network.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Folder to look through [default: your home folder]
    dir: Option<PathBuf>,
    /// A backup on another disk. Repeat for more than one
    #[arg(long, value_name = "DIR")]
    backup: Vec<PathBuf>,
    /// A folder that is kept somewhere else too, such as a synced one. It is skipped
    #[arg(long, value_name = "DIR")]
    safe: Vec<PathBuf>,
    /// Compare the content of backed up files, not only size and time. Slow
    #[arg(long)]
    verify: bool,
    /// Show everything, and what was not looked at
    #[arg(long)]
    all: bool,
    /// Print the full report as JSON
    #[arg(long)]
    json: bool,
    /// Count a backup that is on the same disk
    #[arg(long)]
    allow_same_disk: bool,
}

fn main() -> Result<()> {
    let a = Args::parse();
    let real = |p: &PathBuf| p.canonicalize().with_context(|| format!("cannot open {}", p.display()));
    let home = std::env::home_dir().context("no home folder")?;
    let home = real(&home)?;
    let root = real(a.dir.as_ref().unwrap_or(&home))?;
    if !root.is_dir() {
        bail!("{} is not a folder", root.display());
    }
    let backups: Vec<_> = a.backup.iter().map(real).collect::<Result<_>>()?;
    let safe: Vec<_> = a.safe.iter().map(real).collect::<Result<_>>()?;
    let mounts = backup::mounts()?;
    for b in &backups {
        if root.starts_with(b) {
            bail!("{} is inside the backup {}", root.display(), b.display());
        }
        if !a.allow_same_disk {
            backup::on_another_disk(b, &root, &mounts)?;
        }
    }
    let leave: HashSet<PathBuf> = backups.iter().chain(&safe).cloned().collect();
    let other_disks = mounts.into_iter().map(|m| m.at).filter(|m| *m != root).collect();
    let store = Backups::new(backups.clone(), &root, &home, a.verify);
    let report = Scan { root: &root, home: &home, backups: &store, leave: &leave, other_disks: &other_disks, names: a.all || a.json }.run();

    let mut out = io::BufWriter::new(io::stdout().lock());
    let done = if a.json { serde_json::to_writer_pretty(&mut out, &report).map_err(Into::into).and_then(|_| writeln!(out)) } else { show(&mut out, &report, &a, &root, &home) };
    match done.and_then(|_| out.flush()) {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e.into()),
        _ => Ok(()),
    }
}

fn plural(n: u64, one: &str) -> String {
    let many = match one.strip_suffix('y') {
        Some(s) => format!("{s}ies"),
        None if one.ends_with("sh") => format!("{one}es"),
        None => format!("{one}s"),
    };
    format!("{n} {}", if n == 1 { one } else { &many })
}

fn describe(r: &Repo) -> String {
    let mut parts = vec![];
    if let Some(p) = &r.problem {
        parts.push(format!("could not be checked ({p})"));
    }
    if r.commits > 0 {
        let commits = plural(r.commits, "commit");
        parts.push(match r.no_server {
            Some(why) => format!("{why}: {commits} only here"),
            None if r.branches.is_empty() => format!("{commits} not pushed"),
            None => format!("{commits} not pushed ({}{})", r.branches.iter().take(3).cloned().collect::<Vec<_>>().join(", "), if r.branches.len() > 3 { ", …" } else { "" }),
        });
    }
    if let (0, Some(why), false) = (r.commits, r.no_server, r.safe()) {
        parts.push(why.into());
    }
    if r.stashes > 0 {
        parts.push(plural(r.stashes as u64, "stash"));
    }
    if !r.files.is_empty() {
        parts.push(plural(r.files.len() as u64, "uncommitted file"));
    }
    if !r.hidden.is_empty() {
        parts.push(format!("{} git was told not to watch", plural(r.hidden.len() as u64, "file")));
    }
    parts.join(", ")
}

fn show(out: &mut impl Write, r: &Report, a: &Args, root: &Path, home: &Path) -> io::Result<()> {
    let short = |p: &Path| {
        let text = match p.strip_prefix(home) {
            Ok(q) if q.as_os_str().is_empty() => "~".into(),
            Ok(q) => format!("~/{}", q.display()),
            Err(_) => p.display().to_string(),
        };
        // A file name can hold codes that change what the terminal shows.
        text.chars().map(|c| if c.is_control() { '?' } else { c }).collect::<String>()
    };
    let limit = |n: usize| if a.all { usize::MAX } else { n };
    let more = |out: &mut dyn Write, total: usize, n: usize| if total > limit(n) { writeln!(out, "  … {} more, see --all", total - n) } else { Ok(()) };

    let risky: Vec<&Repo> = r.repos.iter().filter(|x| !x.safe()).collect();
    if !r.keys.is_empty() {
        writeln!(out, "Keys and secrets with no other copy found ({})", r.keys.len())?;
        for k in r.keys.iter().take(limit(12)) {
            writeln!(out, "  {}  ({})", short(&k.path), k.what)?;
        }
        more(out, r.keys.len(), 12)?;
        writeln!(out)?;
    }
    if !risky.is_empty() {
        writeln!(out, "Git work no server has ({} of {})", risky.len(), plural(r.repos.len() as u64, "repository"))?;
        for x in risky.iter().take(limit(15)) {
            writeln!(out, "  {}\n      {}", short(&x.path), describe(x))?;
            if a.all {
                for f in x.files.iter().chain(&x.hidden) {
                    writeln!(out, "      - {}", short(f))?;
                }
            }
        }
        more(out, risky.len(), 15)?;
        writeln!(out)?;
    }
    for (app, title, n) in [(false, "Your files", 12), (true, "Settings and app data", 6)] {
        let groups: Vec<_> = r.groups.iter().filter(|g| g.app == app).collect();
        if groups.is_empty() {
            continue;
        }
        writeln!(out, "{title} {}: {} in {}", if a.backup.is_empty() { "outside git (no --backup given)" } else { "in no backup" }, size(groups.iter().map(|g| g.bytes).sum()), plural(groups.iter().map(|g| g.files).sum(), "file"))?;
        for g in groups.iter().take(limit(n)) {
            let loose = if g.path == root { " (loose files)" } else { "" };
            writeln!(out, "  {:>8}  {}{loose}  ({})", size(g.bytes), short(&g.path), plural(g.files, "file"))?;
            if a.all {
                for f in &g.names {
                    writeln!(out, "            - {}", short(f))?;
                }
            }
        }
        more(out, groups.len(), n)?;
        writeln!(out)?;
    }

    if r.safe_repos > 0 {
        writeln!(out, "{} fully on a server or in a backup.", plural(r.safe_repos as u64, "repository"))?;
    }
    if !a.backup.is_empty() {
        writeln!(out, "{} in a backup, by {}.", plural(r.backed_up, "loose file"), if a.verify { "content" } else { "name, size and time (--verify compares content)" })?;
        if r.backed_up == 0 {
            writeln!(out, "No file was found in the backup. Is it the right folder, laid out like {}?", short(root))?;
        }
    }
    let tags: u64 = r.repos.iter().map(|x| x.tag_commits).sum();
    if tags > 0 {
        writeln!(out, "{} reachable only from tags. They may already be on the server.", plural(tags, "commit"))?;
    }
    let ignored: Vec<PathBuf> = r.repos.iter().flat_map(|x| x.ignored.iter().map(|i| x.path.join(i))).collect();
    for (list, title) in [(&ignored, "Ignored by git, so please look yourself"), (&r.not_seen, "Not looked at (other disk, link, or no permission)"), (&r.skipped, "Skipped, as it can be downloaded or built again")] {
        if list.is_empty() {
            continue;
        }
        writeln!(out, "{title}: {}", list.len())?;
        if a.all {
            for p in list {
                writeln!(out, "  {}", short(p))?;
            }
        }
    }
    writeln!(out, "\nWhat a server has is as of your last push or fetch. Synced folders are not known: name them with --safe.")
}
