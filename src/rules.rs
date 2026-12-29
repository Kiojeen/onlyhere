//! What can be made or downloaded again, and what is small but painful to lose.
use std::{fs::File, io::Read, path::Path};

/// Folders below home that programs fill by themselves.
const REBUILT: &[&str] = &[
    ".cache", ".cargo/registry", ".cargo/git", ".rustup", ".npm", ".bun/install", ".gradle/caches", ".gradle/wrapper",
    ".gradle/daemon", ".gradle/native", ".m2/repository", ".nvm", ".pyenv", ".local/share/Trash", ".local/share/pnpm",
    ".local/share/mise", ".local/share/uv", ".local/share/flatpak", ".local/share/Steam/steamapps/common", ".local/state/pnpm",
    ".local/share/Steam/steamapps/shadercache", ".local/lib", ".android/cache", "Android/Sdk", "go/pkg", ".pnpm-store", ".vscode/extensions",
    ".codex/.tmp", ".local/share/nvim/mason",
];
/// Browser and Electron cache folders. They only count inside hidden folders.
const APP_CACHES: &[&str] = &["Cache", "Cache_Data", "Code Cache", "CacheStorage", "GPUCache", "DawnCache", "ShaderCache", "GrShaderCache", "DawnGraphiteCache", "DawnWebGPUCache", "GraphiteDawnCache"];

/// `below_home` is empty when the folder is not inside home.
pub fn rebuildable(dir: &Path, below_home: &Path) -> bool {
    let Some(name) = dir.file_name().and_then(|n| n.to_str()) else { return false };
    let beside = |file: &str| dir.with_file_name(file).exists();
    if REBUILT.iter().any(|r| below_home == Path::new(r)) {
        return true;
    }
    match name {
        "node_modules" | "__pycache__" | ".pytest_cache" | ".mypy_cache" | ".ruff_cache" | ".svelte-kit" | ".parcel-cache" | ".turbo" => true,
        "target" => beside("Cargo.toml") || beside("pom.xml") || is_cache(dir),
        ".gradle" | "build" | ".cxx" | ".externalNativeBuild" => ["build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts"].iter().any(|f| beside(f)),
        ".next" | "dist" => beside("package.json"),
        "cache" => below_home.starts_with(".var/app"),
        _ if below_home.to_str().is_some_and(|p| p.starts_with('.')) && APP_CACHES.contains(&name) => true,
        _ => dir.join("pyvenv.cfg").exists() || is_cache(dir),
    }
}

/// Programs mark their cache folders with this file. The mark only counts with its fixed first line.
fn is_cache(dir: &Path) -> bool {
    starts(&dir.join("CACHEDIR.TAG"), b"Signature: 8a477f597d28d172789f06886806bc55")
}
fn starts(file: &Path, with: &[u8]) -> bool {
    let mut head = vec![0; with.len()];
    File::open(file).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head == with
}

/// Keys, password stores and signing files. Looks at names, and for key files at the first line only.
pub fn precious(file: &Path) -> Option<&'static str> {
    let name = file.file_name()?.to_str()?;
    let lower = name.to_lowercase();
    let ext = lower.rsplit_once('.').map_or("", |x| x.1);
    let folder = |n: &str| file.parent().and_then(Path::file_name).is_some_and(|f| f == n);
    if lower == "debug.keystore" {
        return Some("Android debug signing key");
    }
    match ext {
        "jks" | "keystore" => return Some("Android signing key"),
        "kdbx" | "kdb" => return Some("password database"),
        "p12" | "pfx" => return Some("certificate with key"),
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
    let n = File::open(file).and_then(|mut f| f.read(&mut head)).unwrap_or(0);
    let text = String::from_utf8_lossy(&head[..n]);
    text.contains("PRIVATE KEY") || text.starts_with("PuTTY-User-Key-File")
}
