//! Is the same file in a backup?
use crate::{disk::{self, Content}, watch::Watch};
use std::{
    fs,
    io::{self, BufReader, Read},
    path::{Component, Path, PathBuf, Prefix},
    sync::Arc,
    time::SystemTime,
};

pub struct Backups {
    pub roots: Vec<PathBuf>,
    pub verify: bool,
    pub watch: Arc<Watch>,
    /// A folder is copied under different names: `Documents`, `me/Documents`, `home/me/Documents`, and on Windows `C/Users/me/Documents`.
    /// Each is a folder on this computer, and what stands in its place in the backup.
    bases: Vec<(PathBuf, String)>,
}

impl Backups {
    pub fn new(roots: Vec<PathBuf>, scanned: &Path, home: &Path, verify: bool, watch: Arc<Watch>) -> Self {
        let mut bases: Vec<&Path> = vec![scanned];
        bases.extend(scanned.parent());
        if scanned.starts_with(home) {
            bases.push(home);
            bases.extend(home.parent());
        }
        let top = scanned.ancestors().last().unwrap_or(Path::new("/"));
        bases.push(top);
        bases.dedup();
        let mut bases: Vec<(PathBuf, String)> = bases.into_iter().map(|b| (b.into(), String::new())).collect();
        if let Some(Component::Prefix(p)) = scanned.components().next() && let Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) = p.kind() {
            bases.push((top.into(), (letter as char).into()));
        }
        Self { roots, verify, watch, bases }
    }
    /// Every place in the backups where `path` might be.
    pub fn places<'a>(&'a self, path: &'a Path) -> impl Iterator<Item = PathBuf> + 'a {
        self.roots.iter().flat_map(move |root| {
            self.bases.iter().filter_map(move |(base, instead)| inside(root, &root.join(instead).join(path.strip_prefix(base).ok()?)))
        })
    }
    pub fn has(&self, file: &Path) -> bool {
        file.parent().is_some_and(|dir| self.has_in(&self.places(dir).collect::<Vec<_>>(), file))
    }
    /// The same when the places of its folder are known already, which saves many questions for a folder full of files.
    pub fn has_in(&self, places: &[PathBuf], file: &Path) -> bool {
        let Some(name) = file.file_name() else { return false };
        places.iter().any(|p| self.same(file, &p.join(name)).unwrap_or(false))
    }

    fn same(&self, a: &Path, b: &Path) -> io::Result<bool> {
        let (x, mut y, mut b) = (fs::symlink_metadata(a)?, fs::symlink_metadata(b)?, b.to_owned());
        if y.is_symlink() {
            let Some(real) = self.roots.iter().filter(|r| b.starts_with(r)).find_map(|r| inside(r, &b)) else { return Ok(false) };
            (y, b) = (fs::metadata(&real)?, real);
        }
        // A copy that is itself only in the cloud is not on the backup disk.
        if !x.is_file() || !y.is_file() || x.len() != y.len() || disk::content(&y) != Content::Here {
            return Ok(false);
        }
        Ok(match (self.verify, times(x.modified()?, y.modified()?)) {
            (false, Times::Same) => true,
            (false, Times::Other) => false,
            _ => self.same_bytes(a, &b)?,
        })
    }
    fn same_bytes(&self, a: &Path, b: &Path) -> io::Result<bool> {
        let (mut a, mut b) = (BufReader::new(disk::open(a)?), BufReader::new(disk::open(b)?));
        let (mut x, mut y) = (vec![0; 1 << 16], vec![0; 1 << 16]);
        loop {
            let n = a.read(&mut x)?;
            if n == 0 {
                return Ok(b.read(&mut y)? == 0);
            }
            if self.watch.stopped() || b.read_exact(&mut y[..n]).is_err() || x[..n] != y[..n] {
                return Ok(false);
            }
        }
    }
}

/// A link that leads out of the backup, perhaps to the original, is not a copy.
fn inside(root: &Path, place: &Path) -> Option<PathBuf> {
    disk::real(place).ok().filter(|real| real.starts_with(root))
}

#[derive(PartialEq, Debug)]
enum Times {
    Same,
    /// The same but for whole hours. Not enough to trust, so the content decides.
    Shifted,
    Other,
}
/// USB drives (FAT and exFAT) keep time in steps of two seconds. FAT also keeps the time on the clock and not which time zone it was,
/// so with summer time or on a journey all its files seem to move by whole hours.
fn times(a: SystemTime, b: SystemTime) -> Times {
    const MOST: u64 = 26 * 3600; // from UTC-12 to UTC+14
    let apart = a.duration_since(b).unwrap_or_else(|e| e.duration()).as_secs();
    match apart {
        0..=2 => Times::Same,
        _ if apart <= MOST + 2 && (apart + 2) % 3600 <= 4 => Times::Shifted,
        _ => Times::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn only_a_shift_of_whole_hours_is_worth_a_look_at_the_content() {
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        for (seconds, want) in [(0, Times::Same), (2, Times::Same), (3, Times::Other), (1800, Times::Other), (3597, Times::Other), (3598, Times::Shifted), (3600, Times::Shifted), (3602, Times::Shifted), (3603, Times::Other), (7200, Times::Shifted), (26 * 3600, Times::Shifted), (27 * 3600, Times::Other)] {
            assert_eq!(times(t, t + Duration::from_secs(seconds)), want, "{seconds}");
            assert_eq!(times(t + Duration::from_secs(seconds), t), want, "-{seconds}");
        }
    }
}
