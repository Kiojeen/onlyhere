//! Shows a file in the file manager of the system.
use onlyhere::disk;
use std::io;
use std::path::Path;
use std::process::Command;

pub fn reveal(file: &Path) -> io::Result<()> {
    let file = disk::plain(file);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Explorer reads its own command line in its own way, so the usual quoting does not fit.
        // It also reports failure when it worked, so only the start counts.
        Command::new("explorer.exe").raw_arg(select(&file)).spawn().map(|_| ())
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg("-R").arg(&file).spawn().map(|_| ())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::os::unix::ffi::OsStrExt;
        // Most file managers know this and also select the file. The others at least open the folder.
        let asked = Command::new("dbus-send")
            .args(["--session", "--print-reply", "--dest=org.freedesktop.FileManager1", "/org/freedesktop/FileManager1", "org.freedesktop.FileManager1.ShowItems"])
            .arg(format!("array:string:{}", uri(file.as_os_str().as_bytes())))
            .arg("string:")
            .output();
        if asked.is_ok_and(|o| o.status.success()) {
            return Ok(());
        }
        Command::new("xdg-open").arg(file.parent().unwrap_or(&file)).spawn().map(|_| ())
    }
}

#[cfg(windows)]
fn select(file: &Path) -> std::ffi::OsString {
    let mut arg = std::ffi::OsString::from("/select,\"");
    arg.push(file);
    arg.push("\"");
    arg
}
#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn uri(path: &[u8]) -> String {
    let mut out = String::from("file://");
    for &b in path {
        // A comma would start the next item of the list.
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { out.push(b as char) } else { out += &format!("%{b:02X}") }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn odd_names_are_quoted() {
        assert_eq!(uri("/a b,c/ص".as_bytes()), "file:///a%20b%2Cc/%D8%B5");
        #[cfg(windows)]
        assert_eq!(select(Path::new(r"C:\a b, c\ص.txt")), r#"/select,"C:\a b, c\ص.txt""#);
    }
}
