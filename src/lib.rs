//! Finds what exists only on this computer. Reads, never writes, and never uses the network.
pub mod ask;
pub mod backup;
pub mod disk;
pub mod git;
pub mod rules;
pub mod scan;
mod shown;
pub mod watch;

pub fn size(bytes: u64) -> String {
    let mut n = bytes as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if n < 1000.0 {
            return if unit == "B" || n >= 100.0 { format!("{n:.0} {unit}") } else { format!("{n:.1} {unit}") };
        }
        n /= 1000.0;
    }
    format!("{n:.1} TB")
}

pub fn plural(n: u64, one: &str) -> String {
    let many = match one.strip_suffix('y') {
        Some(s) => format!("{s}ies"),
        None if one.ends_with("sh") => format!("{one}es"),
        None => format!("{one}s"),
    };
    format!("{n} {}", if n == 1 { one } else { &many })
}
