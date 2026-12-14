//! Tiny persistent key-value store: an in-memory map backed by an
//! append-only log of JSON lines (`{"k":..,"v":..}` to set, `{"k":..}` to
//! delete). The log is replayed on open and rewritten (compacted) when dead
//! entries outweigh live ones. Each write is flushed before returning, so a
//! crash loses at most the write in progress; a torn last line is ignored.
//!
//! Meant for small, low-rate state (batch progress), not as a database.

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

/// Compact once the log holds this many more lines than live keys.
const COMPACT_SLACK: usize = 10_000;

#[derive(Serialize, Deserialize)]
struct Line<'a> {
    #[serde(borrow)]
    k: std::borrow::Cow<'a, str>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    v: Option<Value>,
}

struct Inner {
    map: BTreeMap<String, Value>,
    log: BufWriter<File>,
    lines: usize,
}

pub struct Kv {
    path: PathBuf,
    inner: Mutex<Inner>,
}

impl Kv {
    pub fn open(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut map = BTreeMap::new();
        let (mut lines, mut torn) = (0, false);
        if let Ok(f) = File::open(&path) {
            for line in BufReader::new(f).lines() {
                let line = line?;
                // A torn or garbled line (crash mid-write) is skipped.
                let Ok(l) = serde_json::from_str::<Line>(&line) else {
                    torn = true;
                    continue;
                };
                lines += 1;
                match l.v {
                    Some(v) => map.insert(l.k.into_owned(), v),
                    None => map.remove(&*l.k),
                };
            }
        }
        let kv = Self {
            inner: Mutex::new(Inner {
                log: BufWriter::new(open_append(&path)?),
                map,
                lines,
            }),
            path,
        };
        {
            let mut g = kv.inner.lock();
            // Rewrite after a torn line too, so new appends start on a clean line.
            if torn || g.lines > g.map.len() {
                kv.compact(&mut g)?;
            }
        }
        Ok(kv)
    }

    pub fn get(&self, key: &str) -> Option<Value> {
        self.inner.lock().map.get(key).cloned()
    }

    /// Entries whose key starts with `prefix`, in key order.
    pub fn scan(&self, prefix: &str) -> Vec<(String, Value)> {
        self.inner
            .lock()
            .map
            .range(prefix.to_owned()..)
            .take_while(|(k, _)| k.starts_with(prefix))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    pub fn set(&self, key: &str, value: Value) -> io::Result<()> {
        let mut g = self.inner.lock();
        self.append(&mut g, key, Some(&value))?;
        g.map.insert(key.to_owned(), value);
        Ok(())
    }

    pub fn delete(&self, key: &str) -> io::Result<()> {
        let mut g = self.inner.lock();
        if g.map.remove(key).is_some() {
            self.append(&mut g, key, None)?;
        }
        Ok(())
    }

    /// Remove every key starting with `prefix`; one log line per key.
    pub fn delete_prefix(&self, prefix: &str) -> io::Result<()> {
        let mut g = self.inner.lock();
        let keys: Vec<String> = g
            .map
            .range(prefix.to_owned()..)
            .take_while(|(k, _)| k.starts_with(prefix))
            .map(|(k, _)| k.clone())
            .collect();
        for k in keys {
            g.map.remove(&k);
            self.append(&mut g, &k, None)?;
        }
        Ok(())
    }

    fn append(&self, g: &mut Inner, key: &str, v: Option<&Value>) -> io::Result<()> {
        let line = Line {
            k: key.into(),
            v: v.cloned(),
        };
        serde_json::to_writer(&mut g.log, &line)?;
        g.log.write_all(b"\n")?;
        g.log.flush()?;
        g.lines += 1;
        if g.lines > g.map.len() + COMPACT_SLACK {
            self.compact(g)?;
        }
        Ok(())
    }

    /// Rewrite the log with only live keys (tmp file + rename).
    fn compact(&self, g: &mut Inner) -> io::Result<()> {
        let tmp = self.path.with_extension("kv.tmp");
        {
            let mut w = BufWriter::new(create_private(&tmp)?);
            for (k, v) in &g.map {
                serde_json::to_writer(
                    &mut w,
                    &Line {
                        k: k.as_str().into(),
                        v: Some(v.clone()),
                    },
                )?;
                w.write_all(b"\n")?;
            }
            w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        }
        fs::rename(&tmp, &self.path)?;
        g.log = BufWriter::new(open_append(&self.path)?);
        g.lines = g.map.len();
        Ok(())
    }
}

/// The store holds batch recipients and message text: owner-only, always.
/// The mode is set at creation, so the file is never readable by others.
fn private_opts(o: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(o, 0o600);
    o
}

fn open_append(path: &Path) -> io::Result<File> {
    let mut o = OpenOptions::new();
    private_opts(o.create(true).append(true)).open(path)?;
    let f = o.open(path)?;
    // A file created by an older build may be wider than 0600: tighten it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(f)
}

fn create_private(path: &Path) -> io::Result<File> {
    let mut o = OpenOptions::new();
    private_opts(o.write(true).create(true).truncate(true)).open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tmp() -> PathBuf {
        std::env::temp_dir().join(format!("merlin-kv-{}/t.kv", uuid::Uuid::new_v4().simple()))
    }

    #[test]
    fn set_get_delete_survive_reopen() {
        let p = tmp();
        let kv = Kv::open(&p).unwrap();
        kv.set("a/1", json!(1)).unwrap();
        kv.set("a/2", json!({"x": "y"})).unwrap();
        kv.set("b", json!(true)).unwrap();
        kv.set("a/1", json!(10)).unwrap();
        kv.delete("b").unwrap();
        drop(kv);

        let kv = Kv::open(&p).unwrap();
        assert_eq!(kv.get("a/1"), Some(json!(10)));
        assert_eq!(kv.get("b"), None);
        let keys: Vec<_> = kv.scan("a/").into_iter().map(|(k, _)| k).collect();
        assert_eq!(keys, ["a/1", "a/2"]);
        // Reopen compacted the log down to the live keys.
        assert_eq!(fs::read_to_string(&p).unwrap().lines().count(), 2);

        kv.delete_prefix("a/").unwrap();
        drop(kv);
        assert!(Kv::open(&p).unwrap().scan("").is_empty());
    }

    #[test]
    fn torn_last_line_is_ignored() {
        let p = tmp();
        let kv = Kv::open(&p).unwrap();
        kv.set("k", json!("v")).unwrap();
        drop(kv);
        let mut f = OpenOptions::new().append(true).open(&p).unwrap();
        f.write_all(br#"{"k":"half","v":"#).unwrap();
        drop(f);
        let kv = Kv::open(&p).unwrap();
        assert_eq!(kv.get("k"), Some(json!("v")));
        assert_eq!(kv.get("half"), None);
        kv.set("after", json!(1)).unwrap();
        drop(kv);
        assert_eq!(Kv::open(&p).unwrap().get("after"), Some(json!(1)));
    }
}
