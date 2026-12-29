//! What can be made or downloaded again, and what is small but painful to lose.
use crate::disk;
use std::{io::Read, path::Path};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Os {
    Linux,
    Windows,
    Mac,
}
pub const HERE: Os = if cfg!(windows) { Os::Windows } else if cfg!(target_os = "macos") { Os::Mac } else { Os::Linux };

/// Folders below home that programs fill by themselves.
const REBUILT: &[&str] = &[
    ".cache", ".cargo/registry", ".cargo/git", ".rustup", ".npm", ".bun/install", ".gradle/caches", ".gradle/wrapper",
    ".gradle/daemon", ".gradle/native", ".m2/repository", ".nvm", ".pyenv", ".local/share/Trash", ".local/share/pnpm",
    ".local/share/mise", ".local/share/uv", ".local/share/flatpak", ".local/share/Steam/steamapps/common", ".local/state/pnpm",
    ".local/share/Steam/steamapps/shadercache", ".local/lib", ".android/cache", "Android/Sdk", "go/pkg", ".pnpm-store", ".vscode/extensions",
    ".codex/.tmp", ".local/share/nvim/mason",
];
/// The same on Windows. AppData as a whole is not in the list: it also holds mail, notes, saved games and virtual machines.
const REBUILT_WINDOWS: &[&str] = &[
    "AppData/Local/Temp", "AppData/Local/CrashDumps", "AppData/Local/D3DSCache", "AppData/Local/NVIDIA/DXCache", "AppData/Local/NVIDIA/GLCache", "AppData/Local/AMD/DxCache", "AppData/Local/AMD/DxcCache",
    "AppData/LocalLow/NVIDIA/PerDriverVersion", "AppData/LocalLow/Microsoft/CryptnetUrlCache",
    "AppData/Local/Microsoft/Windows/INetCache", "AppData/Local/Microsoft/Windows/WebCache", "AppData/Local/Microsoft/Windows/Caches", "AppData/Local/Microsoft/Windows/Explorer", "AppData/Local/Microsoft/Windows/WER",
    "AppData/Local/Microsoft/WindowsApps", "AppData/Local/Package Cache", "AppData/Local/SquirrelTemp",
    "AppData/Local/npm-cache", "AppData/Local/pnpm-cache", "AppData/Local/pnpm/store", "AppData/Local/pnpm-store", "AppData/Local/Yarn/Cache", "AppData/Local/Yarn/Berry/cache", ".yarn/berry/cache",
    "AppData/Local/pip/cache", "AppData/Local/uv/cache", "AppData/Local/pypoetry/Cache", "AppData/Local/go-build", "AppData/Local/deno", "AppData/Local/Pub/Cache", "AppData/Local/Composer/files",
    "AppData/Local/NuGet/v3-cache", "AppData/Local/NuGet/http-cache", "AppData/Local/NuGet/plugins-cache", ".nuget/packages", "AppData/Local/Android/Sdk",
    "AppData/Local/electron/Cache", "AppData/Local/electron-builder/Cache", "AppData/Local/ms-playwright", "AppData/Local/Cypress/Cache", "AppData/Local/node-gyp/Cache", "scoop/cache",
];
const REBUILT_MAC: &[&str] = &[
    "Library/Caches", ".Trash", "Library/Developer/Xcode/DerivedData", "Library/Developer/Xcode/iOS DeviceSupport", "Library/Developer/CoreSimulator/Caches", "Library/Android/sdk", "Library/pnpm/store",
];
/// Browser and Electron cache folders. They only count where programs keep their data.
const APP_CACHES: &[&str] = &["Cache", "Cache_Data", "Code Cache", "CacheStorage", "GPUCache", "DawnCache", "ShaderCache", "GrShaderCache", "DawnGraphiteCache", "DawnWebGPUCache", "GraphiteDawnCache"];

/// Inside the folders where programs, and not people, keep things. `below` is relative to home or to the folder that is searched.
pub fn app_data(below: &Path, os: Os) -> bool {
    let Some(first) = below.components().next().map(|c| c.as_os_str().to_string_lossy()) else { return false };
    first.starts_with('.') || match os {
        Os::Linux => false,
        Os::Windows => first.eq_ignore_ascii_case("AppData"),
        Os::Mac => first == "Library",
    }
}
/// The names of a path, ready to compare with the lists above: Windows and macOS do not care about capital letters.
fn is(path: &Path, rule: &str, os: Os) -> bool {
    let mut names = path.components();
    rule.split('/').all(|r| names.next().is_some_and(|n| r == "*" || same_name(&n.as_os_str().to_string_lossy(), r, os))) && names.next().is_none()
}
fn same_name(a: &str, b: &str, os: Os) -> bool {
    a == b || os != Os::Linux && a.eq_ignore_ascii_case(b)
}

/// `below_home` is empty when the folder is not inside home.
pub fn rebuildable(dir: &Path, below_home: &Path) -> bool {
    let Some(name) = dir.file_name().and_then(|n| n.to_str()) else { return false };
    let beside = |file: &str| dir.with_file_name(file).exists();
    if by_place(below_home, HERE) || is_trash(name, dir.parent().is_some_and(|p| p.parent().is_none()), HERE) {
        return true;
    }
    match name {
        "node_modules" | "__pycache__" | ".pytest_cache" | ".mypy_cache" | ".ruff_cache" | ".svelte-kit" | ".parcel-cache" | ".turbo" => true,
        "target" => beside("Cargo.toml") || beside("pom.xml") || is_cache(dir),
        ".gradle" | "build" | ".cxx" | ".externalNativeBuild" => ["build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts"].iter().any(|f| beside(f)),
        ".next" | "dist" => beside("package.json"),
        "cache" => below_home.starts_with(".var/app"),
        _ => dir.join("pyvenv.cfg").exists() || is_cache(dir),
    }
}
/// What can be told from the place alone.
fn by_place(below_home: &Path, os: Os) -> bool {
    let Some(name) = below_home.file_name().and_then(|n| n.to_str()) else { return false };
    let any = |list: &[&str]| list.iter().any(|r| is(below_home, r, os));
    any(REBUILT)
        || app_data(below_home, os) && APP_CACHES.iter().any(|c| same_name(name, c, os))
        || match os {
            Os::Linux => false,
            // Every Store app has its own set of these. Its LocalState and LocalCache can hold real data, and stay.
            Os::Windows => any(REBUILT_WINDOWS) || any(&["AppData/Local/Packages/*/TempState", "AppData/Local/Packages/*/AC/Temp", "AppData/Local/Packages/*/AC/INetCache"])
                || app_data(below_home, os) && ["cache2", "startupCache"].iter().any(|c| same_name(name, c, os)),
            Os::Mac => any(REBUILT_MAC) || any(&["Library/Containers/*/Data/Library/Caches", "Library/Group Containers/*/Library/Caches"]),
        }
}
fn is_trash(name: &str, at_top: bool, os: Os) -> bool {
    at_top && match os {
        Os::Linux => false,
        Os::Windows => ["$Recycle.Bin", "RECYCLER"].iter().any(|n| n.eq_ignore_ascii_case(name)),
        Os::Mac => name == ".Trashes",
    }
}
/// Files Windows makes for itself at the top of a disk, as large as the memory of the computer.
pub fn made_by_system(file: &Path) -> bool {
    cfg!(windows) && file.parent().is_some_and(|p| p.parent().is_none())
        && file.file_name().and_then(|n| n.to_str()).is_some_and(|n| ["pagefile.sys", "hiberfil.sys", "swapfile.sys", "DumpStack.log.tmp"].iter().any(|s| s.eq_ignore_ascii_case(n)))
}

/// Programs mark their cache folders with this file. The mark only counts with its fixed first line.
fn is_cache(dir: &Path) -> bool {
    starts(&dir.join("CACHEDIR.TAG"), b"Signature: 8a477f597d28d172789f06886806bc55")
}
fn starts(file: &Path, with: &[u8]) -> bool {
    let mut head = vec![0; with.len()];
    disk::open(file).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head == with
}

/// Keys, password stores and signing files. Looks at names, and for key files at the first line only.
/// With `closed`, the file must not be opened, and then the name is enough.
pub fn precious(file: &Path, closed: bool) -> Option<&'static str> {
    precious_on(file, closed, HERE)
}
fn precious_on(file: &Path, closed: bool, os: Os) -> Option<&'static str> {
    let private_key = |f: &Path| closed || private_key(f);
    let name = file.file_name()?.to_string_lossy();
    let lower = name.to_lowercase();
    let ext = lower.rsplit_once('.').map_or("", |x| x.1);
    let folder = |n: &str| file.parent().and_then(Path::file_name).is_some_and(|f| same_name(&f.to_string_lossy(), n, os));
    if lower == "debug.keystore" {
        return Some("Android debug signing key");
    }
    match ext {
        "jks" | "keystore" => return Some("Android signing key"),
        "kdbx" | "kdb" => return Some("password database"),
        "p12" | "pfx" => return Some("certificate with key"),
        "psafe3" if os != Os::Linux => return Some("password database"),
        "keychain-db" | "keychain" if os == Os::Mac => return Some("macOS passwords and keys"),
        "snk" if os == Os::Windows => return Some(".NET signing key"),
        "ovpn" => return Some("VPN profile"),
        "pem" | "key" | "p8" | "ppk" if private_key(file) => return Some("private key"),
        _ => {}
    }
    match lower.as_str() {
        "key.properties" | "keystore.properties" | "signing.properties" => return Some("Android signing passwords"),
        "wallet.dat" => return Some("coin wallet"),
        _ => {}
    }
    if folder("private-keys-v1.d") {
        return Some("GPG private key");
    }
    if folder(".ssh") && ext != "pub" && private_key(file) {
        return Some("SSH private key");
    }
    let sample = ["example", "sample", "template", "dist", "defaults"].iter().any(|s| lower.contains(s));
    if (lower == ".env" || lower.starts_with(".env.")) && !sample {
        return Some("settings with secrets");
    }
    None
}
fn private_key(file: &Path) -> bool {
    let mut head = [0; 64];
    let n = disk::open(file).and_then(|mut f| f.read(&mut head)).unwrap_or(0);
    let text = String::from_utf8_lossy(&head[..n]);
    text.contains("PRIVATE KEY") || text.starts_with("PuTTY-User-Key-File")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn skipped(path: &str, os: Os) -> bool {
        by_place(Path::new(path), os)
    }
    #[test]
    fn windows_caches_are_skipped_and_other_app_data_is_not() {
        for p in ["AppData/Local/Temp", "appdata/local/TEMP", "AppData/Local/Google/Chrome/User Data/Default/Cache", "AppData/Roaming/Code/GPUCache", "AppData/Local/Mozilla/Firefox/Profiles/x.default/cache2", "AppData/Local/Packages/Some.App_1/TempState", ".cargo/registry"] {
            assert!(skipped(p, Os::Windows), "{p}");
        }
        for p in ["AppData", "AppData/Local", "AppData/Roaming", "AppData/Local/Packages/Ubuntu_1/LocalState", "AppData/Local/Packages/Some.App_1/LocalCache", "AppData/Roaming/gnupg", "AppData/Local/Google/Chrome/User Data/Default", "Documents/Cache", "Temp", "Documents/AppData/Local/Temp"] {
            assert!(!skipped(p, Os::Windows), "{p}");
        }
        assert!(!skipped("AppData/Local/Temp", Os::Linux) && !skipped(".CACHE", Os::Linux));
    }
    #[test]
    fn mac_caches_are_skipped_and_other_library_folders_are_not() {
        for p in ["Library/Caches", ".Trash", "Library/Containers/com.x/Data/Library/Caches", "Library/Application Support/Slack/Code Cache"] {
            assert!(skipped(p, Os::Mac), "{p}");
        }
        for p in ["Library", "Library/Application Support/Slack", "Library/Mail", "Library/Keychains", "Pictures/Cache", "Library/Containers/com.x/Data/Documents"] {
            assert!(!skipped(p, Os::Mac), "{p}");
        }
    }
    #[test]
    fn the_recycle_bin_counts_only_at_the_top_of_a_disk() {
        assert!(is_trash("$RECYCLE.BIN", true, Os::Windows) && !is_trash("$Recycle.Bin", false, Os::Windows) && !is_trash("$Recycle.Bin", true, Os::Linux));
    }
    #[test]
    fn secrets_are_known_by_name_when_they_must_not_be_opened() {
        let what = |p: &str, os| precious_on(Path::new(p), true, os);
        assert_eq!(what("AppData/Roaming/gnupg/private-keys-v1.d/A1.key", Os::Windows), Some("private key"));
        assert_eq!(what(".SSH/id_ed25519", Os::Windows), Some("SSH private key"));
        assert_eq!(what(".SSH/id_ed25519", Os::Linux), None);
        assert_eq!(what("Library/Keychains/login.keychain-db", Os::Mac), Some("macOS passwords and keys"));
        assert_eq!(what(".android/debug.keystore", Os::Windows), Some("Android debug signing key"));
        assert_eq!(what("app/.ENV.local", Os::Windows), Some("settings with secrets"));
        assert_eq!(what("app/.env.example", Os::Windows), None);
    }
}
