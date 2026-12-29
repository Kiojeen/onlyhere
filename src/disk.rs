//! What differs between Windows, Linux and macOS: how paths are written, files that are only in the cloud,
//! and which physical disk a folder is on.
use anyhow::Result;
use std::{
    collections::{BTreeSet, HashSet},
    fs::{self, File, Metadata},
    io,
    path::{Path, PathBuf},
};

/// Call once, before anything is read.
pub fn prepare() {
    // Windows can hide from a program that a file is only in the cloud. Ask to be told.
    #[cfg(windows)]
    unsafe {
        windows_sys::Wdk::Storage::FileSystem::RtlSetProcessPlaceholderCompatibilityMode(2 /* PHCM_EXPOSE_PLACEHOLDERS */);
    }
    // Reading a file that is only in iCloud then fails instead of downloading it, also for the git we start.
    #[cfg(target_os = "macos")]
    unsafe {
        unsafe extern "C" {
            fn setiopolicy_np(kind: libc::c_int, scope: libc::c_int, policy: libc::c_int) -> libc::c_int;
        }
        setiopolicy_np(3 /* VFS_MATERIALIZE_DATALESS_FILES */, 0 /* PROCESS */, 1 /* OFF */);
    }
}

/// The one true spelling of a place: links, `..`, short names and letter case are resolved.
pub fn real(p: &Path) -> io::Result<PathBuf> {
    match p.canonicalize() {
        // VeraCrypt volumes and some RAM disks open fine but cannot name themselves.
        #[cfg(windows)]
        Err(e) if e.kind() != io::ErrorKind::NotFound && fs::symlink_metadata(p).is_ok() => {
            let full = std::path::absolute(p)?;
            let link = |a: &Path| fs::symlink_metadata(a).map_or(true, |m| m.is_symlink());
            if full.ancestors().any(link) { Err(e) } else { Ok(windows::long(full)) }
        }
        other => other,
    }
}

/// A path as people write it. Inside the program Windows paths start with `\\?\`, which allows long and odd names.
pub fn plain(p: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        use std::{ffi::OsString, path::{Component, Prefix}};
        if let Some(Component::Prefix(prefix)) = p.components().next() {
            let mut start = match prefix.kind() {
                Prefix::VerbatimDisk(d) => OsString::from(format!("{}:", d as char)),
                Prefix::VerbatimUNC(server, share) => [r"\\".as_ref(), server, r"\".as_ref(), share].into_iter().collect(),
                _ => return p.into(),
            };
            start.push(p.components().skip(1).collect::<PathBuf>());
            return start.into();
        }
    }
    p.into()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Content {
    Here,
    /// Only in the cloud: reading it would download it.
    Online,
    /// Marked as not here, by something other than a cloud service. It is not opened, and not called safe.
    Unsure,
}
pub fn content(m: &Metadata) -> Content {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        cloud_bits(m.file_attributes(), m.is_dir())
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        const SF_DATALESS: u32 = 0x4000_0000;
        if m.st_flags() & SF_DATALESS != 0 { Content::Online } else { Content::Here }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = m;
        Content::Here
    }
}
#[cfg(any(windows, test))]
fn cloud_bits(attributes: u32, folder: bool) -> Content {
    const REPARSE_POINT: u32 = 0x400;
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    let has = |bits: u32| attributes & bits != 0;
    match folder {
        // Listing a folder downloads no contents, so only a folder that does not exist here at all is left alone.
        true if has(RECALL_ON_OPEN) && has(REPARSE_POINT) => Content::Online,
        true => Content::Here,
        // Anyone can set the offline mark on a normal file, so alone it proves nothing.
        false if has(RECALL_ON_DATA_ACCESS) || has(REPARSE_POINT) && has(OFFLINE | RECALL_ON_OPEN) => Content::Online,
        false if has(OFFLINE | RECALL_ON_OPEN) => Content::Unsure,
        false => Content::Here,
    }
}
/// The same for an entry of a folder. Linux has no such files, and is not asked.
pub fn content_of(e: &fs::DirEntry) -> Content {
    if cfg!(any(windows, target_os = "macos")) { e.metadata().map_or(Content::Here, |m| content(&m)) } else { Content::Here }
}
/// True when anything below is only in the cloud, so that a program reading it would download it.
pub fn partly_online(dir: &Path) -> bool {
    cfg!(any(windows, target_os = "macos"))
        && fs::read_dir(dir).is_ok_and(|all| all.flatten().any(|e| content_of(&e) != Content::Here || e.file_type().is_ok_and(|t| t.is_dir()) && partly_online(&e.path())))
}
/// A folder that a cloud service manages. Cheap to ask, unlike looking at everything in it.
pub fn cloud_folder(e: &fs::DirEntry) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        e.metadata().is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 != 0)
    }
    #[cfg(not(windows))]
    {
        let _ = e;
        false
    }
}

/// Opens a file for reading, unless that would download it.
pub fn open(path: &Path) -> io::Result<File> {
    if content(&fs::metadata(path)?) != Content::Here {
        return Err(io::Error::other("its content is not on this computer"));
    }
    let mut o = File::options();
    o.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_NO_RECALL);
    }
    o.open(path)
}

/// Another disk can be mounted on a folder. Windows treats that like a link, but its name stays inside the folder.
pub fn other_volume(link: &Path) -> bool {
    cfg!(windows) && fs::read_link(link).is_ok_and(|to| to.to_string_lossy().contains("Volume{"))
}

/// Folders below home that cloud services usually fill. Only good for a suggestion: being there does not prove that they sync.
pub fn maybe_synced(home: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"].iter().filter_map(std::env::var_os).map(Into::into).filter(|_| cfg!(windows)).collect();
    found.extend(["OneDrive", "Dropbox", "Google Drive", "iCloudDrive", "Nextcloud", "Library/Mobile Documents", "Library/CloudStorage"].iter().map(|n| home.join(n)));
    let mut found: Vec<PathBuf> = found.iter().filter(|p| p.is_dir()).filter_map(|p| real(p).ok()).collect();
    found.sort();
    found.dedup();
    found
}

/// The physical disks a folder is on. `doubt` says why that is not certain, and follows the name of the folder.
#[derive(Default, Debug)]
pub struct Disks {
    pub names: BTreeSet<String>,
    pub doubt: Option<String>,
}
#[cfg(any(windows, target_os = "macos"))]
impl Disks {
    fn unsure(why: &str) -> Self {
        Disks { doubt: Some(why.into()), ..Default::default() }
    }
}
#[derive(PartialEq, Debug)]
pub enum Apart {
    Yes,
    /// They share this disk.
    No(String),
    Unsure(String),
}
/// Would the backup outlive the disk of the original? One shared disk is enough for a no, as a volume that spans disks dies with any of them.
pub fn apart(backup: &Disks, original: &Disks) -> Apart {
    if let Some(shared) = backup.names.intersection(&original.names).next() {
        return Apart::No(shared.clone());
    }
    match backup.doubt.as_ref().or(original.doubt.as_ref()) {
        Some(why) => Apart::Unsure(why.clone()),
        None if backup.names.is_empty() || original.names.is_empty() => Apart::Unsure(UNKNOWN.into()),
        None => Apart::Yes,
    }
}
const UNKNOWN: &str = "is on a volume whose physical disk cannot be found out";
#[cfg(any(windows, target_os = "macos"))]
const NETWORK: &str = "is on a network drive, and it cannot be checked which disk that is";
#[cfg(any(windows, target_os = "macos", test))]
const IMAGE: &str = "is on a virtual disk or a storage pool, which may be kept on the same physical disk";

/// A name for this computer itself.
pub fn this_computer(host: &str) -> bool {
    let host = host.to_lowercase();
    let own = || std::env::var("COMPUTERNAME").is_ok_and(|n| host.split('.').next() == Some(&n.to_lowercase()));
    matches!(host.as_str(), "localhost" | "[::1]" | "::1") || host.strip_prefix("127.").is_some_and(|r| r.split('.').all(|n| n.parse::<u8>().is_ok())) || cfg!(windows) && (matches!(host.as_str(), "." | "?" | "wsl$" | "wsl.localhost") || own())
}
/// The computer in `\\computer\share\...`.
pub fn server(path: &Path) -> Option<String> {
    use std::path::{Component, Prefix};
    match path.components().next()? {
        Component::Prefix(p) => match p.kind() {
            Prefix::UNC(server, _) | Prefix::VerbatimUNC(server, _) => Some(server.to_string_lossy().into()),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub use linux::{disks, mounted};
#[cfg(target_os = "macos")]
pub use macos::{disks, mounted};
#[cfg(windows)]
pub use windows::disks;

/// Folders where another disk begins. On Windows those are links, and links are not followed anyway.
#[cfg(windows)]
pub fn mounted() -> Result<HashSet<PathBuf>> {
    Ok(HashSet::new())
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{
        ffi::{OsStr, OsString, c_void},
        os::windows::{ffi::{OsStrExt, OsStringExt}, fs::OpenOptionsExt, io::AsRawHandle},
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{Foundation::*, Storage::FileSystem::*, System::{IO::DeviceIoControl, Ioctl::*}};

    pub fn long(p: PathBuf) -> PathBuf {
        if p.as_os_str().as_encoded_bytes().starts_with(br"\\") {
            return p;
        }
        let mut all = OsString::from(r"\\?\");
        all.push(p);
        all.into()
    }
    fn wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain([0]).collect()
    }
    fn text(w: &[u16]) -> OsString {
        OsString::from_wide(&w[..w.iter().position(|c| *c == 0).unwrap_or(w.len())])
    }

    pub fn disks(path: &Path) -> Result<Disks> {
        if let Some(server) = server(path) {
            let share = plain(path).components().next().map(|c| c.as_os_str().to_string_lossy().to_lowercase());
            return Ok(Disks { names: share.into_iter().collect(), doubt: Some(if this_computer(&server) { "is a share on this very computer" } else { NETWORK }.into()) });
        }
        let path = wide(path.as_os_str());
        let (mut top, mut volume) = (vec![0u16; 1 << 15], [0u16; 64]);
        // SAFETY: every text ends with a zero, and each length is that of the buffer beside it.
        let known = unsafe {
            if GetVolumePathNameW(path.as_ptr(), top.as_mut_ptr(), top.len() as u32) == 0 {
                return Ok(Disks::unsure(UNKNOWN));
            }
            if GetDriveTypeW(top.as_ptr()) == 4 /* DRIVE_REMOTE */ {
                return Ok(Disks::unsure(NETWORK));
            }
            GetVolumeNameForVolumeMountPointW(top.as_ptr(), volume.as_mut_ptr(), volume.len() as u32) != 0
        };
        if !known {
            return Ok(Disks::unsure(UNKNOWN));
        }
        // With a slash at the end this would be the top folder and not the volume.
        let volume = text(&volume).to_string_lossy().trim_end_matches('\\').to_owned();
        let Some(numbers) = extents(&volume).filter(|n| !n.is_empty()) else { return Ok(Disks::unsure(UNKNOWN)) };
        let doubt = numbers.iter().any(|n| behind(*n).is_none_or(|bus| [BusTypeVirtual, BusTypeFileBackedVirtual, BusTypeSpaces].contains(&bus)));
        Ok(Disks { names: numbers.iter().map(|n| format!("disk {n}")).collect(), doubt: doubt.then(|| IMAGE.into()) })
    }
    /// Asks a volume or disk a question. It is opened for its properties only, which needs no special rights.
    fn ask(device: &str, question: u32, input: &[u8], size: usize) -> Option<Vec<u64>> {
        let file = File::options().access_mode(0).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).open(device).ok()?;
        let mut size = size;
        loop {
            let (mut out, mut got) = (vec![0u64; size.div_ceil(8)], 0);
            let from = if input.is_empty() { null() } else { input.as_ptr().cast::<c_void>() };
            // SAFETY: both buffers have the length that is passed, and the handle stays open.
            let ok = unsafe { DeviceIoControl(file.as_raw_handle(), question, from, input.len() as u32, out.as_mut_ptr().cast(), (out.len() * 8) as u32, &mut got, null_mut()) };
            if ok != 0 {
                return Some(out);
            }
            if size > 1 << 20 || !matches!(unsafe { GetLastError() }, ERROR_MORE_DATA | ERROR_INSUFFICIENT_BUFFER) {
                return None;
            }
            size *= 4;
        }
    }
    /// The numbers of the disks a volume lies on. More than one when it is striped, mirrored or spanned.
    fn extents(volume: &str) -> Option<BTreeSet<u32>> {
        let out = ask(volume, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, &[], 256)?;
        let count = out[0] as u32 as usize;
        // Each part is three numbers of eight bytes: the disk, where it starts, and how long it is.
        (0..count).map(|i| out.get(1 + i * 3).map(|n| *n as u32)).collect()
    }
    /// How the disk is connected.
    fn behind(disk: u32) -> Option<STORAGE_BUS_TYPE> {
        // All zeros asks for the general description of the device.
        let out = ask(&format!(r"\\.\PhysicalDrive{disk}"), IOCTL_STORAGE_QUERY_PROPERTY, &[0; size_of::<STORAGE_PROPERTY_QUERY>()], 1024)?;
        // SAFETY: the buffer is larger than the description, and aligned to eight bytes.
        Some(unsafe { (*out.as_ptr().cast::<STORAGE_DEVICE_DESCRIPTOR>()).BusType })
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod linux {
    use super::*;
    use anyhow::Context;
    use std::os::unix::ffi::OsStringExt;

    struct Mount {
        at: PathBuf,
        source: String,
    }
    fn mounts() -> Result<Vec<Mount>> {
        let table = fs::read_to_string("/proc/self/mountinfo").context("cannot read the list of mounted disks")?;
        Ok(table
            .lines()
            .filter_map(|l| {
                let (left, right) = l.split_once(" - ")?;
                let mut right = right.split(' ');
                let (kind, source) = (right.next()?, right.next()?);
                // Every part of a ZFS pool is on the same disks.
                let source = if kind == "zfs" { source.split('/').next()? } else { source };
                Some(Mount { at: unescape(left.split(' ').nth(4)?), source: source.into() })
            })
            .collect())
    }
    pub fn mounted() -> Result<HashSet<PathBuf>> {
        Ok(mounts()?.into_iter().map(|m| m.at).collect())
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

    /// Seen through partitions and encryption. Falls back to the name of the mount, which is that of the server for a network drive.
    pub fn disks(path: &Path) -> Result<Disks> {
        let mounts = mounts()?;
        let mut names = BTreeSet::new();
        // The last of equal mount points is the one in use.
        if let Some(mount) = mounts.iter().filter(|m| path.starts_with(&m.at)).max_by_key(|m| m.at.components().count()) {
            match fs::canonicalize(&mount.source).ok().filter(|p| p.starts_with("/dev")).and_then(|p| Some(p.file_name()?.to_str()?.to_owned())) {
                Some(device) => below(&device, &mut names),
                None => { names.insert(mount.source.clone()); }
            }
        }
        Ok(Disks { names, doubt: None })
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
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::{ffi::{CStr, CString, OsStr}, os::unix::ffi::OsStrExt, process::Command};

    fn text(t: &[libc::c_char]) -> &[u8] {
        // SAFETY: the system ends these fixed fields with a zero.
        unsafe { CStr::from_ptr(t.as_ptr()) }.to_bytes()
    }
    pub fn mounted() -> Result<HashSet<PathBuf>> {
        // SAFETY: the first call asks for the count, the second fills at most that many entries.
        let list = unsafe {
            let room = libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT).max(0) as usize + 8;
            let mut list: Vec<libc::statfs> = Vec::with_capacity(room);
            let got = libc::getfsstat(list.as_mut_ptr(), (room * size_of::<libc::statfs>()) as i32, libc::MNT_NOWAIT);
            list.set_len(got.clamp(0, room as i32) as usize);
            list
        };
        Ok(list.iter().map(|m| OsStr::from_bytes(text(&m.f_mntonname)).into()).collect())
    }
    pub fn disks(path: &Path) -> Result<Disks> {
        let name = CString::new(path.as_os_str().as_bytes())?;
        // SAFETY: a plain struct that the call fills.
        let mut fs: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statfs(name.as_ptr(), &mut fs) } != 0 {
            return Ok(Disks::unsure(UNKNOWN));
        }
        let source = String::from_utf8_lossy(text(&fs.f_mntfromname)).into_owned();
        if fs.f_flags & libc::MNT_LOCAL as u32 == 0 {
            return Ok(Disks { names: [source].into(), doubt: Some(NETWORK.into()) });
        }
        // A mounted snapshot is called `name@/dev/disk3s5`.
        let Some(at) = source.find("/dev/disk") else { return Ok(Disks::unsure(UNKNOWN)) };
        Ok(match Command::new("/usr/sbin/diskutil").args(["info", "-plist", &source[at..]]).output() {
            Ok(out) if out.status.success() => super::from_diskutil(&String::from_utf8_lossy(&out.stdout)),
            _ => Disks::unsure(UNKNOWN),
        })
    }
}
/// The disks behind a Mac volume. An APFS volume is on a made-up disk, whose real parts are listed as its physical stores.
#[cfg(any(target_os = "macos", test))]
fn from_diskutil(info: &str) -> Disks {
    let values = |key: &str| -> Vec<&str> {
        info.split(&format!("<key>{key}</key>")).skip(1).filter_map(|rest| rest.trim_start().strip_prefix("<string>")?.split("</string>").next()).collect()
    };
    let one = |key: &str| values(key).first().copied().unwrap_or("");
    let yes = |key: &str| info.split(&format!("<key>{key}</key>")).skip(1).any(|rest| rest.trim_start().starts_with("<true/>"));
    let whole = |device: &str| -> Option<String> {
        let number: String = device.trim_start_matches("/dev/").strip_prefix("disk")?.chars().take_while(char::is_ascii_digit).collect();
        (!number.is_empty()).then(|| format!("disk{number}"))
    };
    let stores = values("APFSPhysicalStore");
    let parts = if stores.is_empty() { values("ParentWholeDisk") } else { stores.clone() };
    let names: BTreeSet<String> = parts.into_iter().filter_map(whole).collect();
    let odd = one("BusProtocol") == "Disk Image" || yes("RAIDMaster") || yes("RAIDSlice") || info.contains("<key>CoreStorage") || stores.is_empty() && (one("VirtualOrPhysical") == "Virtual" || one("FilesystemType") == "apfs");
    let doubt = if names.is_empty() { Some(UNKNOWN.into()) } else { odd.then(|| IMAGE.into()) };
    Disks { names, doubt }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn on(names: &[&str], doubt: Option<&str>) -> Disks {
        Disks { names: names.iter().map(|n| n.to_string()).collect(), doubt: doubt.map(Into::into) }
    }
    #[test]
    fn a_backup_must_share_no_disk_and_doubt_is_never_a_yes() {
        assert_eq!(apart(&on(&["disk 1"], None), &on(&["disk 0"], None)), Apart::Yes);
        assert_eq!(apart(&on(&["disk 0"], None), &on(&["disk 0"], None)), Apart::No("disk 0".into()));
        // A volume that spans disks is lost with any one of them.
        assert_eq!(apart(&on(&["disk 1", "disk 2"], None), &on(&["disk 0", "disk 2"], None)), Apart::No("disk 2".into()));
        assert_eq!(apart(&on(&["disk 1"], Some("odd")), &on(&["disk 0"], None)), Apart::Unsure("odd".into()));
        assert_eq!(apart(&on(&["disk 1"], None), &on(&["disk 0"], Some("odd"))), Apart::Unsure("odd".into()));
        assert_eq!(apart(&on(&["disk 0"], Some("odd")), &on(&["disk 0"], None)), Apart::No("disk 0".into()));
        assert!(matches!(apart(&on(&[], None), &on(&["disk 0"], None)), Apart::Unsure(_)));
        assert!(matches!(apart(&on(&["disk 0"], None), &on(&[], None)), Apart::Unsure(_)));
    }
    #[test]
    fn a_mac_volume_leads_to_its_real_disk() {
        let apfs = "<dict><key>APFSPhysicalStores</key><array><dict><key>APFSPhysicalStore</key>\n<string>disk0s2</string></dict></array>
            <key>BusProtocol</key><string>Apple Fabric</string><key>FilesystemType</key><string>apfs</string><key>ParentWholeDisk</key><string>disk3</string><key>VirtualOrPhysical</key><string>Virtual</string></dict>";
        let d = from_diskutil(apfs);
        assert_eq!((d.names, d.doubt), (["disk0".to_string()].into(), None));
        let usb = "<key>BusProtocol</key><string>USB</string><key>FilesystemType</key><string>exfat</string><key>ParentWholeDisk</key>\n\t<string>disk4</string><key>VirtualOrPhysical</key><string>Physical</string>";
        let d = from_diskutil(usb);
        assert_eq!((d.names, d.doubt), (["disk4".to_string()].into(), None));
        assert!(from_diskutil(&usb.replace("USB", "Disk Image")).doubt.is_some());
        assert!(from_diskutil("<key>FilesystemType</key><string>apfs</string><key>ParentWholeDisk</key><string>disk3</string>").doubt.is_some());
        assert!(from_diskutil("").doubt.is_some());
    }
    #[test]
    fn a_cloud_file_is_online_only_when_windows_is_sure() {
        const REPARSE_POINT: u32 = 0x400;
        const PINNED: u32 = 0x8_0000;
        assert_eq!(cloud_bits(REPARSE_POINT | 0x40_0000 | 0x1000, false), Content::Online);
        assert_eq!(cloud_bits(REPARSE_POINT | 0x1000, false), Content::Online);
        assert_eq!(cloud_bits(0x1000 | 0x20, false), Content::Unsure, "`attrib +o` works on any file");
        assert_eq!(cloud_bits(REPARSE_POINT | PINNED | 0x20, false), Content::Here);
        assert_eq!(cloud_bits(REPARSE_POINT | 0x40_0000, true), Content::Here, "listing a folder downloads nothing");
        assert_eq!(cloud_bits(REPARSE_POINT | 0x4_0000, true), Content::Online);
    }
    #[cfg(windows)]
    #[test]
    fn windows_paths_are_shown_without_the_technical_start() {
        for (inside, shown) in [(r"\\?\C:\a\b", r"C:\a\b"), (r"\\?\C:\", r"C:\"), (r"\\?\UNC\nas\x\a", r"\\nas\x\a"), (r"C:\a", r"C:\a"), (r"a\b", r"a\b")] {
            assert_eq!(plain(Path::new(inside)), Path::new(shown), "{inside}");
        }
    }
    #[cfg(windows)]
    #[test]
    fn windows_tells_the_disk_of_a_folder_and_doubts_a_share() {
        let here = disks(&real(&std::env::temp_dir()).unwrap()).unwrap();
        assert!(!here.names.is_empty() && here.names.iter().all(|n| n.starts_with("disk ")), "{here:?}");
        let share = disks(Path::new(r"\\?\UNC\nas\photos\a")).unwrap();
        assert!(matches!(apart(&share, &here), Apart::Unsure(_)));
        assert_eq!(apart(&share, &disks(Path::new(r"\\NAS\Photos\b")).unwrap()), Apart::No(r"\\nas\photos".into()));
    }
}
