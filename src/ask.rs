//! What a person asks for, checked before anything is searched. The command line and the window both start here.
use crate::{backup::Backups, disk::{self, Apart}, scan::{Report, Scan}, watch::Watch};
use anyhow::{Context, Result, bail};
use std::{collections::HashSet, path::{Path, PathBuf}, sync::Arc};

#[derive(Default, Clone, Debug)]
pub struct Ask {
    /// None for the home folder.
    pub dir: Option<PathBuf>,
    pub backups: Vec<PathBuf>,
    pub safe: Vec<PathBuf>,
    pub verify: bool,
    pub allow_same_disk: bool,
    /// Keep the name of every file, not only how many there are.
    pub names: bool,
}
#[derive(Debug)]
pub struct Ready {
    pub root: PathBuf,
    pub home: PathBuf,
    /// Why a backup may be worth less than it seems.
    pub warnings: Vec<String>,
    /// Folders that look synced and were not called safe.
    pub maybe_synced: Vec<PathBuf>,
    backups: Vec<PathBuf>,
    leave: HashSet<PathBuf>,
    other_disks: HashSet<PathBuf>,
    verify: bool,
    names: bool,
}

pub fn home() -> Result<PathBuf> {
    real(&std::env::home_dir().context("no home folder")?)
}
fn real(p: &Path) -> Result<PathBuf> {
    disk::real(p).with_context(|| format!("cannot open {}", p.display()))
}

impl Ask {
    pub fn check(&self) -> Result<Ready> {
        disk::prepare();
        let home = home()?;
        let root = self.dir.as_ref().map_or(Ok(home.clone()), |d| real(d))?;
        if !root.is_dir() {
            bail!("{} is not a folder", disk::plain(&root).display());
        }
        let backups = self.backups.iter().map(|b| real(b)).collect::<Result<Vec<_>>>()?;
        let safe = self.safe.iter().map(|s| real(s)).collect::<Result<Vec<_>>>()?;
        let other_disks = disk::mounted()?.into_iter().filter(|m| *m != root).collect();
        let mut warnings = vec![];
        for b in &backups {
            if root.starts_with(b) {
                bail!("{} is inside the backup {}", disk::plain(&root).display(), disk::plain(b).display());
            }
            if !self.allow_same_disk {
                match on_another_disk(b, &root)? {
                    Backup::Fine => {}
                    Backup::Unsure(why) => warnings.push(why),
                    Backup::Refused(why) => return Err(SameDisk(why).into()),
                }
            }
        }
        let maybe_synced = disk::maybe_synced(&home).into_iter().filter(|p| p.starts_with(&root) && !safe.iter().chain(&backups).any(|s| p.starts_with(s))).collect();
        let leave = backups.iter().chain(&safe).cloned().collect();
        Ok(Ready { root, home, warnings, maybe_synced, backups, leave, other_disks, verify: self.verify, names: self.names })
    }
}
impl Ready {
    /// None when it was stopped.
    pub fn run(&self, watch: &Arc<Watch>) -> Option<Report> {
        let backups = Backups::new(self.backups.clone(), &self.root, &self.home, self.verify, watch.clone());
        let report = Scan { root: &self.root, home: &self.home, backups: &backups, leave: &self.leave, other_disks: &self.other_disks, names: self.names }.run();
        (!watch.stopped()).then_some(report)
    }
}

/// A backup that was refused. The window asks what to do, and the command line names the option for it.
#[derive(Debug)]
pub struct SameDisk(pub String);
impl std::fmt::Display for SameDisk {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} To count it anyway, add --allow-same-disk.", self.0)
    }
}
impl std::error::Error for SameDisk {}

#[derive(PartialEq, Debug)]
pub enum Backup {
    Fine,
    Unsure(String),
    /// It would die together with the original.
    Refused(String),
}
pub fn on_another_disk(backup: &Path, scanned: &Path) -> Result<Backup> {
    let (shown, original) = (disk::plain(backup), disk::plain(scanned));
    if let Some(server) = disk::server(backup).filter(|s| disk::this_computer(s)) {
        return Ok(Backup::Refused(format!("{} is a share on this computer ({server}), so it may be on the same disk as {}.\nName the folder itself.", shown.display(), original.display())));
    }
    let (there, here) = (disk::disks(backup)?, disk::disks(scanned)?);
    Ok(match disk::apart(&there, &here) {
        Apart::Yes => Backup::Fine,
        Apart::Unsure(why) => {
            let which = if there.doubt.is_some() || there.names.is_empty() { shown } else { original };
            Backup::Unsure(format!("{} {why}. Make sure yourself that the backup is on another disk.", which.display()))
        }
        Apart::No(shared) => Backup::Refused(format!("{} is on the same disk ({shared}) as {}. It would be lost too, so it is not a backup.\nIs the backup disk mounted?", shown.display(), original.display())),
    })
}
