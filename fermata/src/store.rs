//! fermata's own data directory: the one place that knows its layout.
//!
//! Under the root (`$FERMATA_DATA_DIR`, default `<data dir>/fermata`): `deliveries/`, `turns/`,
//! `prompts/`, `snapshots/`, `names.json` (session descriptions), `state-offsets.json` (how far
//! the state directory's event logs have been acted on) and the locks. Sessions themselves are
//! baton's state directory (`state`); fermata keeps no session records.
use crate::util::expand_tilde;
use anyhow::{Context, Result};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub type Record = Map<String, Value>;

#[derive(Debug, Clone)]
pub struct Store {
    pub root: PathBuf,
}

pub fn data_dir() -> PathBuf {
    if let Ok(d) = std::env::var("FERMATA_DATA_DIR") {
        return PathBuf::from(d);
    }
    dirs::data_dir()
        .map(|d| d.join("fermata"))
        .unwrap_or_else(|| expand_tilde("~/.local/share/fermata"))
}

/// Ids name files, so only accept what agents and fermata mint: letters, digits, `-` and `_`.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Parse the first JSON object in `txt`, ignoring trailing bytes a torn write left behind.
pub fn parse_record(txt: &str) -> Option<Record> {
    match serde_json::Deserializer::from_str(txt)
        .into_iter::<Value>()
        .next()?
    {
        Ok(Value::Object(m)) => Some(m),
        _ => None,
    }
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, false)
}

fn write_atomic(path: &Path, body: &str) -> Result<()> {
    let dir = path.parent().context("path has no parent")?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(
        ".{}.tmp{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("x"),
        std::process::id()
    ));
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

impl Store {
    pub fn new(root: PathBuf) -> Self {
        Store { root }
    }

    pub fn open() -> Self {
        Self::new(data_dir())
    }

    fn lock_file(&self, name: &str) -> Result<std::fs::File> {
        std::fs::create_dir_all(&self.root)?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.root.join(name))?;
        lock.lock()?;
        Ok(lock)
    }

    /// Serialises read-modify-write across fermata processes. The lock is a separate file
    /// because files are replaced by rename, which would orphan a lock held on them.
    pub fn locked<T>(&self, f: impl FnOnce() -> T) -> Result<T> {
        let _lock = self.lock_file(".lock")?;
        Ok(f())
    }

    /// Held while typing into a pane, by every fermata on this data directory. Separate from
    /// `locked`, which may already be held.
    pub fn typing(&self) -> Result<std::fs::File> {
        self.lock_file("typing.lock")
    }

    /// Held while acting on new state-directory events, so two fermatas never both do.
    pub fn acting(&self) -> Result<std::fs::File> {
        self.lock_file(".state-effects.lock")
    }

    fn read_map(&self, name: &str) -> BTreeMap<String, Value> {
        std::fs::read_to_string(self.root.join(name))
            .ok()
            .and_then(|t| parse_record(&t))
            .map(|m| m.into_iter().collect())
            .unwrap_or_default()
    }

    fn write_map(&self, name: &str, m: &BTreeMap<String, Value>) -> Result<()> {
        write_atomic(
            &self.root.join(name),
            &(serde_json::to_string_pretty(m)? + "\n"),
        )
    }

    /// Every session's description (session id → text).
    pub fn names(&self) -> BTreeMap<String, String> {
        self.read_map("names.json")
            .into_iter()
            .filter_map(|(k, v)| Some((k, v.as_str()?.to_string())))
            .collect()
    }

    /// Set (or, with an empty text, clear) a session's description.
    pub fn set_name(&self, id: &str, text: &str) -> Result<()> {
        anyhow::ensure!(valid_id(id), "bad session id {id:?}");
        self.locked(|| {
            let mut m = self.read_map("names.json");
            match text.trim() {
                "" => m.remove(id),
                t => m.insert(id.into(), t.into()),
            };
            self.write_map("names.json", &m)
        })?
    }

    /// How far each event log has been acted on (log path → byte offset).
    pub fn offsets(&self) -> BTreeMap<String, u64> {
        self.read_map("state-offsets.json")
            .into_iter()
            .filter_map(|(k, v)| Some((k, v.as_u64()?)))
            .collect()
    }

    /// Whether offsets were ever saved: before that, nothing has been acted on.
    pub fn has_offsets(&self) -> bool {
        self.root.join("state-offsets.json").exists()
    }

    pub fn set_offsets(&self, m: &BTreeMap<String, u64>) -> Result<()> {
        let v = m
            .iter()
            .map(|(k, o)| (k.clone(), Value::from(*o)))
            .collect();
        self.write_map("state-offsets.json", &v)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A scratch store removed on drop.
    pub struct Scratch(pub PathBuf, pub Store);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub fn scratch(name: &str) -> Scratch {
        let d = std::env::temp_dir().join(format!("fermata-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let s = Store::new(d.join("root"));
        Scratch(d, s)
    }

    #[test]
    fn torn_and_bad() {
        assert!(parse_record(r#"{"a":1}tail"#).is_some());
        assert!(parse_record("[1]").is_none());
        for bad in ["", "../x", ".x", "a/b"] {
            assert!(!valid_id(bad), "{bad}");
        }
        assert!(valid_id("sess_1-a") && valid_id("9a1c-0"));
    }

    #[test]
    fn names_and_offsets() {
        let t = scratch("names");
        t.1.set_name("a-1", " Build ").unwrap();
        assert_eq!(t.1.names()["a-1"], "Build");
        t.1.set_name("a-1", "").unwrap();
        assert!(t.1.names().is_empty());
        assert!(t.1.set_name("../x", "y").is_err());
        let mut m = BTreeMap::new();
        m.insert("/x.jsonl".to_string(), 12u64);
        t.1.set_offsets(&m).unwrap();
        assert_eq!(t.1.offsets(), m);
    }
}
