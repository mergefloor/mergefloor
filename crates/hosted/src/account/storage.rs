//! The database of an account, and the count of its rows.

use std::sync::Arc;

use mergefloor_core::{
    Millis,
    span::DAY,
    store::{SCHEMA, Store, Write},
};
use mergefloor_github::{Engine, GitHub, Pace, now};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use worker::{SqlStorageValue, console_error};

use super::{AccountData, Answer, OWNER, SCHEDULE, Schedule, ok};
use crate::problem::Result;

/// All customers share 100,000 written rows and 5 million read rows for each day. One account can use this many.
const DAILY_WRITES: usize = 15_000;
const DAILY_READS: usize = 750_000;

/// The rows that this account used on one day.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub(super) struct Rows {
    day: Millis,
    read: usize,
    written: usize,
}

fn report_unreadable(key: &str, reason: &serde_json::Error) {
    let reason = reason.to_string();
    console_error!("{}", json!({ "event": "saved_value_not_readable", "key": key, "reason": reason }));
}

impl AccountData {
    fn execute<T: for<'a> Deserialize<'a>>(&self, sql: &str, values: Vec<SqlStorageValue>) -> Result<Vec<T>> {
        let cursor = self.state.storage().sql().exec(sql, values)?;
        let rows = cursor.to_array()?;
        let (read, written) = self.uncounted.get();
        self.uncounted.set((read + cursor.rows_read(), written + cursor.rows_written()));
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
        let store = Store::load(docs, blocks.into_iter().map(|block| block.body), report_unreadable)?;
        let engine = Arc::new(Engine::new(GitHub::default(), store, Pace::WORKER));
        *self.engine.borrow_mut() = Some(engine.clone());
        Ok(engine)
    }

    /// The schedule, without a load of all data. None when the object has no account.
    pub(super) fn saved_schedule(&self) -> Result<Option<Schedule>> {
        #[derive(Deserialize)]
        struct Doc {
            body: String,
        }
        if let Some(engine) = &*self.engine.borrow() {
            let store = engine.store();
            return Ok(store.docs.has(OWNER).then(|| store.docs.get(SCHEDULE).unwrap_or_default()));
        }
        self.execute::<Value>(SCHEMA, Vec::new())?;
        let read = |key: &str| self.execute::<Doc>("SELECT body FROM docs WHERE key = ?", vec![key.into()]);
        if read(OWNER)?.is_empty() {
            return Ok(None);
        }
        let schedule = read(SCHEDULE)?.pop().and_then(|doc| {
            serde_json::from_str(&doc.body).inspect_err(|reason| report_unreadable(SCHEDULE, reason)).ok()
        });
        Ok(Some(schedule.unwrap_or_default()))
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

    /// Saves all changes, and counts the rows.
    pub(super) fn save(&self, engine: &Arc<Engine>) -> Result<()> {
        self.save_data(engine)?;
        if self.uncounted.get() == (0, 0) { Ok(()) } else { self.save_count(engine) }
    }

    /// Saves all changes. Does nothing when a removal replaced this engine.
    pub(super) fn save_data(&self, engine: &Arc<Engine>) -> Result<()> {
        if !self.engine.borrow().as_ref().is_some_and(|current| Arc::ptr_eq(current, engine)) {
            return Ok(());
        }
        let writes = engine.store().take_writes();
        self.write(writes)
    }

    /// Adds the new rows to the count of the day, and saves it with the schedule.
    /// An object without an account, for example after a removal, stores nothing.
    pub(super) fn save_count(&self, engine: &Arc<Engine>) -> Result<()> {
        if !engine.store().docs.has(OWNER) {
            return Ok(());
        }
        let (read, written) = self.used_today(engine, now());
        engine.store().docs.change(SCHEDULE, |schedule: &mut Schedule| {
            // The write of the count is one more row.
            schedule.rows = Rows { day: now() / DAY, read, written: written + 1 };
        });
        self.save_data(engine)?;
        self.uncounted.take();
        Ok(())
    }

    pub(super) fn rows(&self, engine: &Arc<Engine>) -> Result<Answer> {
        #[derive(Deserialize)]
        struct Count {
            stored: usize,
        }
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
        let schedule: Schedule = engine.store().docs.get(SCHEDULE).unwrap_or_default();
        let counted = if schedule.rows.day == now / DAY { schedule.rows } else { Rows::default() };
        let (read, written) = self.uncounted.get();
        (counted.read + read, counted.written + written)
    }

    pub(super) fn is_over_limit(&self, engine: &Engine, now: Millis) -> bool {
        let (read, written) = self.used_today(engine, now);
        written >= DAILY_WRITES || read >= DAILY_READS
    }
}
