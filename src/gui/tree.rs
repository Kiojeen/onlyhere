//! The two lists as trees, and which of their rows are visible. Only visible rows exist, so a million files open at once.
use super::text::{count, name_of, sentence, upright};
use super::{Kind, Line, Page};
use onlyhere::{disk::plain, git::Repo, scan::{Group, Report}, size};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

/// A result, in the order in which it is shown.
pub struct Found {
    pub report: Report,
    pub root: PathBuf,
    /// Repositories with something to lose.
    risky: Vec<usize>,
    /// A person's own folders, and those of programs.
    own: Vec<usize>,
    app: Vec<usize>,
    /// Only the lists that hold something.
    skipped: Vec<(&'static str, Vec<PathBuf>)>,
}
impl Found {
    /// `left_out` are the folders the person said are kept elsewhere.
    pub fn new(mut report: Report, root: PathBuf, left_out: Vec<PathBuf>) -> Self {
        for g in &mut report.groups {
            let mut files: Vec<_> = g.sizes.drain(..).zip(g.names.drain(..)).collect();
            files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            (g.sizes, g.names) = files.into_iter().unzip();
        }
        let risky = (0..report.repos.len()).filter(|i| !report.repos[*i].safe()).collect();
        let (app, own) = (0..report.groups.len()).partition(|i| report.groups[*i].app);
        let ignored = report.repos.iter().flat_map(|r| r.ignored.iter().map(|i| r.path.join(i))).collect();
        let mut skipped = vec![
            ("Ignored by git, so please look yourself", ignored),
            ("Not looked at: another disk, a link, or no permission", std::mem::take(&mut report.not_seen)),
            ("Only in the cloud, so not only here", std::mem::take(&mut report.online)),
            ("Left out, as you said it is kept elsewhere", left_out),
            ("Can be downloaded or built again", std::mem::take(&mut report.skipped)),
        ];
        skipped.retain(|(_, list)| !list.is_empty());
        Found { report, root, risky, own, app, skipped }
    }
    pub fn risky(&self) -> usize {
        self.risky.len()
    }
    pub fn skipped(&self) -> usize {
        self.skipped.iter().map(|s| s.1.len()).sum()
    }
}

/// One thing in a tree. The numbers count within what it belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Item {
    Keys,
    Key(u32),
    Work,
    Repo(u32),
    /// A changed file of a repository.
    Edit(u32, u32),
    /// The files outside git: those of programs when true.
    Files(bool),
    Folder(bool, u32),
    File(bool, u32, u32),
    Reason(u32),
    Skipped(u32, u32),
}
use Item::*;
impl Item {
    fn level(self) -> i32 {
        match self {
            Keys | Work | Files(_) | Reason(_) => 0,
            Key(_) | Repo(_) | Folder(..) | Skipped(..) => 1,
            Edit(..) | File(..) => 2,
        }
    }
    fn child(self, i: u32) -> Item {
        match self {
            Keys => Key(i),
            Work => Repo(i),
            Repo(r) => Edit(r, i),
            Files(app) => Folder(app, i),
            Folder(app, g) => File(app, g, i),
            Reason(r) => Skipped(r, i),
            _ => self,
        }
    }
}
impl Found {
    /// The first rows of a list.
    pub fn top(&self, page: Page) -> Vec<Item> {
        let all = |of: Item| (0..self.children(of)).map(|i| of.child(i)).collect();
        match page {
            Page::Secrets => all(Keys),
            Page::Work => all(Work),
            Page::Files => [Files(false), Files(true)].into_iter().filter(|i| self.children(*i) > 0).collect(),
            Page::Skipped => (0..self.skipped.len() as u32).map(Reason).collect(),
        }
    }
    fn repo(&self, i: u32) -> &Repo {
        &self.report.repos[self.risky[i as usize]]
    }
    fn groups(&self, app: bool) -> &[usize] {
        if app { &self.app } else { &self.own }
    }
    fn group(&self, app: bool, i: u32) -> &Group {
        &self.report.groups[self.groups(app)[i as usize]]
    }
    fn edit(&self, r: u32, i: u32) -> &Path {
        let r = self.repo(r);
        r.files.get(i as usize).unwrap_or_else(|| &r.hidden[i as usize - r.files.len()])
    }
    pub fn children(&self, item: Item) -> u32 {
        let n = match item {
            Keys => self.report.keys.len(),
            Work => self.risky.len(),
            Repo(r) => self.repo(r).files.len() + self.repo(r).hidden.len(),
            Files(app) => self.groups(app).len(),
            Folder(app, g) => self.group(app, g).names.len(),
            Reason(r) => self.skipped[r as usize].1.len(),
            Key(_) | Edit(..) | File(..) | Skipped(..) => 0,
        };
        n as u32
    }
    /// The full path. None for a heading.
    pub fn path(&self, item: Item) -> Option<PathBuf> {
        Some(match item {
            Keys | Work | Files(_) | Reason(_) => return None,
            Key(i) => self.report.keys[i as usize].path.clone(),
            Repo(r) => self.repo(r).path.clone(),
            Edit(r, i) => self.repo(r).path.join(self.edit(r, i)),
            Folder(app, g) => self.group(app, g).path.clone(),
            File(app, g, i) => self.group(app, g).names[i as usize].clone(),
            Skipped(r, i) => self.skipped[r as usize].1[i as usize].clone(),
        })
    }
    /// What the row says, in case it does not fit there.
    pub fn note(&self, item: Item) -> String {
        match item {
            Repo(r) => sentence(&self.repo(r).describe()),
            Key(i) => sentence(self.report.keys[i as usize].what),
            _ => String::new(),
        }
    }
    pub fn line(&self, item: Item, open: bool) -> Line {
        let place = |p: &Path| p.parent().map(|f| upright(&f.to_string_lossy())).unwrap_or_default();
        let short = |p: &Path| if below(p, &self.root) == p { plain(p) } else { below(p, &self.root).into() };
        let title = |p: &Path| if p == self.root { "Loose files".into() } else { upright(&short(p).to_string_lossy()) };
        let none = String::new;
        let (kind, name, note, end) = match item {
            // These two are never rows, as each has a list of its own.
            Keys | Work => (Kind::Heading, none(), none(), none()),
            Files(app) => {
                let sum = |of: fn(&Group) -> u64| self.groups(app).iter().map(|g| of(&self.report.groups[*g])).sum::<u64>();
                (Kind::Heading, if app { "Settings and app data" } else { "Your files" }.into(), none(), format!("{}, {}", count(sum(|g| g.files), "file"), size(sum(|g| g.bytes))))
            }
            Reason(r) => {
                let (title, list) = &self.skipped[r as usize];
                (Kind::Heading, (*title).into(), none(), count(list.len() as u64, ""))
            }
            Key(i) => {
                let key = &self.report.keys[i as usize];
                (Kind::File, name_of(&key.path), place(&short(&key.path)), sentence(key.what))
            }
            Repo(r) => (Kind::Folder, title(&self.repo(r).path), self.repo(r).describe(), none()),
            Edit(r, i) => {
                let p = self.edit(r, i);
                (Kind::File, name_of(p), place(p), if (i as usize) < self.repo(r).files.len() { "Not committed" } else { "Not watched by git" }.into())
            }
            Folder(app, g) => {
                let g = self.group(app, g);
                (Kind::Folder, title(&g.path), count(g.files, "file"), size(g.bytes))
            }
            File(app, g, i) => {
                let g = self.group(app, g);
                let p = &g.names[i as usize];
                (Kind::File, name_of(p), place(below(p, &g.path)), size(g.sizes[i as usize]))
            }
            Skipped(r, i) => {
                let p = short(&self.skipped[r as usize].1[i as usize]);
                (Kind::File, name_of(&p), place(&p), none())
            }
        };
        Line { kind, inside: item.level() == 2, name: name.into(), note: note.into(), end: end.into(), can_open: self.children(item) > 0, open }
    }
}
fn below<'a>(p: &'a Path, folder: &Path) -> &'a Path {
    p.strip_prefix(folder).unwrap_or(p)
}

/// Rows that came or went, for the list on the screen.
#[derive(PartialEq, Eq, Debug)]
pub struct Change {
    pub at: usize,
    pub added: usize,
    pub removed: usize,
}
pub struct Rows {
    top: Vec<Item>,
    rows: Vec<Item>,
    open: HashSet<Item>,
    /// Only while a filter is set.
    hits: Option<Hits>,
}
/// What a filter leaves of the first rows, and of everything that can be opened.
struct Hits {
    top: HashSet<Item>,
    below: HashMap<Item, Vec<u32>>,
}
impl Rows {
    pub fn new(found: &Found, top: Vec<Item>) -> Self {
        // What was skipped can be very long, and then only the reasons are shown first.
        let few = top.iter().map(|t| found.children(*t)).sum::<u32>() <= 200;
        let open = top.iter().copied().filter(|t| few || !matches!(t, Reason(_))).collect();
        let mut rows = Rows { top, rows: vec![], open, hits: None };
        rows.fill(found);
        rows
    }
    fn fill(&mut self, found: &Found) {
        let mut rows = vec![];
        for t in self.top.iter().filter(|t| self.hits.as_ref().is_none_or(|h| h.top.contains(t))) {
            rows.push(*t);
            self.add_below(found, *t, &mut rows);
        }
        self.rows = rows;
    }
    fn add_below(&self, found: &Found, item: Item, to: &mut Vec<Item>) {
        if !self.open.contains(&item) {
            return;
        }
        let mut add = |i: u32| {
            to.push(item.child(i));
            self.add_below(found, item.child(i), to);
        };
        match &self.hits {
            Some(hits) => hits.below.get(&item).into_iter().flatten().for_each(|i| add(*i)),
            None => (0..found.children(item)).for_each(add),
        }
    }
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn at(&self, row: usize) -> Option<(Item, bool)> {
        self.rows.get(row).map(|i| (*i, self.open.contains(i)))
    }
    /// Opens or closes a row. Closing one that is not open goes to what it belongs to. Returns the row to go to.
    pub fn set(&mut self, found: &Found, row: usize, open: Option<bool>) -> (usize, Option<Change>) {
        let Some((item, is_open)) = self.at(row) else { return (row, None) };
        let open = open.unwrap_or(!is_open);
        if !open && !is_open {
            let above = self.rows[..row].iter().rposition(|i| i.level() < item.level());
            return (above.unwrap_or(row), None);
        }
        if open == is_open || found.children(item) == 0 {
            return (row, None);
        }
        let at = row + 1;
        if open {
            self.open.insert(item);
            let mut new = vec![];
            self.add_below(found, item, &mut new);
            let added = new.len();
            self.rows.splice(at..at, new);
            (row, Some(Change { at, added, removed: 0 }))
        } else {
            self.open.remove(&item);
            let removed = self.rows[at..].iter().take_while(|i| i.level() > item.level()).count();
            self.rows.drain(at..at + removed);
            (row, Some(Change { at, added: 0, removed }))
        }
    }
    /// Leaves only what has the text in its name or path. Capital letters make no difference.
    pub fn filter(&mut self, found: &Found, text: &str) {
        let want = text.trim().to_lowercase();
        self.hits = (!want.is_empty()).then(|| {
            let mut below = HashMap::new();
            let top = self.top.iter().copied().filter(|t| collect(found, *t, &want, &mut below)).collect();
            Hits { top, below }
        });
        // A search is for seeing what is there, so what was found is opened unless it is very much.
        if let Some(hits) = &self.hits {
            let many = hits.below.values().map(Vec::len).sum::<usize>() > 5000;
            self.open.extend(hits.below.keys().filter(|i| i.level() == 0 || !many));
        }
        self.fill(found);
    }
}
/// True when the item or anything in it fits.
fn collect(found: &Found, item: Item, want: &str, hits: &mut HashMap<Item, Vec<u32>>) -> bool {
    // Only the part below the searched folder counts, or the name of the user would fit everything.
    let fits = |p: &Path| is_in(want, below(p, &found.root));
    let own = match item {
        File(app, g, i) => return fits(&found.group(app, g).names[i as usize]),
        Skipped(r, i) => return fits(&found.skipped[r as usize].1[i as usize]),
        Key(i) => is_in(want, Path::new(found.report.keys[i as usize].what)),
        _ => false,
    };
    let own = own || found.path(item).is_some_and(|p| fits(&p));
    let list: Vec<u32> = (0..found.children(item)).filter(|i| collect(found, item.child(*i), want, hits)).collect();
    let any = !list.is_empty();
    if any {
        hits.insert(item, list);
    }
    own || any
}
fn is_in(want: &str, p: &Path) -> bool {
    if !want.is_ascii() {
        return p.to_string_lossy().to_lowercase().contains(want);
    }
    // Much quicker for the common case, as nothing has to be copied. On Windows `/` finds `\` as well.
    let same = |(a, b): (&u8, &u8)| a.eq_ignore_ascii_case(b) || cfg!(windows) && (*a, *b) == (b'\\', b'/');
    p.as_os_str().as_encoded_bytes().windows(want.len()).any(|w| w.iter().zip(want.as_bytes()).all(same))
}

#[cfg(test)]
mod tests {
    use super::*;
    use onlyhere::scan::Key as Secret;
    fn found() -> Found {
        let root = Path::new("home");
        let group = |name: &str, app, files: &[(&str, u64)]| Group {
            path: root.join(name),
            files: files.len() as u64,
            bytes: files.iter().map(|f| f.1).sum(),
            app,
            names: files.iter().map(|f| root.join(name).join(f.0)).collect(),
            sizes: files.iter().map(|f| f.1).collect(),
        };
        let report = Report {
            keys: vec![Secret { path: root.join(".ssh/id_x"), what: "SSH private key" }],
            repos: vec![Repo { path: root.join("safe"), ..Default::default() }, Repo { path: root.join("code/app"), commits: 2, files: vec!["src/a.rs".into()], hidden: vec!["b".into()], ..Default::default() }],
            groups: vec![group("صور", false, &[("small.jpg", 1), ("لا إله.jpg", 9)]), group(".config/x", true, &[("y", 1)])],
            skipped: vec![root.join(".cache")],
            ..Default::default()
        };
        Found::new(report, root.into(), vec![])
    }
    fn items(r: &Rows) -> Vec<Item> {
        (0..r.len()).map(|i| r.at(i).unwrap().0).collect()
    }
    #[test]
    fn rows_open_and_close_in_place_and_remember_what_was_open_inside() {
        let f = found();
        let mut r = Rows::new(&f, f.top(Page::Files));
        assert_eq!(items(&r), [Files(false), Folder(false, 0), Files(true), Folder(true, 0)]);
        assert_eq!(r.set(&f, 1, None), (1, Some(Change { at: 2, added: 2, removed: 0 })));
        assert_eq!(r.set(&f, 0, Some(false)), (0, Some(Change { at: 1, added: 0, removed: 3 })));
        assert_eq!(r.set(&f, 0, Some(true)), (0, Some(Change { at: 1, added: 3, removed: 0 })));
        // From inside, the left arrow goes up first. A file has nothing to open.
        assert_eq!((r.set(&f, 3, Some(false)), r.set(&f, 3, Some(true)), r.set(&f, 99, None)), ((1, None), (3, None), (99, None)));
        assert_eq!(items(&Rows::new(&f, f.top(Page::Secrets))), [Key(0)]);
    }
    #[test]
    fn the_largest_file_comes_first_and_safe_repositories_are_left_out() {
        let f = found();
        assert_eq!(f.path(File(false, 0, 0)).unwrap(), Path::new("home/صور/لا إله.jpg"));
        assert_eq!((f.risky(), f.path(Repo(0)).unwrap(), f.children(Repo(0))), (1, "home/code/app".into(), 2));
        assert_eq!((f.line(Edit(0, 0), false).end.as_str(), f.line(Edit(0, 1), false).end.as_str()), ("Not committed", "Not watched by git"));
    }
    #[test]
    fn a_filter_keeps_what_fits_and_what_it_belongs_to() {
        let f = found();
        let with = |page, texts: &[&str]| {
            let mut r = Rows::new(&f, f.top(page));
            texts.iter().for_each(|t| r.filter(&f, t));
            items(&r)
        };
        assert_eq!(with(Page::Files, &[" لا إله "]), [Files(false), Folder(false, 0), File(false, 0, 0)]);
        assert_eq!(with(Page::Work, &["SRC/A"]), [Repo(0), Edit(0, 0)]);
        assert_eq!((with(Page::Secrets, &["ssh"]), with(Page::Secrets, &["zzz"])), (vec![Key(0)], vec![]));
        assert_eq!(with(Page::Files, &["home"]), [], "the folder itself is in every path");
        // What the search opened stays open.
        assert_eq!(with(Page::Files, &["لا إله", ""]).len(), 4 + 2);
    }
}
