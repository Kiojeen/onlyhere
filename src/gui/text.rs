//! Numbers, names and the answer as the window writes them.
use super::tree::Found;
use onlyhere::{plural, size};
use std::path::Path;

/// `1,234 files`, or only the number when there is no word.
pub fn count(n: u64, word: &str) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    if !word.is_empty() {
        out += plural(n, word).trim_start_matches(|c: char| c.is_ascii_digit());
    }
    out
}
pub fn sentence(s: &str) -> String {
    let mut all = s.chars();
    all.next().map(|c| c.to_uppercase().chain(all).collect()).unwrap_or_default()
}

/// One of the three answers: the number, and what it counts.
pub struct Answer(pub String, pub String);
pub fn secrets(found: &Found) -> Answer {
    let n = found.report.keys.len() as u64;
    Answer(count(n, ""), if n == 0 { "without another copy" } else { "with no other copy found" }.into())
}
pub fn work(found: &Found) -> Answer {
    let all = found.report.repos.len() as u64;
    let text = match all {
        0 => "no repository was found".into(),
        _ => format!("of {}, work only here", count(all, "repository")),
    };
    Answer(count(found.risky() as u64, ""), text)
}
pub fn files(found: &Found, with_backup: bool) -> Answer {
    let (files, bytes) = found.report.groups.iter().fold((0, 0), |(f, b), g| (f + g.files, b + g.bytes));
    Answer(size(bytes), format!("{} {}", count(files, "file"), if with_backup { "in no backup" } else { "outside git" }))
}
/// What stands behind the answers, and what they cannot know.
pub fn summary(found: &Found, with_backup: bool, compared: bool) -> String {
    let r = &found.report;
    let mut all = vec![];
    all.push(match with_backup {
        false => "No backup was given, so all files outside git count.".into(),
        true => format!("{} in a backup, by {}.", count(r.backed_up, "loose file"), if compared { "content" } else { "name, size and time" }),
    });
    let tags: u64 = r.repos.iter().map(|x| x.tag_commits).sum();
    if tags > 0 {
        all.push(format!("{} reachable only from tags, which may already be on the server.", count(tags, "commit")));
    }
    if !r.repos.is_empty() {
        all.push("What a server has is as of your last push or fetch.".into());
    }
    all.join(" ")
}

/// Keeps the parts of a mixed name in their usual places. A name that starts with an Arabic or Hebrew letter would turn
/// the whole line around, with `.pdf` on the left, and two such folders next to each other would swap.
/// Signs that turn text around on purpose are shown as a box, because they can make a name look like another one.
pub fn upright(text: &str) -> String {
    const MARK: char = '\u{200e}';
    let text: String = text.chars().map(|c| if c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') { '\u{fffd}' } else { c }).collect();
    if !text.chars().any(|c| matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}' | '\u{10800}'..='\u{10fff}' | '\u{1e800}'..='\u{1efff}')) {
        return text;
    }
    let mut out = String::from(MARK);
    for c in text.chars() {
        out.push(c);
        if c == '/' || c == '\\' {
            out.push(MARK);
        }
    }
    out
}
pub fn name_of(p: &Path) -> String {
    upright(&p.file_name().unwrap_or(p.as_os_str()).to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numbers_are_grouped_and_words_follow_them() {
        let all = [count(1, "file"), count(1234, "file"), count(1_234_567, ""), count(2, "repository")];
        assert_eq!(all, ["1 file", "1,234 files", "1,234,567", "2 repositories"]);
    }
    #[test]
    fn arabic_names_keep_their_ending_on_the_right_and_tricks_are_shown() {
        assert_eq!(upright("a b.pdf"), "a b.pdf");
        assert_eq!(upright("C:\\صور\\لا"), "\u{200e}C:\\\u{200e}صور\\\u{200e}لا");
        assert_eq!(upright("invoice\u{202e}fdp.exe"), "invoice\u{fffd}fdp.exe");
    }
}
