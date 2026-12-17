//! Bookmarks: a tree of folders and links with two roots, the bookmarks bar and
//! "Other bookmarks", saved as bookmarks.json in the profile folder.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::util::{now_secs, strip_scheme};

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Node {
    #[serde(default)]
    pub id: u64,
    pub title: String,
    /// `None` for a folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Node>,
    #[serde(default)]
    pub added: i64,
}

impl Node {
    pub fn link(title: &str, url: &str) -> Node {
        Node { title: title.into(), url: Some(url.into()), added: now_secs(), ..Default::default() }
    }

    pub fn folder(title: &str, children: Vec<Node>) -> Node {
        Node { title: title.into(), url: None, children, added: now_secs(), ..Default::default() }
    }

    pub fn is_folder(&self) -> bool {
        self.url.is_none()
    }

    /// The name shown for this item: its title, or for an untitled link its address.
    pub fn label(&self) -> String {
        match (&self.url, self.title.trim()) {
            (Some(url), "") => strip_scheme(url).trim_end_matches('/').to_string(),
            (_, t) => t.to_string(),
        }
    }
}

/// Number of links (not folders) in a list of nodes, counting inside folders.
pub fn count_links(nodes: &[Node]) -> usize {
    nodes.iter().map(|n| if n.is_folder() { count_links(&n.children) } else { 1 }).sum()
}

#[derive(Serialize, Deserialize, Default)]
struct BookmarksFile {
    version: u32,
    next_id: u64,
    bar: Vec<Node>,
    other: Vec<Node>,
}

pub struct Bookmarks {
    pub bar: Vec<Node>,
    pub other: Vec<Node>,
    next_id: u64,
    path: PathBuf,
    /// The saved file exists but couldn't be read: never save over it.
    frozen: bool,
}

/// A bookmark or folder that was removed, and where it was, for Undo.
pub struct Removed {
    parent: Parent,
    index: usize,
    node: Node,
}

/// Where a bookmark lives: on the bar, in "Other bookmarks", or in a folder.
#[derive(Clone, Debug, PartialEq)]
pub enum Parent {
    Bar,
    Other,
    Folder(u64),
}

#[derive(Clone, Debug)]
pub struct BookmarkMatch {
    pub title: String,
    pub url: String,
}

/// The same page, allowing for the "/" after a bare site name ("https://x.com" and
/// "https://x.com/"), so the star finds a bookmark typed without it. Deeper paths
/// must match exactly: on some sites "/a" and "/a/" are different pages.
fn same_page(a: &str, b: &str) -> bool {
    fn site_root(u: &str) -> &str {
        let t = u.strip_suffix('/').unwrap_or(u);
        match t.split_once("://") {
            Some((_, rest)) if !rest.contains(['/', '?', '#']) => t,
            _ => u,
        }
    }
    a == b || site_root(a) == site_root(b)
}

impl Bookmarks {
    pub fn load(data_dir: &Path) -> Bookmarks {
        let path = data_dir.join("bookmarks.json");
        let read = crate::util::read_saved(&path);
        let frozen = read.is_err();
        if let Err(e) = &read {
            crate::log!("bookmarks: file could not be read ({e}); changes won't be saved this time");
        }
        let file: BookmarksFile = read
            .ok()
            .flatten()
            .and_then(|t| match serde_json::from_slice(&t) {
                Ok(f) => Some(f),
                Err(e) => {
                    crate::log!("bookmarks: unreadable file kept as bookmarks.json.bad: {e}");
                    let _ = std::fs::copy(&path, data_dir.join("bookmarks.json.bad"));
                    None
                }
            })
            .unwrap_or_default();
        let mut b = Bookmarks { bar: file.bar, other: file.other, next_id: file.next_id.max(1), path, frozen };
        // Make sure every node has a unique id (e.g. after hand edits).
        let mut seen = std::collections::HashSet::new();
        let mut next = b.next_id;
        for root in [&mut b.bar, &mut b.other] {
            fix_ids(root, &mut seen, &mut next);
        }
        b.next_id = next;
        b
    }

    pub fn save(&self) {
        if self.frozen {
            crate::bar::note_save_failed("bookmarks", true);
            return;
        }
        let file = BookmarksFile { version: 1, next_id: self.next_id, bar: self.bar.clone(), other: self.other.clone() };
        match serde_json::to_string_pretty(&file) {
            Ok(text) => {
                if !crate::util::write_atomic(&self.path, text.as_bytes()) {
                    crate::log!("bookmarks: save failed");
                    crate::bar::note_save_failed("bookmarks", false);
                }
            }
            Err(e) => crate::log!("bookmarks: save failed: {e}"),
        }
    }

    fn assign_ids(&mut self, nodes: &mut [Node]) {
        for n in nodes {
            n.id = self.next_id;
            self.next_id += 1;
            let mut children = std::mem::take(&mut n.children);
            self.assign_ids(&mut children);
            n.children = children;
        }
    }

    pub fn contains_url(&self, url: &str) -> bool {
        fn walk(nodes: &[Node], url: &str) -> bool {
            nodes.iter().any(|n| n.url.as_deref().is_some_and(|u| same_page(u, url)) || walk(&n.children, url))
        }
        walk(&self.bar, url) || walk(&self.other, url)
    }

    /// Adds a link at the end of the bookmarks bar.
    pub fn add(&mut self, title: &str, url: &str) {
        let mut node = [Node::link(title, url)];
        self.assign_ids(&mut node);
        let [node] = node;
        self.bar.push(node);
        self.save();
    }

    /// Removes every bookmark of `url`, returning them (for Undo).
    pub fn remove_url(&mut self, url: &str) -> Vec<Removed> {
        fn ids(nodes: &[Node], url: &str, out: &mut Vec<u64>) {
            for n in nodes {
                if n.url.as_deref().is_some_and(|u| same_page(u, url)) {
                    out.push(n.id);
                }
                ids(&n.children, url, out);
            }
        }
        let mut found = Vec::new();
        ids(&self.bar, url, &mut found);
        ids(&self.other, url, &mut found);
        let removed: Vec<Removed> = found.into_iter().filter_map(|id| self.take(id)).collect();
        if !removed.is_empty() {
            self.save();
        }
        removed
    }

    /// Removes the bookmark or folder with this id, returning it (for Undo).
    pub fn remove(&mut self, id: u64) -> Option<Removed> {
        let removed = self.take(id);
        if removed.is_some() {
            self.save();
        }
        removed
    }

    /// Takes a node out of the tree (without saving), noting where it was.
    fn take(&mut self, id: u64) -> Option<Removed> {
        fn locate(nodes: &[Node], id: u64, parent: Parent) -> Option<(Parent, usize)> {
            if let Some(i) = nodes.iter().position(|n| n.id == id) {
                return Some((parent, i));
            }
            nodes.iter().find_map(|n| locate(&n.children, id, Parent::Folder(n.id)))
        }
        let (parent, index) = locate(&self.bar, id, Parent::Bar).or_else(|| locate(&self.other, id, Parent::Other))?;
        let node = self.children_mut(&parent)?.remove(index);
        Some(Removed { parent, index, node })
    }

    /// Undo: puts removed bookmarks back where they were (on the bar if their folder
    /// is gone since), newest removal last so positions line up.
    pub fn put_back(&mut self, removed: Vec<Removed>) {
        for r in removed.into_iter().rev() {
            let parent = if self.children_mut(&r.parent).is_some() { r.parent } else { Parent::Bar };
            // Bookmarked again since it was removed: don't add it twice.
            if r.node.url.as_deref().is_some_and(|u| self.contains_url(u)) {
                continue;
            }
            if let Some(list) = self.children_mut(&parent) {
                let at = r.index.min(list.len());
                list.insert(at, r.node);
            }
        }
        self.save();
    }

    pub fn find(&self, id: u64) -> Option<&Node> {
        fn walk(nodes: &[Node], id: u64) -> Option<&Node> {
            nodes.iter().find_map(|n| if n.id == id { Some(n) } else { walk(&n.children, id) })
        }
        walk(&self.bar, id).or_else(|| walk(&self.other, id))
    }

    /// Adds bookmarks brought over from another browser. If the bar is still empty the
    /// other browser's bar goes straight onto it (like a fresh install); otherwise
    /// everything goes into one "Imported from …" folder on the bar.
    /// Merges bookmarks from another browser. Links already bookmarked are left out, so
    /// importing twice doesn't double everything. Returns (added, already had).
    pub fn import(&mut self, source: &str, mut bar: Vec<Node>, mut other: Vec<Node>) -> (usize, usize) {
        let offered = count_links(&bar) + count_links(&other);
        fn drop_known(nodes: &mut Vec<Node>, have: &Bookmarks) {
            nodes.retain_mut(|n| {
                if n.is_folder() {
                    // Keep folders that were empty to begin with; drop ones emptied here.
                    let was_empty = n.children.is_empty();
                    drop_known(&mut n.children, have);
                    was_empty || !n.children.is_empty()
                } else {
                    !n.url.as_deref().is_some_and(|u| have.contains_url(u))
                }
            });
        }
        drop_known(&mut bar, self);
        drop_known(&mut other, self);
        let count = count_links(&bar) + count_links(&other);
        if count == 0 {
            return (0, offered);
        }
        self.assign_ids(&mut bar);
        self.assign_ids(&mut other);
        if self.bar.is_empty() {
            self.bar = bar;
            if self.other.is_empty() {
                self.other = other;
            } else if !other.is_empty() {
                let mut folder = Node::folder(&format!("Other bookmarks from {source}"), other);
                folder.id = self.next_id;
                self.next_id += 1;
                self.other.push(folder);
            }
        } else {
            let mut children = bar;
            if !other.is_empty() {
                let mut f = Node::folder("Other bookmarks", other);
                f.id = self.next_id;
                self.next_id += 1;
                children.push(f);
            }
            let mut folder = Node::folder(&format!("Imported from {source}"), children);
            folder.id = self.next_id;
            self.next_id += 1;
            self.bar.push(folder);
        }
        self.save();
        (count, offered - count)
    }

    fn children_mut(&mut self, parent: &Parent) -> Option<&mut Vec<Node>> {
        fn find(nodes: &mut [Node], id: u64) -> Option<&mut Node> {
            for n in nodes {
                if n.id == id {
                    return Some(n);
                }
                if let Some(f) = find(&mut n.children, id) {
                    return Some(f);
                }
            }
            None
        }
        match parent {
            Parent::Bar => Some(&mut self.bar),
            Parent::Other => Some(&mut self.other),
            Parent::Folder(id) => {
                let id = *id;
                match find(&mut self.bar, id) {
                    Some(n) => Some(&mut n.children),
                    None => find(&mut self.other, id).filter(|n| n.is_folder()).map(|n| &mut n.children),
                }
            }
        }
    }

    /// Renames a bookmark or folder (and changes a bookmark's address).
    pub fn edit(&mut self, id: u64, title: &str, url: Option<&str>) -> bool {
        fn walk(nodes: &mut [Node], id: u64, title: &str, url: Option<&str>) -> bool {
            for n in nodes {
                if n.id == id {
                    n.title = title.to_string();
                    if let (Some(u), false) = (url, n.is_folder()) {
                        n.url = Some(u.to_string());
                    }
                    return true;
                }
                if walk(&mut n.children, id, title, url) {
                    return true;
                }
            }
            false
        }
        let done = walk(&mut self.bar, id, title, url) || walk(&mut self.other, id, title, url);
        if done {
            self.save();
        }
        done
    }

    /// Adds a bookmark or (with no URL) a folder inside `parent` at `index` (end if None).
    pub fn insert(&mut self, parent: &Parent, index: Option<usize>, title: &str, url: Option<&str>) -> Option<u64> {
        let mut node = match url {
            Some(u) => Node::link(title, u),
            None => Node::folder(title, Vec::new()),
        };
        node.id = self.next_id;
        let list = self.children_mut(parent)?;
        let at = index.unwrap_or(list.len()).min(list.len());
        let id = node.id;
        list.insert(at, node);
        self.next_id += 1;
        self.save();
        Some(id)
    }

    /// Moves a bookmark or folder into `parent` at `index`.
    pub fn move_to(&mut self, id: u64, parent: &Parent, index: usize) -> bool {
        // A folder can't move into itself or one of its own subfolders.
        if let Parent::Folder(pid) = parent {
            let inside = |n: &Node| {
                fn has(n: &Node, id: u64) -> bool {
                    n.id == id || n.children.iter().any(|c| has(c, id))
                }
                has(n, *pid)
            };
            if self.find(id).is_none_or(inside) {
                return false;
            }
        }
        if self.children_mut(parent).is_none() {
            return false;
        }
        // Take the node out (remembering where, so the index can be adjusted).
        fn take(nodes: &mut Vec<Node>, id: u64) -> Option<(Node, *const Vec<Node>, usize)> {
            if let Some(i) = nodes.iter().position(|n| n.id == id) {
                let ptr = nodes as *const Vec<Node>;
                return Some((nodes.remove(i), ptr, i));
            }
            nodes.iter_mut().find_map(|n| take(&mut n.children, id))
        }
        let Some((node, from_list, from_index)) = take(&mut self.bar, id).or_else(|| take(&mut self.other, id)) else {
            return false;
        };
        let list = self.children_mut(parent).expect("checked above");
        let mut at = index;
        if std::ptr::eq(from_list, list as *const Vec<Node>) && from_index < at {
            at -= 1;
        }
        let at = at.min(list.len());
        list.insert(at, node);
        self.save();
        true
    }

    /// Bookmarks whose title or address contains what was typed, best first.
    pub fn search(&self, input: &str, limit: usize) -> Vec<BookmarkMatch> {
        let input = input.trim().to_lowercase();
        if input.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<(u32, BookmarkMatch)> = Vec::new();
        fn walk(nodes: &[Node], input: &str, found: &mut Vec<(u32, BookmarkMatch)>) {
            for n in nodes {
                if let Some(url) = &n.url {
                    let addr = strip_scheme(url).to_lowercase();
                    let title = n.title.to_lowercase();
                    let score = if addr.starts_with(input) {
                        3
                    } else if title.split_whitespace().any(|w| w.starts_with(input)) {
                        2
                    } else if addr.contains(input) || title.contains(input) {
                        1
                    } else {
                        0
                    };
                    if score > 0 {
                        found.push((score, BookmarkMatch { title: n.label(), url: url.clone() }));
                    }
                }
                walk(&n.children, input, found);
            }
        }
        walk(&self.bar, &input, &mut found);
        walk(&self.other, &input, &mut found);
        found.sort_by(|a, b| b.0.cmp(&a.0));
        let mut out: Vec<BookmarkMatch> = Vec::new();
        for (_, m) in found {
            if !out.iter().any(|o| o.url == m.url) {
                out.push(m);
            }
            if out.len() >= limit {
                break;
            }
        }
        out
    }
}

fn fix_ids(nodes: &mut [Node], seen: &mut std::collections::HashSet<u64>, next: &mut u64) {
    for n in nodes {
        if n.id == 0 || !seen.insert(n.id) {
            n.id = *next;
            *next += 1;
            seen.insert(n.id);
        }
        *next = (*next).max(n.id + 1);
        fix_ids(&mut n.children, seen, next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("flint-test-{name}-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        d
    }

    #[test]
    fn star_finds_a_bookmark_without_the_trailing_slash() {
        let dir = temp_dir("bm-slash");
        let _ = std::fs::remove_file(dir.join("bookmarks.json"));
        let mut b = Bookmarks::load(&dir);
        b.add("Example", "https://example.com");
        assert!(b.contains_url("https://example.com/"));
        let removed = b.remove_url("https://example.com/");
        assert_eq!(removed.len(), 1);
        assert!(!b.contains_url("https://example.com"));
        b.put_back(removed);
        assert!(b.contains_url("https://example.com"), "undo brings it back");
        assert_eq!(b.remove_url("https://example.com").len(), 1);
        assert!(!b.contains_url("https://example.com"));
        b.add("Docs", "https://example.com/docs");
        assert!(!b.contains_url("https://example.com/docs/"), "deeper paths must match exactly");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn importing_twice_adds_nothing_new() {
        let dir = temp_dir("bm-twice");
        let _ = std::fs::remove_file(dir.join("bookmarks.json"));
        let mut b = Bookmarks::load(&dir);
        let from_edge = || {
            (
                vec![Node::link("Rust", "https://www.rust-lang.org/"), Node::folder("News", vec![Node::link("BBC", "https://bbc.com/")])],
                vec![Node::link("Docs", "https://docs.rs/")],
            )
        };
        let (bar, other) = from_edge();
        assert_eq!(b.import("Edge", bar, other), (3, 0));
        let (bar, other) = from_edge();
        assert_eq!(b.import("Edge", bar, other), (0, 3));
        assert_eq!(count_links(&b.bar) + count_links(&b.other), 3);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn add_remove_import_search() {
        let dir = temp_dir("bm");
        let mut b = Bookmarks::load(&dir);
        b.add("GitHub", "https://github.com/");
        assert!(b.contains_url("https://github.com/"));
        let n = b.import(
            "Edge",
            vec![Node::link("Rust", "https://www.rust-lang.org/"), Node::folder("News", vec![Node::link("BBC", "https://bbc.com/")])],
            vec![Node::link("Docs", "https://docs.rs/")],
        );
        assert_eq!(n, (3, 0));
        // Bar was not empty, so the import went into one folder.
        assert_eq!(b.bar.len(), 2);
        assert_eq!(b.bar[1].title, "Imported from Edge");
        assert_eq!(b.search("rust", 5)[0].url, "https://www.rust-lang.org/");
        assert_eq!(b.search("bb", 5)[0].url, "https://bbc.com/");
        // Reload from disk: same content, unique ids.
        let b2 = Bookmarks::load(&dir);
        assert_eq!(count_links(&b2.bar), 4);
        let mut ids = Vec::new();
        fn collect(n: &[Node], ids: &mut Vec<u64>) {
            for x in n {
                ids.push(x.id);
                collect(&x.children, ids);
            }
        }
        collect(&b2.bar, &mut ids);
        let len = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), len);
        let mut b2 = b2;
        // Move "Rust" (inside the import folder) to the start of the bar, then back.
        let folder = b2.bar[1].id;
        let rust = b2.bar[1].children[0].id;
        assert!(b2.move_to(rust, &Parent::Bar, 0));
        assert_eq!(b2.bar[0].id, rust);
        assert!(!b2.move_to(folder, &Parent::Folder(folder), 0));
        assert!(b2.move_to(rust, &Parent::Folder(folder), 0));
        assert_eq!(b2.bar[1].children[0].id, rust);
        // Reorder within the same list.
        let first = b2.bar[0].id;
        assert!(b2.move_to(first, &Parent::Bar, 2));
        assert_eq!(b2.bar[1].id, first);
        let new_folder = b2.insert(&Parent::Other, None, "New", None).unwrap();
        assert!(b2.edit(new_folder, "Renamed", None));
        assert_eq!(b2.find(new_folder).unwrap().title, "Renamed");
        assert!(!b2.remove_url("https://bbc.com/").is_empty());
        assert!(!b2.contains_url("https://bbc.com/"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
