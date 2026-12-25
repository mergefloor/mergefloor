//! The database of an account, and the count of its rows.

use std::sync::Arc;

use mergefloor_core::{
    Millis,
    span::{DAY, MINUTE},
    store::{SCHEMA, Store, Write},
};
use mergefloor_github::{Engine, GitHub, Pace, now};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use worker::SqlStorageValue;

use super::{AccountData, Answer, OWNER, ok};
use crate::problem::Result;

/// All customers share 100,000 written rows and 5 million read rows for each day. One account can use this many.
const DAILY_WRITES: usize = 15_000;
const DAILY_READS: usize = 500_000;
const ROWS: &str = "rows";
/// The count of the day is a row too, so it waits for this many new rows, or for this time.
const COUNT_ROWS: usize = 50;
pub(super) const COUNT: Millis = 10 * MINUTE;

/// The rows that this account used on one day.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub(super) struct Rows {
    day: Millis,
    read: usize,
    written: usize,
    pub(super) at: Millis,
}

/// The rows that are not in the count of the day yet.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Uncounted {
    day: Millis,
    read: usize,
    written: usize,
}

impl AccountData {
    /// The uncounted rows of today. The limit starts again each day, so older ones have no use.
    fn uncounted(&self, now: Millis) -> Uncounted {
        let day = now / DAY;
        Some(self.uncounted.get()).filter(|rows| rows.day == day).unwrap_or(Uncounted { day, ..Uncounted::default() })
    }

    fn execute<T: for<'a> Deserialize<'a>>(&self, sql: &str, values: Vec<SqlStorageValue>) -> Result<Vec<T>> {
        let cursor = self.state.storage().sql().exec(sql, values)?;
        let rows = cursor.to_array()?;
        let old = self.uncounted(now());
        self.uncounted.set(Uncounted {
            read: old.read + cursor.rows_read(),
            written: old.written + cursor.rows_written(),
            ..old
        });
        Ok(rows)
    }

    /// The engine with all data in memory.
    pub(super) fn engine(&self) -> Result<Arc<Engine>> {
        #[derive(Deserialize)]
        struct Doc {
            key: String,
            body: String,
        }
        #[derive(Deserialize)]
        struct Block {
            body: String,
        }
        if let Some(engine) = &*self.engine.borrow() {
            return Ok(engine.clone());
        }
        self.execute::<Value>(SCHEMA, Vec::new())?;
        let docs: Vec<Doc> = self.execute("SELECT key, body FROM docs", Vec::new())?;
        let blocks: Vec<Block> = self.execute("SELECT body FROM blocks", Vec::new())?;
        let docs = docs.into_iter().map(|doc| (doc.key, doc.body));
        let store = Store::load(docs, blocks.into_iter().map(|block| block.body))?;
        let engine = Arc::new(Engine::new(GitHub::default(), store, Pace::WORKER));
        *self.engine.borrow_mut() = Some(engine.clone());
        Ok(engine)
    }

    pub(super) fn write(&self, writes: Vec<Write>) -> Result<()> {
        for write in writes {
            let (sql, values): (_, Vec<SqlStorageValue>) = match write {
                Write::PutDoc { key, body } => {
                    ("INSERT OR REPLACE INTO docs VALUES (?, ?)", vec![key.into(), body.into()])
                }
                Write::DeleteDoc { key } => ("DELETE FROM docs WHERE key = ?", vec![key.into()]),
                Write::PutBlock { repo, block, body } => (
                    "INSERT OR REPLACE INTO blocks VALUES (?, ?, ?)",
                    vec![repo.into(), i64::from(block).into(), body.into()],
                ),
                Write::DeleteBlocks { repo } => ("DELETE FROM blocks WHERE repo = ?", vec![repo.into()]),
            };
            self.execute::<Value>(sql, values)?;
        }
        Ok(())
    }

    /// Saves all changes, and counts the rows. Does nothing when a removal replaced this engine.
    pub(super) fn save(&self, engine: &Arc<Engine>) -> Result<()> {
        if !self.engine.borrow().as_ref().is_some_and(|current| Arc::ptr_eq(current, engine)) {
            return Ok(());
        }
        let writes = engine.store().take_writes();
        self.write(writes)?;
        let now = now();
        let Uncounted { read, written, .. } = self.uncounted(now);
        // An object without an account, for example after a removal, stores nothing.
        if (read, written) == (0, 0) || !engine.store().docs.has(OWNER) {
            return Ok(());
        }
        let old = rows_of(engine, now);
        if written < COUNT_ROWS && now - old.at < COUNT {
            return Ok(());
        }
        // The write of the count is one more row.
        let rows = Rows { read: old.read + read, written: old.written + written + 1, at: now, ..old };
        let writes = {
            let mut store = engine.store();
            store.docs.set(ROWS, &rows);
            store.take_writes()
        };
        self.write(writes)?;
        self.uncounted.take();
        Ok(())
    }

    pub(super) fn rows(&self, engine: &Arc<Engine>) -> Result<Answer> {
        #[derive(Deserialize)]
        struct Count {
            stored: usize,
        }
        self.save(engine)?;
        let uncounted = self.uncounted.get();
        let sql = "SELECT (SELECT count(*) FROM docs) + (SELECT count(*) FROM blocks) AS stored";
        let count: Vec<Count> = self.execute(sql, Vec::new())?;
        self.uncounted.set(uncounted);
        let (read, written) = self.used_today(engine, now());
        ok(&json!({
            "stored": count.first().map(|count| count.stored),
            "read": read,
            "written": written,
        }))
    }

    /// The read and written rows of today, with the ones that are not counted yet.
    fn used_today(&self, engine: &Engine, now: Millis) -> (usize, usize) {
        let (counted, uncounted) = (rows_of(engine, now), self.uncounted(now));
        (counted.read + uncounted.read, counted.written + uncounted.written)
    }

    pub(super) fn is_over_limit(&self, engine: &Engine, now: Millis) -> bool {
        let (read, written) = self.used_today(engine, now);
        written >= DAILY_WRITES || read >= DAILY_READS
    }
}

pub(super) fn rows_of(engine: &Engine, now: Millis) -> Rows {
    let day = now / DAY;
    let rows: Option<Rows> = engine.store().docs.get(ROWS);
    rows.filter(|rows| rows.day == day).unwrap_or(Rows { day, ..Rows::default() })
}
