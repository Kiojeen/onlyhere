use anyhow::Result;
use clap::Parser;
use onlyhere::{ask::{Ask, Ready}, disk::plain, git::{self, Repo}, plural, scan::Report, size};
use std::{io::{self, Write}, path::{MAIN_SEPARATOR, Path, PathBuf}};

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
    let ask = Ask { dir: a.dir.clone(), backups: a.backup.clone(), safe: a.safe.clone(), verify: a.verify, allow_same_disk: a.allow_same_disk, names: a.all || a.json };
    let ready = ask.check()?;
    for w in &ready.warnings {
        eprintln!("Warning: {w}");
    }
    let Some(report) = ready.run(&Default::default()) else { return Ok(()) };
    if !report.repos.is_empty() && git::program().is_none() {
        eprintln!("Warning: {}.", git::MISSING);
    }

    let mut out = io::BufWriter::new(io::stdout().lock());
    let done = if a.json { serde_json::to_writer_pretty(&mut out, &report).map_err(Into::into).and_then(|_| writeln!(out)) } else { show(&mut out, &report, &a, &ready) };
    match done.and_then(|_| out.flush()) {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e.into()),
        _ => Ok(()),
    }
}

fn show(out: &mut impl Write, r: &Report, a: &Args, Ready { root, home, maybe_synced, .. }: &Ready) -> io::Result<()> {
    let short = |p: &Path| {
        let text = match p.strip_prefix(home) {
            Ok(q) if q.as_os_str().is_empty() => "~".into(),
            Ok(q) => format!("~{MAIN_SEPARATOR}{}", q.display()),
            Err(_) => plain(p).display().to_string(),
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
            writeln!(out, "  {}\n      {}", short(&x.path), x.describe())?;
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
            let loose = if g.path == *root { " (loose files)" } else { "" };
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
    for (list, title) in [(&ignored, "Ignored by git, so please look yourself"), (&r.online, "Only in the cloud, so not only here"), (&r.not_seen, "Not looked at (other disk, link, or no permission)"), (&r.skipped, "Skipped, as it can be downloaded or built again")] {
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
    // Linux has no such folders of its own, so there it would only be noise.
    for p in maybe_synced.iter().filter(|_| cfg!(any(windows, target_os = "macos"))) {
        writeln!(out, "{} looks like a synced folder. If it is, add --safe \"{}\"", short(p), plain(p).display())?;
    }
    writeln!(out, "\nWhat a server has is as of your last push or fetch. Synced folders are not known: name them with --safe.")
}
