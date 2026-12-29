//! Is the same file in a backup, and is that backup really on another disk?
use anyhow::{Context, Result, bail};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{BufReader, Read},
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
};

pub struct Backups {
    pub roots: Vec<PathBuf>,
    pub verify: bool,
    /// A folder is copied under different names: `Documents`, `me/Documents`, `home/me/Documents`.
    bases: Vec<PathBuf>,
}

impl Backups {
    pub fn new(roots: Vec<PathBuf>, scanned: &Path, home: &Path, verify: bool) -> Self {
        let mut bases: Vec<PathBuf> = vec![scanned.into()];
        bases.extend(scanned.parent().map(Into::into));
        if scanned.starts_with(home) {
            bases.push(home.into());
            bases.extend(home.parent().map(Into::into));
        }
        bases.push("/".into());
        bases.dedup();
        Self { roots, verify, bases }
    }
    /// Every place in the backups where `path` might be.
    pub fn places<'a>(&'a self, path: &'a Path) -> impl Iterator<Item = PathBuf> + 'a {
        self.roots.iter().flat_map(move |root| {
            self.bases.iter().filter_map(move |base| {
                let place = root.join(path.strip_prefix(base).ok()?);
                // A link that leads out of the backup, perhaps to the original, is not a copy.
                let real = place.canonicalize().ok()?;
                real.starts_with(root).then_some(real)
            })
        })
    }
    pub fn has(&self, file: &Path) -> bool {
        self.places(file).any(|copy| same(file, &copy, self.verify).unwrap_or(false))
    }
}

fn same(a: &Path, b: &Path, verify: bool) -> std::io::Result<bool> {
    let (x, y) = (fs::symlink_metadata(a)?, fs::metadata(b)?);
    if !x.is_file() || !y.is_file() || x.len() != y.len() {
        return Ok(false);
    }
    if verify {
        return same_bytes(a, b);
    }
    // USB drives keep time in steps of two seconds.
    let (s, t) = (x.modified()?, y.modified()?);
    Ok(s.duration_since(t).or_else(|_| t.duration_since(s)).is_ok_and(|d| d.as_secs() <= 2))
}
fn same_bytes(a: &Path, b: &Path) -> std::io::Result<bool> {
    let (mut a, mut b) = (BufReader::new(File::open(a)?), BufReader::new(File::open(b)?));
    let (mut x, mut y) = (vec![0; 1 << 16], vec![0; 1 << 16]);
    loop {
        let n = a.read(&mut x)?;
        if n == 0 {
            return Ok(b.read(&mut y)? == 0);
        }
        if b.read_exact(&mut y[..n]).is_err() || x[..n] != y[..n] {
            return Ok(false);
        }
    }
}

pub struct Mount {
    pub at: PathBuf,
    source: String,
}
pub fn mounts() -> Result<Vec<Mount>> {
    let table = fs::read_to_string("/proc/self/mountinfo").context("cannot read the list of mounted disks")?;
    Ok(table
        .lines()
        .filter_map(|l| {
            let (left, right) = l.split_once(" - ")?;
            Some(Mount { at: unescape(left.split(' ').nth(4)?), source: right.split(' ').nth(1)?.into() })
        })
        .collect())
}
fn unescape(s: &str) -> PathBuf {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        match b.get(i + 1..i + 4).and_then(|o| u8::from_str_radix(std::str::from_utf8(o).ok()?, 8).ok()) {
            Some(c) if b[i] == b'\\' => { out.push(c); i += 4; }
            _ => { out.push(b[i]); i += 1; }
        }
    }
    std::ffi::OsString::from_vec(out).into()
}

/// The physical disks under a path, seen through partitions and encryption. Falls back to the name of the mount.
pub fn disks(path: &Path, mounts: &[Mount]) -> BTreeSet<String> {
    // The last of equal mount points is the one in use.
    let Some(mount) = mounts.iter().filter(|m| path.starts_with(&m.at)).max_by_key(|m| m.at.components().count()) else { return BTreeSet::new() };
    let mut found = BTreeSet::new();
    match fs::canonicalize(&mount.source).ok().filter(|p| p.starts_with("/dev")).and_then(|p| Some(p.file_name()?.to_str()?.to_owned())) {
        Some(device) => below(&device, &mut found),
        None => { found.insert(mount.source.clone()); }
    }
    found
}
fn below(device: &str, found: &mut BTreeSet<String>) {
    let sys = Path::new("/sys/class/block").join(device);
    let under: Vec<_> = fs::read_dir(sys.join("slaves")).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
    if !under.is_empty() {
        under.iter().for_each(|d| below(d, found));
    } else if sys.join("partition").exists() {
        let parent = sys.canonicalize().ok().and_then(|p| Some(p.parent()?.file_name()?.to_str()?.to_owned()));
        found.insert(parent.unwrap_or_else(|| device.into()));
    } else {
        found.insert(device.into());
    }
}

/// Refuses a backup that would die together with the original.
pub fn on_another_disk(backup: &Path, scanned: &Path, mounts: &[Mount]) -> Result<()> {
    if let Some(shared) = disks(backup, mounts).intersection(&disks(scanned, mounts)).next() {
        bail!("{} is on the same disk ({shared}) as {}. It would be lost too, so it is not a backup.\nIs the backup disk mounted? To count it anyway, add --allow-same-disk.", backup.display(), scanned.display());
    }
    Ok(())
}
