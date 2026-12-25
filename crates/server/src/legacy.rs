//! Reads the tables of the versions before 0.11, which had one row for each pull request.
//! The old tables stay in the file, so the old version can still start.

use std::collections::HashMap;

use mergefloor_core::{
    Millis,
    pull_request::{IssueLink, PullRequest, TrackedPullRequest},
    quota::{QuotaSample, Quotas},
    repos::{Area, TrackedRepo},
    span::DAY,
    store::{Entry, Progress, Repo, Store},
};
use rusqlite::{Connection, OptionalExtension, Result, Row};
use tracing::info;

type Key = (String, u32);

/// A text such as `ready`, as the type that has this name in JSON.
fn parse<T: serde::de::DeserializeOwned>(text: &str) -> Option<T> {
    serde_json::from_value(text.into()).ok()
}

fn list<T>(connection: &Connection, sql: &str, read: impl FnMut(&Row) -> Result<T>) -> Result<Vec<T>> {
    connection.prepare(sql)?.query_map([], read)?.collect()
}

fn group<T>(rows: Vec<(Key, T)>) -> HashMap<Key, Vec<T>> {
    let mut groups: HashMap<Key, Vec<T>> = HashMap::new();
    for (key, value) in rows {
        groups.entry(key).or_default().push(value);
    }
    groups
}

/// The data of the old tables. None when there are none, or when this version already has data.
pub fn read(connection: &Connection) -> Result<Option<Store>> {
    let sql = "SELECT 1 FROM pragma_table_info('prs') WHERE name = 'issuesAt' AND NOT EXISTS (SELECT 1 FROM docs)";
    if connection.query_row(sql, [], |_| Ok(())).optional()?.is_none() {
        return Ok(None);
    }
    let mut store = Store::import(repos(connection)?, entries(connection)?);
    let chosen: Vec<String> = list(connection, "SELECT name FROM repos WHERE auto = 0 ORDER BY name", |r| r.get(0))?;
    let patterns: Vec<String> = list(connection, "SELECT pattern FROM patterns ORDER BY pattern", |r| r.get(0))?;
    store.docs.set("chosen", &chosen);
    store.docs.set("patterns", &patterns);
    let areas = list(connection, "SELECT name, patterns, slot FROM areas ORDER BY slot", |row| {
        Ok(Area { name: row.get(0)?, patterns: row.get(1)?, slot: row.get::<_, u32>(2)? as usize })
    })?;
    store.set_areas("", &areas);
    for (day, samples) in quota_samples(connection)? {
        store.docs.set(&format!("quotas:{day}"), &samples);
    }
    info!("Took over the data of an older version");
    Ok(Some(store))
}

fn quota_samples(connection: &Connection) -> Result<HashMap<Millis, Vec<QuotaSample>>> {
    let rows: Vec<(Millis, String, String)> =
        list(connection, "SELECT at, graphql, rest FROM quotas ORDER BY at", |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
    let mut days: HashMap<_, Vec<_>> = HashMap::new();
    for (at, graphql, rest) in rows {
        if let (Ok(graphql), Ok(rest)) = (serde_json::from_str(&graphql), serde_json::from_str(&rest)) {
            days.entry(at / DAY).or_default().push(QuotaSample { at, quotas: Quotas { graphql, rest } });
        }
    }
    Ok(days)
}

fn repos(connection: &Connection) -> Result<Vec<Repo>> {
    list(connection, "SELECT name, watermark, syncedAt, error, topics FROM repos", |row| {
        let topics: String = row.get(4)?;
        let tracked = TrackedRepo {
            name: row.get(0)?,
            watermark: row.get(1)?,
            synced_at: row.get(2)?,
            error: row.get(3)?,
            topics: serde_json::from_str(&topics).unwrap_or_default(),
        };
        Ok(Repo { tracked, is_dirty: false, progress: Progress::default(), failed_at: None })
    })
}

fn entries(connection: &Connection) -> Result<Vec<Entry>> {
    let key = |row: &Row| -> Result<Key> { Ok((row.get(0)?, row.get(1)?)) };
    let activity = list(connection, "SELECT repo, number, at FROM activity ORDER BY at", |r| Ok((key(r)?, r.get(2)?)))?;
    let issues = "SELECT i.repo, i.pr, i.url, i.number, i.title, i.createdAt, p.mergedAt FROM issues i
        JOIN prs p ON p.repo = i.repo AND p.number = i.pr WHERE p.mergedAt IS NOT NULL";
    let issues = list(connection, issues, |row| {
        let link = IssueLink {
            repo: row.get(0)?,
            pr: row.get(1)?,
            url: row.get(2)?,
            number: row.get(3)?,
            title: row.get(4)?,
            created_at: row.get(5)?,
            merged_at: row.get(6)?,
        };
        Ok((key(row)?, link))
    })?;
    let (mut activity, mut issues) = (group::<Millis>(activity), group(issues));
    list(connection, "SELECT * FROM prs", |row| {
        let pr = pull_request(row)?;
        let key = (pr.repo.clone(), pr.number);
        Ok(Entry {
            issues: issues.remove(&key).unwrap_or_default(),
            tracked: TrackedPullRequest { pr, activity: activity.remove(&key).unwrap_or_default() },
            issues_at: row.get("issuesAt")?,
            timeline_at: row.get("timelineAt")?,
        })
    })
}

fn pull_request(row: &Row) -> Result<PullRequest> {
    Ok(PullRequest {
        repo: row.get("repo")?,
        number: row.get("number")?,
        title: row.get("title")?,
        url: row.get("url")?,
        author: row.get("author")?,
        is_draft: row.get("isDraft")?,
        review_decision: row.get("reviewDecision")?,
        created_at: row.get("createdAt")?,
        updated_at: row.get("updatedAt")?,
        merged_at: row.get("mergedAt")?,
        closed_at: row.get("closedAt")?,
        ci: row.get("ci")?,
        mergeable: row.get("mergeable")?,
        inspected_at: row.get("inspectedAt")?,
        station: row.get::<_, Option<String>>("station")?.and_then(|text| parse(&text)),
        station_since: row.get("stationSince")?,
    })
}

#[cfg(test)]
mod tests {
    use mergefloor_core::{pull_request::Station, store::SCHEMA};

    use super::*;

    /// The tables and one pull request of version 0.10.
    const OLD: &str = "
        CREATE TABLE repos (name TEXT PRIMARY KEY COLLATE NOCASE, watermark INTEGER, syncedAt INTEGER, error TEXT,
            auto INTEGER NOT NULL DEFAULT 0, topics TEXT NOT NULL DEFAULT '[]') STRICT;
        CREATE TABLE patterns (pattern TEXT PRIMARY KEY COLLATE NOCASE) STRICT;
        CREATE TABLE areas (name TEXT PRIMARY KEY COLLATE NOCASE, patterns TEXT NOT NULL, slot INTEGER NOT NULL UNIQUE) STRICT;
        CREATE TABLE quotas (at INTEGER PRIMARY KEY, graphql TEXT NOT NULL, rest TEXT NOT NULL) STRICT;
        CREATE TABLE issues (repo TEXT NOT NULL, pr INTEGER NOT NULL, url TEXT NOT NULL, number INTEGER NOT NULL,
            title TEXT NOT NULL, createdAt INTEGER NOT NULL, PRIMARY KEY (repo, pr, url)) STRICT;
        CREATE TABLE activity (repo TEXT NOT NULL, number INTEGER NOT NULL, at INTEGER NOT NULL,
            PRIMARY KEY (repo, number, at)) STRICT, WITHOUT ROWID;
        CREATE TABLE prs (repo TEXT NOT NULL, number INTEGER NOT NULL, title TEXT NOT NULL, url TEXT NOT NULL,
            author TEXT NOT NULL, isDraft INTEGER NOT NULL, reviewDecision TEXT, createdAt INTEGER NOT NULL,
            updatedAt INTEGER NOT NULL, mergedAt INTEGER, closedAt INTEGER, ci TEXT, mergeable TEXT, inspectedAt INTEGER,
            station TEXT, stationSince INTEGER, timelineAt INTEGER, issuesAt INTEGER, PRIMARY KEY (repo, number)) STRICT;
        INSERT INTO repos VALUES ('a/chosen', 5, 6, NULL, 0, '[]'), ('a/web', 7, 8, NULL, 1, '[\"focus-x\"]');
        INSERT INTO patterns VALUES ('a/w*');
        INSERT INTO areas VALUES ('Site', 'a/web', 3);
        INSERT INTO quotas VALUES (9, '{\"limit\":1,\"remaining\":1,\"resetAt\":1}', '{\"limit\":2,\"remaining\":2,\"resetAt\":2}');
        INSERT INTO issues VALUES ('a/web', 1, 'i/1', 4, 'Bug', 1);
        INSERT INTO activity VALUES ('a/web', 1, 2), ('a/web', 1, 3);
        INSERT INTO prs VALUES ('a/web', 1, 't', 'u', 'x', 0, NULL, 1, 3, 3, 3, NULL, NULL, NULL, NULL, NULL, 9, 9),
            ('a/web', 2, 't', 'u', 'x', 0, NULL, 1, 3, NULL, NULL, 'FAILURE', 'MERGEABLE', 4, 'ciFailed', 4, 9, NULL);";

    #[test]
    fn takes_over_all_data_once() {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch(SCHEMA).unwrap();
        assert!(read(&connection).unwrap().is_none(), "a new database has nothing to take over");
        connection.execute_batch(OLD).unwrap();

        let store = read(&connection).unwrap().unwrap();
        let data = store.read(0, |_| true);
        assert_eq!((data.repos.len(), data.prs.len(), data.issue_links.len()), (2, 2, 1));
        assert_eq!((data.repos[1].watermark, data.repos[1].topics[0].as_str()), (Some(7), "focus-x"));
        assert_eq!((data.prs[0].activity.as_slice(), data.prs[0].pr.station), ([2, 3].as_slice(), None));
        assert_eq!(data.prs[1].pr.station, Some(Station::CiFailed));
        assert_eq!(store.areas("")[0].slot, 3);
        assert_eq!(store.docs.get::<Vec<String>>("chosen").unwrap(), ["a/chosen"]);
        assert_eq!(store.docs.get::<Vec<String>>("patterns").unwrap(), ["a/w*"]);
        assert_eq!(store.quota_samples(0, 10).len(), 1);

        connection.execute("INSERT INTO docs VALUES ('repos', '[]')", []).unwrap();
        assert!(read(&connection).unwrap().is_none(), "the new data wins after the first start");
    }
}
