//! Small values with a name. Each one is a row.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Serialize, de::DeserializeOwned};

use super::Write;

#[derive(Debug, Default)]
pub struct Docs {
    bodies: BTreeMap<String, String>,
    changed: BTreeSet<String>,
}

impl Docs {
    pub(super) fn new(rows: impl IntoIterator<Item = (String, String)>) -> Self {
        Self { bodies: rows.into_iter().collect(), changed: BTreeSet::new() }
    }

    /// None when the value is missing, or when it has the format of an old version.
    #[must_use]
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        serde_json::from_str(self.bodies.get(key)?).ok()
    }

    #[must_use]
    pub fn has(&self, key: &str) -> bool {
        self.bodies.contains_key(key)
    }

    /// Saves a value. An equal value makes no write.
    ///
    /// # Panics
    ///
    /// When the value cannot be JSON. The types of this app always can.
    pub fn set(&mut self, key: &str, value: &impl Serialize) {
        let body = serde_json::to_string(value).expect("the value is valid JSON");
        if self.bodies.get(key) != Some(&body) {
            self.bodies.insert(key.into(), body);
            self.changed.insert(key.into());
        }
    }

    /// Changes a part of a value. A missing value starts with its default.
    pub fn change<T: DeserializeOwned + Serialize + Default>(&mut self, key: &str, change: impl FnOnce(&mut T)) {
        let mut value = self.get(key).unwrap_or_default();
        change(&mut value);
        self.set(key, &value);
    }

    pub fn remove(&mut self, key: &str) {
        if self.bodies.remove(key).is_some() {
            self.changed.insert(key.into());
        }
    }

    /// The ends of all keys that start with `prefix`.
    pub fn keys(&self, prefix: &str) -> impl Iterator<Item = &str> {
        self.bodies.keys().filter_map(move |key| key.strip_prefix(prefix))
    }

    pub(super) fn mark_changed(&mut self, key: String) {
        self.changed.insert(key);
    }

    pub(super) fn take_writes(&mut self) -> Vec<Write> {
        let changed = std::mem::take(&mut self.changed);
        changed
            .into_iter()
            .map(|key| match self.bodies.get(&key) {
                Some(body) => Write::PutDoc { body: body.clone(), key },
                None => Write::DeleteDoc { key },
            })
            .collect()
    }
}
