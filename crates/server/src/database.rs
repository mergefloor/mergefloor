//! The SQLite file of the server.

use std::path::{Path, PathBuf};

use mergefloor_core::store::{SCHEMA, Store, Write};
use rusqlite::{Connection, params};
use tracing::error;

use crate::legacy;

#[derive(Debug)]
pub struct Database(Connection);

/// The default file. Before version 0.10.0 the app was named repo-pace, and its file sits in the old folder.
/// The app uses that file until someone moves it.
pub fn default_path(home: &Path) -> PathBuf {
    let current = home.join(".local/share/mergefloor/mergefloor.db");
    let old = home.join(".local/share/repo-pace/repo-pace.db");
    if !current.exists() && old.exists() { old } else { current }
}

/// Makes the folder. Only this user can read it, because it holds data of private repos.
fn make_folder(path: &Path) -> std::io::Result<()> {
    let Some(folder) = path.parent().filter(|folder| !folder.exists()) else { return Ok(()) };
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(folder)
}

fn report_unreadable(key: &str, reason: &serde_json::Error) {
    error!(event = "saved_value_not_readable", key, %reason);
}

impl Database {
    /// Opens the file, and reads all data. The first start after version 0.10 takes over the old tables.
    pub fn open(path: &Path) -> anyhow::Result<(Self, Store)> {
        make_folder(path)?;
        let connection = Connection::open(path)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.execute_batch(SCHEMA)?;
        let mut database = Self(connection);
        if let Some(mut store) = legacy::read(&database.0)? {
            database.save(&store.take_writes())?;
            return Ok((database, store));
        }
        let store = database.load()?;
        Ok((database, store))
    }

    /// A database that is gone when the server stops.
    pub fn in_memory() -> anyhow::Result<Self> {
        let connection = Connection::open_in_memory()?;
        connection.execute_batch(SCHEMA)?;
        Ok(Self(connection))
    }

    fn load(&self) -> anyhow::Result<Store> {
        let mut docs = self.0.prepare("SELECT key, body FROM docs")?;
        let docs: Vec<_> = docs.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<Result<_, _>>()?;
        let mut blocks = self.0.prepare("SELECT body FROM blocks")?;
        let blocks: Vec<String> = blocks.query_map([], |row| row.get(0))?.collect::<Result<_, _>>()?;
        Ok(Store::load(docs, blocks, report_unreadable)?)
    }

    /// Saves all writes, or none of them.
    pub fn save(&mut self, writes: &[Write]) -> rusqlite::Result<()> {
        if writes.is_empty() {
            return Ok(());
        }
        let transaction = self.0.transaction()?;
        for write in writes {
            match write {
                Write::PutDoc { key, body } => {
                    transaction.prepare_cached("INSERT OR REPLACE INTO docs VALUES (?, ?)")?.execute([key, body])?
                }
                Write::DeleteDoc { key } => transaction.execute("DELETE FROM docs WHERE key = ?", [key])?,
                Write::PutBlock { repo, block, body } => transaction
                    .prepare_cached("INSERT OR REPLACE INTO blocks VALUES (?, ?, ?)")?
                    .execute(params![repo, block, body])?,
                Write::DeleteBlocks { repo } => transaction.execute("DELETE FROM blocks WHERE repo = ?", [repo])?,
            };
        }
        transaction.commit()
    }
}
