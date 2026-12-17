//! Browsing history in SQLite, used for address bar suggestions.

use std::cell::RefCell;
use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::{Connection, params};

use crate::util::{now_secs, strip_scheme};

pub struct History {
    db: Connection,
    /// The last search's ranked results. Typing one key asks twice (inline completion,
    /// then the dropdown), so the second ask reuses the first. Cleared by any change.
    last_search: RefCell<Option<(String, Instant, Vec<HistoryMatch>)>>,
}

#[derive(Clone, Debug)]
pub struct HistoryMatch {
    pub url: String,
    pub title: String,
    pub score: f64,
    /// The input is a prefix of the URL (after "https://www.").
    pub prefix: bool,
}

impl History {
    pub fn open(path: &Path) -> rusqlite::Result<History> {
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS urls (
                 id INTEGER PRIMARY KEY,
                 url TEXT NOT NULL UNIQUE,
                 title TEXT NOT NULL DEFAULT '',
                 visit_count INTEGER NOT NULL DEFAULT 0,
                 typed_count INTEGER NOT NULL DEFAULT 0,
                 last_visit INTEGER NOT NULL DEFAULT 0
             );
             CREATE INDEX IF NOT EXISTS urls_last_visit ON urls(last_visit DESC);",
        )?;
        Ok(History { db, last_search: RefCell::new(None) })
    }

    pub fn record_visit(&self, url: &str, title: &str, typed: bool) {
        self.last_search.take();
        let r = self.db.execute(
            "INSERT INTO urls (url, title, visit_count, typed_count, last_visit) VALUES (?1, ?2, 1, ?3, ?4)
             ON CONFLICT(url) DO UPDATE SET
                 visit_count = visit_count + 1,
                 typed_count = typed_count + ?3,
                 last_visit = ?4,
                 title = CASE WHEN ?2 = '' THEN title ELSE ?2 END",
            params![url, title, typed as i64, now_secs()],
        );
        if let Err(e) = r {
            crate::log!("history: record failed: {e}");
        }
    }

    pub fn update_title(&self, url: &str, title: &str) {
        self.last_search.take();
        let _ = self.db.execute("UPDATE urls SET title = ?2 WHERE url = ?1", params![url, title]);
    }

    /// Merges history brought over from another browser: (url, title, visits, typed,
    /// last visit). Importing the same data twice doesn't double the counts.
    pub fn import(&self, rows: &[(String, String, i64, i64, i64)]) -> rusqlite::Result<usize> {
        let _ = self.db.busy_timeout(std::time::Duration::from_secs(10));
        self.last_search.take();
        let tx = self.db.unchecked_transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO urls (url, title, visit_count, typed_count, last_visit) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(url) DO UPDATE SET
                     visit_count = max(visit_count, ?3),
                     typed_count = max(typed_count, ?4),
                     last_visit = max(last_visit, ?5),
                     title = CASE WHEN title = '' THEN ?2 ELSE title END",
            )?;
            for (url, title, visits, typed, last) in rows {
                stmt.execute(params![url, title, visits, typed, last])?;
            }
        }
        tx.commit()?;
        Ok(rows.len())
    }

    /// Pages for the History page: newest first, visited before `before` (seconds), optionally
    /// matching `query`. Returns (url, title, last visit).
    /// One page of history, newest first, starting after the row (`before`, `after_url`)
    /// the previous page ended on. Visit times are whole seconds, so several rows can
    /// share one: the address breaks the tie and none is skipped between pages.
    pub fn list(&self, query: &str, before: i64, after_url: Option<&str>, limit: usize) -> Vec<(String, String, i64)> {
        let like = format!("%{}%", query.trim().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        let Ok(mut stmt) = self.db.prepare_cached(
            "SELECT url, title, last_visit FROM urls
             WHERE (last_visit < ?1 OR (last_visit = ?1 AND ?4 IS NOT NULL AND url < ?4))
               AND (?2 = '%%' OR url LIKE ?2 ESCAPE '\\' OR title LIKE ?2 ESCAPE '\\')
             ORDER BY last_visit DESC, url DESC LIMIT ?3",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![before, like, limit as i64, after_url], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// Writes a consistent copy of the database to `path` (for backups; it's open).
    pub fn copy_to(&self, path: &Path) -> bool {
        let r = self.db.execute("VACUUM INTO ?1", params![path.to_string_lossy()]);
        if let Err(e) = &r {
            crate::log!("history: copy failed: {e}");
        }
        r.is_ok()
    }

    /// The sites visited most, for the new tab page: one per site, scored by visits
    /// (typed ones count double) and faded over a few weeks, so old habits drop off.
    /// Skips sites in `hidden`. Returns (host, the site's home page, name).
    pub fn top_sites(&self, limit: usize, hidden: &[String]) -> Vec<(String, String, String)> {
        let since = now_secs() - 90 * 86400;
        let Ok(mut stmt) = self.db.prepare_cached(
            "SELECT url, title, visit_count, typed_count, last_visit FROM urls
             WHERE last_visit > ?1 ORDER BY last_visit DESC LIMIT 5000",
        ) else {
            return Vec::new();
        };
        let rows: Vec<(String, String, i64, i64, i64)> = stmt
            .query_map(params![since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default();
        let now = now_secs();
        // host -> (score, best single page's score, its origin, title of the home page)
        let mut sites: std::collections::HashMap<String, (f64, f64, String, String)> = std::collections::HashMap::new();
        for (url, title, visits, typed, last) in &rows {
            let Some(host) = crate::util::host_of(url) else { continue };
            if hidden.iter().any(|h| *h == host) {
                continue;
            }
            let days = (now - last).max(0) as f64 / 86400.0;
            let score = (*visits + *typed) as f64 / (1.0 + days / 14.0);
            let e = sites.entry(host).or_insert((0.0, -1.0, String::new(), String::new()));
            e.0 += score;
            if score > e.1 {
                // Link to the site as it was visited ("www." or not, its port).
                let (scheme, rest) = url.split_once("://").unwrap_or(("https", url));
                let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
                let authority = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
                e.1 = score;
                e.2 = format!("{scheme}://{authority}/");
            }
            let path = strip_scheme(url).split_once('/').map_or("", |(_, p)| p);
            if path.is_empty() && !title.is_empty() {
                e.3 = title.clone();
            }
        }
        let mut list: Vec<_> = sites.into_iter().collect();
        list.sort_by(|a, b| b.1.0.total_cmp(&a.1.0).then_with(|| a.0.cmp(&b.0)));
        list.truncate(limit);
        list.into_iter()
            .map(|(host, (_, _, home, title))| {
                let name = site_name(&title).unwrap_or_else(|| host.clone());
                (host, home, name)
            })
            .collect()
    }

    pub fn delete(&self, url: &str) {
        self.last_search.take();
        let _ = self.db.execute("DELETE FROM urls WHERE url = ?1", params![url]);
    }

    /// Deletes pages visited since `since` (seconds; 0 = everything).
    pub fn clear_since(&self, since: i64) {
        self.last_search.take();
        let _ = self.db.execute("DELETE FROM urls WHERE last_visit >= ?1", params![since]);
    }

    /// Best matches for what the user typed, highest score first.
    pub fn suggest(&self, input: &str, limit: usize) -> Vec<HistoryMatch> {
        let input = input.trim().to_lowercase();
        if input.is_empty() {
            return Vec::new();
        }
        if let Some((text, at, matches)) = &*self.last_search.borrow() {
            // Only within the same keystroke: another connection (an import) may have written since.
            if *text == input && at.elapsed() < Duration::from_secs(1) {
                return matches.iter().take(limit).cloned().collect();
            }
        }
        let like = format!("%{}%", input.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        let mut stmt = match self.db.prepare_cached(
            "SELECT url, title, visit_count, typed_count, last_visit FROM urls
             WHERE url LIKE ?1 ESCAPE '\\' OR title LIKE ?1 ESCAPE '\\'
             ORDER BY last_visit DESC LIMIT 300",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let now = now_secs();
        let rows = stmt.query_map(params![like], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
            ))
        });
        let Ok(rows) = rows else { return Vec::new() };
        let mut out: Vec<HistoryMatch> = rows
            .flatten()
            .map(|(url, title, visits, typed, last)| {
                let stripped = strip_scheme(&url).to_lowercase();
                let prefix = stripped.starts_with(&input);
                let age_days = ((now - last).max(0) as f64) / 86_400.0;
                let recency = 1.0 / (1.0 + age_days / 7.0);
                let frequency = (visits as f64 + 3.0 * typed as f64).ln_1p();
                let mut score = frequency * (0.5 + recency);
                if prefix {
                    score *= 3.0;
                    // Prefer short URLs (site roots) for prefix matches.
                    score /= 1.0 + (stripped.len().saturating_sub(input.len()) as f64) / 40.0;
                }
                HistoryMatch { url, title, score, prefix }
            })
            .collect();
        out.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
        let first = out.iter().take(limit).cloned().collect();
        *self.last_search.borrow_mut() = Some((input, Instant::now(), out));
        first
    }

    /// The best URL to complete inline as the user types (Chrome-style).
    pub fn inline_completion(&self, input: &str) -> Option<HistoryMatch> {
        let input_l = input.trim().to_lowercase();
        if input_l.is_empty() || input_l.contains(' ') {
            return None;
        }
        let matches = self.suggest(&input_l, 20);
        // Prefer a site root ("example.com/") that matches, then any prefix match.
        let root = matches.iter().find(|m| {
            let s = strip_scheme(&m.url).to_lowercase();
            s.starts_with(&input_l) && s.trim_end_matches('/').split('/').count() == 1
        });
        root.or_else(|| matches.iter().find(|m| m.prefix)).cloned()
    }
}

/// A short name for a site from its home page's title: "(3) Home - Example" ->
/// "Example". Page titles usually end with the site's name after a dash or bar.
fn site_name(title: &str) -> Option<String> {
    let mut t = title.trim();
    // A count of unread things in front: "(3) Inbox".
    if let Some(rest) = t.strip_prefix('(').and_then(|r| r.split_once(") ")) {
        if rest.0.chars().all(|c| c.is_ascii_digit() || c == '+') {
            t = rest.1.trim();
        }
    }
    let last = [" - ", " | ", " \u{2013} ", " \u{2014} ", " \u{b7} ", " : "]
        .iter()
        .filter_map(|sep| t.rsplit_once(sep).map(|(_, l)| l.trim()))
        .min_by_key(|l| l.len())
        .unwrap_or(t);
    (!last.is_empty() && last.chars().count() <= 24).then(|| last.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db(name: &str) -> (std::path::PathBuf, History) {
        let dir = std::env::temp_dir().join(format!("flint-history-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let h = History::open(&dir.join("history.db")).unwrap();
        (dir, h)
    }

    #[test]
    fn paging_skips_nothing_when_visits_share_a_second() {
        let (dir, h) = temp_db("paging");
        for i in 0..5 {
            h.record_visit(&format!("https://site{i}.example/"), "", false);
        }
        h.db.execute("UPDATE urls SET last_visit = 1000", []).unwrap();
        let mut seen = Vec::new();
        let (mut before, mut after) = (i64::MAX, None::<String>);
        loop {
            let page = h.list("", before, after.as_deref(), 2);
            if page.is_empty() {
                break;
            }
            let last = page.last().unwrap().clone();
            seen.extend(page.into_iter().map(|r| r.0));
            (before, after) = (last.2, Some(last.0));
        }
        assert_eq!(seen.len(), 5, "every page shown once: {seen:?}");
        drop(h);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn repeated_search_sees_new_visits() {
        let (dir, h) = temp_db("repeat");
        h.record_visit("https://example.com/", "Example", true);
        assert_eq!(h.suggest("exa", 20).len(), 1);
        assert_eq!(h.suggest("exa", 10).len(), 1, "the second ask reuses the first");
        h.record_visit("https://example.org/", "Example org", true);
        assert_eq!(h.suggest("exa", 10).len(), 2, "a new visit clears the reused result");
        h.delete("https://example.com/");
        assert_eq!(h.suggest("exa", 10).len(), 1, "a delete clears it too");
        drop(h);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn site_names_are_short() {
        assert_eq!(site_name("(1) Home - Roblox").as_deref(), Some("Roblox"));
        assert_eq!(site_name("YouTube").as_deref(), Some("YouTube"));
        assert_eq!(site_name("Inbox | Mail | Example Corp").as_deref(), Some("Example Corp"));
        assert_eq!(site_name(""), None);
        assert_eq!(site_name("A very long home page title with no separator in it"), None);
    }

    #[test]
    fn top_sites_groups_by_site_and_skips_hidden() {
        let (dir, h) = temp_db("top");
        for _ in 0..3 {
            h.record_visit("https://www.news.example/story/1", "Story", false);
            h.record_visit("https://www.news.example/story/2", "Story 2", false);
        }
        h.record_visit("https://www.news.example/", "News", false);
        h.record_visit("https://mail.example/inbox", "Inbox", true);
        h.record_visit("https://rare.example/", "Rare", false);
        let top = h.top_sites(8, &[]);
        assert_eq!(top[0], ("news.example".to_string(), "https://www.news.example/".to_string(), "News".to_string()));
        assert_eq!(top[1].0, "mail.example", "a typed visit counts double");
        assert_eq!(top[1].2, "mail.example", "no home page title: the site's name");
        assert_eq!(top.len(), 3);
        let top = h.top_sites(8, &["news.example".to_string()]);
        assert!(top.iter().all(|t| t.0 != "news.example"));
        assert_eq!(h.top_sites(1, &[]).len(), 1);
        drop(h);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Timing only: cargo test -p flint --release -- --ignored --nocapture typing_speed
    #[test]
    #[ignore]
    fn typing_speed_with_big_history() {
        let (dir, h) = temp_db("speed");
        let rows: Vec<_> = (0..100_000i64)
            .map(|i| (format!("https://site{}.com/page/{i}?q={}", i % 3000, i * 7919 % 100_003), format!("Page {i} title"), 1, 0, 1_700_000_000 + i))
            .collect();
        h.import(&rows).unwrap();
        let mut times = Vec::new();
        for i in 0..15 {
            let text = format!("zq{i}"); // matches nothing: the slowest case, a full scan
            let t = Instant::now();
            let _ = h.inline_completion(&text);
            let a = t.elapsed().as_secs_f64() * 1000.0;
            let _ = h.suggest(&text, 10);
            times.push(t.elapsed().as_secs_f64() * 1000.0);
            if i == 14 { println!("inline {a:.1} ms, then dropdown {:.1} ms", times[i] - a); }
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!("one keystroke, 100k-page history: median {:.1} ms", times[times.len() / 2]);
        drop(h);
        let _ = std::fs::remove_dir_all(dir);
    }
}
