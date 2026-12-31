/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The history of the profile, in the same SQLite database and schema as LibWebView/HistoryStore.cpp, so that the Qt UI
//! and this one share it.

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};

use crate::hub::TRANSITION_OMNIBOX;

/// The migrations of HistoryStore::migrate_schema(), which have to stay the same as they are there.
const MIGRATIONS: [(u32, &str); 5] = [
    (
        1,
        "CREATE TABLE IF NOT EXISTS History (
            url TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            favicon TEXT,
            visit_count INTEGER NOT NULL,
            last_visited_time INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS HistoryLastVisitedTimeIndex ON History(last_visited_time DESC);",
    ),
    (
        2,
        "ALTER TABLE History ADD COLUMN direct_visit_count INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE History ADD COLUMN last_qualifying_visit_time INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE History ADD COLUMN last_direct_visit_time INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE History ADD COLUMN decayed_visit_score REAL NOT NULL DEFAULT 0;
        ALTER TABLE History ADD COLUMN decayed_direct_score REAL NOT NULL DEFAULT 0;
        ALTER TABLE History ADD COLUMN score_updated_at INTEGER NOT NULL DEFAULT 0;
        UPDATE History
        SET last_qualifying_visit_time = last_visited_time,
            decayed_visit_score = MIN(CAST(visit_count AS REAL), 8.0),
            score_updated_at = last_visited_time;",
    ),
    (
        3,
        "CREATE TABLE OmniboxEngagements (
            normalized_input TEXT NOT NULL,
            destination_kind INTEGER NOT NULL,
            destination_key TEXT NOT NULL,
            destination TEXT NOT NULL,
            explicit_use_count INTEGER NOT NULL,
            default_use_count INTEGER NOT NULL,
            last_used_time INTEGER NOT NULL,
            PRIMARY KEY (normalized_input, destination_kind, destination_key)
        );
        CREATE INDEX OmniboxEngagementsByInput ON OmniboxEngagements(destination_kind, normalized_input);",
    ),
    (
        4,
        "ALTER TABLE History DROP COLUMN favicon;
        ALTER TABLE History ADD COLUMN favicon_hash TEXT;",
    ),
    (
        5,
        "ALTER TABLE History ADD COLUMN favicon_root_site TEXT;
        CREATE INDEX HistoryRootFaviconIndex ON History(favicon_root_site, last_visited_time DESC, url)
        WHERE favicon_root_site IS NOT NULL;",
    ),
];
const LATEST_VERSION: u32 = MIGRATIONS[MIGRATIONS.len() - 1].0;

/// Visits are counted per URL. The times are milliseconds since the epoch, as LibDatabase stores UnixDateTime.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Entry {
    pub url: String,
    pub title: String,
    pub visit_count: i64,
    pub last_visited_time: i64,
    direct_visit_count: i64,
    last_qualifying_visit_time: i64,
    last_direct_visit_time: i64,
    decayed_visit_score: f64,
    decayed_direct_score: f64,
    score_updated_at: i64,
}

const ENTRY_COLUMNS: &str =
    "url, title, visit_count, last_visited_time, direct_visit_count, last_qualifying_visit_time,
    last_direct_visit_time, decayed_visit_score, decayed_direct_score, score_updated_at";
const BROWSABLE: &str = "(url LIKE 'http://%' OR url LIKE 'https://%' OR url LIKE 'file:%')";

fn entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<Entry> {
    Ok(Entry {
        url: row.get(0)?,
        title: row.get(1)?,
        visit_count: row.get(2)?,
        last_visited_time: row.get(3)?,
        direct_visit_count: row.get(4)?,
        last_qualifying_visit_time: row.get(5)?,
        last_direct_visit_time: row.get(6)?,
        decayed_visit_score: row.get(7)?,
        decayed_direct_score: row.get(8)?,
        score_updated_at: row.get(9)?,
    })
}

/// normalize_url_for_history(): web pages and local files, without their fragments.
pub(super) fn normalize(url: &str) -> Option<&str> {
    let is_browsable = ["http://", "https://", "file:"]
        .iter()
        .any(|scheme| url.len() >= scheme.len() && url[..scheme.len()].eq_ignore_ascii_case(scheme));
    let url = url.split('#').next()?;
    (is_browsable && !url.is_empty()).then_some(url)
}

/// What address text is without its scheme and a leading "www.", for matching what was typed against URLs.
pub(super) fn address_without_scheme(text: &str) -> &str {
    let text = text.trim();
    let text = match text.find("://") {
        Some(end)
            if text[..end]
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte)) =>
        {
            &text[end + 3..]
        }
        _ => text.strip_prefix("file:").unwrap_or(text),
    };
    match text.get(..4) {
        Some(www) if www.eq_ignore_ascii_case("www.") => &text[4..],
        _ => text,
    }
}

/// The host of a URL, without its port, if it has one.
pub(super) fn host(url: &str) -> Option<&str> {
    let authority = url.split_once("://")?.1.split(['/', '?', '#']).next()?;
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let host = if host.starts_with('[') {
        let end = host.find(']')?;
        &host[..=end]
    } else {
        host.split(':').next()?
    };
    (!host.is_empty()).then_some(host)
}

/// score_after_event() of HistoryStore.cpp.
fn score_after_event(score: f64, score_updated_at: i64, event_time: i64, half_life_in_days: f64) -> f64 {
    let elapsed_seconds = (event_time.div_euclid(1000) - score_updated_at.div_euclid(1000)) as f64;
    if elapsed_seconds >= 0.0 {
        return score * ak::math::pow(0.5, elapsed_seconds / (half_life_in_days * 86_400.0)) + 1.0;
    }
    score + ak::math::pow(0.5, -elapsed_seconds / (half_life_in_days * 86_400.0))
}

/// HistoryVisitTransition: Omnibox, Link and Other count toward the score, Redirect, Reload and Restore do not.
fn transition_updates_general_score(transition: u8) -> bool {
    const LINK: u8 = 1;
    const OTHER: u8 = 5;
    matches!(transition, TRANSITION_OMNIBOX | LINK | OTHER)
}

/// entry_after_visit() of HistoryStore.cpp.
fn entry_after_visit(
    existing: Option<Entry>,
    url: &str,
    title: Option<&str>,
    visited_at: i64,
    transition: u8,
) -> Entry {
    let mut entry = existing.unwrap_or_else(|| Entry {
        url: url.to_owned(),
        last_visited_time: visited_at,
        ..Entry::default()
    });
    if let Some(title) = title.filter(|title| !title.is_empty()) {
        title.clone_into(&mut entry.title);
    }
    entry.visit_count = entry.visit_count.saturating_add(1);
    entry.last_visited_time = entry.last_visited_time.max(visited_at);
    if transition_updates_general_score(transition) {
        entry.decayed_visit_score =
            score_after_event(entry.decayed_visit_score, entry.score_updated_at, visited_at, 30.0);
        entry.last_qualifying_visit_time = entry.last_qualifying_visit_time.max(visited_at);
        if transition == TRANSITION_OMNIBOX {
            entry.direct_visit_count = entry.direct_visit_count.saturating_add(1);
            entry.decayed_direct_score =
                score_after_event(entry.decayed_direct_score, entry.score_updated_at, visited_at, 60.0);
            entry.last_direct_visit_time = entry.last_direct_visit_time.max(visited_at);
        }
        entry.score_updated_at = entry.score_updated_at.max(visited_at);
    }
    entry
}

/// How well an entry matches what was typed, lower being better, as match_rank() of HistoryStore.cpp ranks them: the
/// address itself, then an address that goes on past a host, then any address that starts so, then titles.
fn match_rank(entry: &Entry, query: &str) -> Option<u8> {
    let address_query = address_without_scheme(query).to_lowercase();
    let address = address_without_scheme(&entry.url).to_lowercase();
    if !address_query.is_empty()
        && let Some(suffix) = address.strip_prefix(&address_query)
    {
        return Some(match suffix {
            "" | "/" => 0,
            _ if suffix.starts_with(['/', ':']) => 1,
            _ => 2,
        });
    }
    let query = query.trim().to_lowercase();
    let title = entry.title.to_lowercase();
    if query.chars().count() >= 3 && title.starts_with(&query) {
        return Some(3);
    }
    (query.chars().count() >= 3 && (title.contains(&query) || address.contains(&address_query))).then_some(4)
}

fn escape_like(text: &str) -> String {
    text.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

pub(super) struct History {
    database: Connection,
    /// A database of a newer browser is read, but not written to.
    is_writable: bool,
}

impl History {
    pub(super) fn open(path: &Path) -> rusqlite::Result<Self> {
        Self::new(Connection::open(path)?)
    }

    /// For a profile without SQL databases, as HistoryStore::create() keeps one in memory.
    pub(super) fn in_memory() -> rusqlite::Result<Self> {
        Self::new(Connection::open_in_memory()?)
    }

    fn new(database: Connection) -> rusqlite::Result<Self> {
        database.busy_timeout(Duration::from_millis(250))?;
        // As LibDatabase opens its databases.
        let _: String = database.query_row("PRAGMA journal_mode = WAL;", [], |row| row.get(0))?;
        let is_writable = Self::migrate(&database)?;
        Ok(Self { database, is_writable })
    }

    /// Database::migrate() for the History store. Answers whether the schema is one this UI knows.
    fn migrate(database: &Connection) -> rusqlite::Result<bool> {
        let transaction = database.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS SchemaVersions (store TEXT PRIMARY KEY, version INTEGER NOT NULL);",
        )?;
        let recorded: u32 = transaction
            .query_row(
                "SELECT version FROM SchemaVersions WHERE store = 'History';",
                [],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0);
        if recorded > LATEST_VERSION {
            return Ok(false);
        }
        for (version, sql) in MIGRATIONS {
            if version > recorded {
                transaction.execute_batch(sql)?;
            }
        }
        transaction.execute(
            "INSERT INTO SchemaVersions (store, version) VALUES ('History', ?1)
            ON CONFLICT(store) DO UPDATE SET version = excluded.version;",
            [LATEST_VERSION],
        )?;
        transaction.commit()?;
        Ok(true)
    }

    fn entry(&self, url: &str) -> rusqlite::Result<Option<Entry>> {
        self.database
            .query_row(
                &format!("SELECT {ENTRY_COLUMNS} FROM History WHERE url = ?1;"),
                [url],
                entry,
            )
            .optional()
    }

    /// Answers the entry after the visit, for the Hub, which tells the extensions.
    pub(super) fn record_visit(
        &self,
        url: &str,
        title: Option<&str>,
        visited_at: i64,
        transition: u8,
    ) -> rusqlite::Result<Option<Entry>> {
        let Some(url) = normalize(url).filter(|_| self.is_writable) else {
            return Ok(None);
        };
        let entry = entry_after_visit(self.entry(url)?, url, title, visited_at, transition);
        self.database.execute(
            "INSERT INTO History (url, title, visit_count, last_visited_time, direct_visit_count,
                last_qualifying_visit_time, last_direct_visit_time, decayed_visit_score, decayed_direct_score,
                score_updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
            ON CONFLICT(url) DO UPDATE SET
                title = CASE WHEN excluded.title != '' THEN excluded.title ELSE History.title END,
                visit_count = excluded.visit_count,
                last_visited_time = excluded.last_visited_time,
                direct_visit_count = excluded.direct_visit_count,
                last_qualifying_visit_time = excluded.last_qualifying_visit_time,
                last_direct_visit_time = excluded.last_direct_visit_time,
                decayed_visit_score = excluded.decayed_visit_score,
                decayed_direct_score = excluded.decayed_direct_score,
                score_updated_at = excluded.score_updated_at;",
            params![
                url,
                title.unwrap_or_default(),
                entry.visit_count,
                entry.last_visited_time,
                entry.direct_visit_count,
                entry.last_qualifying_visit_time,
                entry.last_direct_visit_time,
                entry.decayed_visit_score,
                entry.decayed_direct_score,
                entry.score_updated_at,
            ],
        )?;
        Ok(Some(entry))
    }

    pub(super) fn update_title(&self, url: &str, title: &str) -> rusqlite::Result<()> {
        if let Some(url) = normalize(url).filter(|_| self.is_writable && !title.is_empty()) {
            self.database
                .execute("UPDATE History SET title = ?1 WHERE url = ?2;", [title, url])?;
        }
        Ok(())
    }

    /// The entries to suggest for what was typed, best first.
    /// shortcut: ranks the 500 most recent entries that contain the text, rank in SQL once histories grow large.
    pub(super) fn suggest(&self, query: &str, limit: usize) -> Vec<Entry> {
        let address_query = address_without_scheme(query);
        if address_query.is_empty() {
            return Vec::new();
        }
        let pattern = format!("%{}%", escape_like(address_query));
        let title_pattern = format!("%{}%", escape_like(query.trim()));
        let Ok(mut statement) = self.database.prepare_cached(&format!(
            "SELECT {ENTRY_COLUMNS} FROM History WHERE {BROWSABLE} AND (url LIKE ?1 ESCAPE '\\' OR title LIKE ?2 ESCAPE '\\')
            ORDER BY last_visited_time DESC LIMIT 500;"
        )) else {
            return Vec::new();
        };
        let Ok(rows) = statement.query_map([&pattern, &title_pattern], entry) else {
            return Vec::new();
        };
        let mut matches: Vec<_> = rows
            .flatten()
            .filter_map(|entry| Some((match_rank(&entry, query)?, entry)))
            .collect();
        matches.sort_by(|(left_rank, left), (right_rank, right)| {
            left_rank
                .cmp(right_rank)
                .then(right.direct_visit_count.cmp(&left.direct_visit_count))
                .then(right.decayed_direct_score.total_cmp(&left.decayed_direct_score))
                .then(right.decayed_visit_score.total_cmp(&left.decayed_visit_score))
                .then(right.visit_count.cmp(&left.visit_count))
                .then(right.last_visited_time.cmp(&left.last_visited_time))
        });
        matches.into_iter().take(limit).map(|(_, entry)| entry).collect()
    }

    /// The entries of about:history, most recent first, that have every word of the query in their title or URL.
    /// shortcut: filters every entry in Rust, filter in SQL once histories grow large.
    pub(super) fn list(&self, query: &str, offset: usize, limit: usize) -> Vec<Entry> {
        let words: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
        let Ok(mut statement) = self.database.prepare_cached(&format!(
            "SELECT {ENTRY_COLUMNS} FROM History WHERE {BROWSABLE} ORDER BY last_visited_time DESC, url ASC;"
        )) else {
            return Vec::new();
        };
        let Ok(rows) = statement.query_map([], entry) else {
            return Vec::new();
        };
        rows.flatten()
            .filter(|entry| {
                let text = format!("{} {}", entry.title, entry.url).to_lowercase();
                words.iter().all(|word| text.contains(word))
            })
            .skip(offset)
            .take(limit)
            .collect()
    }

    pub(super) fn remove(&self, url: &str) -> rusqlite::Result<bool> {
        Ok(self.is_writable && self.database.execute("DELETE FROM History WHERE url = ?1;", [url])? > 0)
    }

    /// Removes the entries of the host of the URL and of its subdomains, and answers their URLs.
    pub(super) fn remove_site(&self, url: &str) -> rusqlite::Result<Vec<String>> {
        if !self.is_writable {
            return Ok(Vec::new());
        }
        let Some(site) = host(url).map(|host| address_without_scheme(host).to_lowercase()) else {
            return Ok(Vec::new());
        };
        let matches_site = |candidate: &str| {
            host(candidate).is_some_and(|host| {
                let host = host.to_lowercase();
                host == site || host.ends_with(&format!(".{site}"))
            })
        };
        let transaction = self.database.unchecked_transaction()?;
        let urls: Vec<String> = transaction
            .prepare("SELECT url FROM History;")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?
            .into_iter()
            .filter(|candidate| matches_site(candidate))
            .collect();
        for candidate in &urls {
            transaction.execute("DELETE FROM History WHERE url = ?1;", [candidate])?;
        }
        let destinations: Vec<String> = transaction
            .prepare("SELECT DISTINCT destination FROM OmniboxEngagements;")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?
            .into_iter()
            .filter(|candidate| matches_site(candidate))
            .collect();
        for destination in &destinations {
            transaction.execute("DELETE FROM OmniboxEngagements WHERE destination = ?1;", [destination])?;
        }
        transaction.commit()?;
        Ok(urls)
    }

    /// Removes the entries visited at or after the time, and answers their URLs.
    pub(super) fn remove_visited_since(&self, since: i64) -> rusqlite::Result<Vec<String>> {
        if !self.is_writable {
            return Ok(Vec::new());
        }
        let urls = self
            .database
            .prepare("DELETE FROM History WHERE last_visited_time >= ?1 RETURNING url;")?
            .query_map([since], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        self.database
            .execute("DELETE FROM OmniboxEngagements WHERE last_used_time >= ?1;", [since])?;
        Ok(urls)
    }

    pub(super) fn clear(&self) -> rusqlite::Result<()> {
        if self.is_writable {
            self.database
                .execute_batch("DELETE FROM History; DELETE FROM OmniboxEngagements;")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;

    #[test]
    fn migrations_record_the_latest_version_and_run_once() {
        let history = History::in_memory().unwrap();
        assert!(History::migrate(&history.database).unwrap());
        let version: u32 = history
            .database
            .query_row(
                "SELECT version FROM SchemaVersions WHERE store = 'History';",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version, 5);
    }

    #[test]
    fn a_newer_schema_is_not_written_to() {
        let database = Connection::open_in_memory().unwrap();
        database
            .execute_batch(
                "CREATE TABLE SchemaVersions (store TEXT PRIMARY KEY, version INTEGER NOT NULL);
                INSERT INTO SchemaVersions VALUES ('History', 99);",
            )
            .unwrap();
        let history = History::new(database).unwrap();
        assert_eq!(history.record_visit("https://example.com/", None, 0, 1).unwrap(), None);
    }

    #[test]
    fn visits_count_and_score_as_history_store_does() {
        let history = History::in_memory().unwrap();
        history
            .record_visit("https://example.com/page#part", Some("Page"), DAY, TRANSITION_OMNIBOX)
            .unwrap();
        let entry = history
            .record_visit("https://example.com/page", None, 31 * DAY, 1)
            .unwrap()
            .unwrap();
        assert_eq!(entry.url, "https://example.com/page");
        assert_eq!(entry.title, "Page");
        assert_eq!((entry.visit_count, entry.direct_visit_count), (2, 1));
        assert_eq!(entry.last_visited_time, 31 * DAY);
        // One visit thirty days ago has half its weight.
        assert!((entry.decayed_visit_score - 1.5).abs() < 1e-9);
        assert_eq!(history.record_visit("about:blank", None, DAY, 1).unwrap(), None);
    }

    #[test]
    fn suggestions_rank_addresses_before_titles() {
        let history = History::in_memory().unwrap();
        history
            .record_visit("https://www.example.com/", Some("Example"), DAY, 1)
            .unwrap();
        history
            .record_visit("https://example.com/docs", Some("Docs"), 2 * DAY, 1)
            .unwrap();
        history
            .record_visit("https://other.org/", Some("An example site"), 3 * DAY, 1)
            .unwrap();
        let urls: Vec<_> = history.suggest("exa", 8).into_iter().map(|entry| entry.url).collect();
        assert_eq!(
            urls,
            [
                "https://example.com/docs",
                "https://www.example.com/",
                "https://other.org/"
            ]
        );
        let urls: Vec<_> = history
            .suggest("example.com", 8)
            .into_iter()
            .map(|entry| entry.url)
            .collect();
        assert_eq!(urls[0], "https://www.example.com/");
        assert!(history.suggest("100%", 8).is_empty());
    }

    #[test]
    fn listing_and_removing_sites() {
        let history = History::in_memory().unwrap();
        for (index, url) in ["https://a.example.com/", "https://example.com/x", "https://other.org/"]
            .iter()
            .enumerate()
        {
            history.record_visit(url, None, index as i64, 1).unwrap();
        }
        assert_eq!(history.list("example", 0, 10).len(), 2);
        assert_eq!(history.list("", 1, 1)[0].url, "https://example.com/x");
        let mut removed = history.remove_site("https://www.example.com/").unwrap();
        removed.sort();
        assert_eq!(removed, ["https://a.example.com/", "https://example.com/x"]);
        assert_eq!(history.list("", 0, 10).len(), 1);
    }

    #[test]
    fn hosts_and_addresses() {
        assert_eq!(host("https://user@Example.com:8080/a"), Some("Example.com"));
        assert_eq!(host("http://[::1]:8080/a"), Some("[::1]"));
        assert_eq!(host("file:///tmp/a"), None);
        assert_eq!(address_without_scheme("https://www.example.com/"), "example.com/");
        assert_eq!(address_without_scheme("file:///tmp/a"), "/tmp/a");
        assert_eq!(address_without_scheme("exa"), "exa");
    }

    #[test]
    fn remove_site_also_clears_engagements() {
        let history = History::in_memory().unwrap();
        history.record_visit("https://sub.example.com/", None, 1, 1).unwrap();
        history.record_visit("https://other.org/", None, 2, 1).unwrap();
        history
            .database
            .execute(
                "INSERT INTO OmniboxEngagements VALUES ('ex', 1, 'k1', 'https://sub.example.com/', 1, 0, 1),
                    ('ot', 1, 'k2', 'https://other.org/', 1, 0, 2);",
                [],
            )
            .unwrap();
        history.remove_site("https://example.com/").unwrap();
        let remaining: i64 = history
            .database
            .query_row("SELECT COUNT(*) FROM OmniboxEngagements;", [], |row| row.get(0))
            .unwrap();
        assert_eq!(remaining, 1);
    }
}
