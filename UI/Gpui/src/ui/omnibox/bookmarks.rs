/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The bookmarks of the profile, in Bookmarks.json as UI/Qt/BookmarkStore.cpp writes it. The items stay JSON, so that
//! what this UI does not edit, such as favicons, goes back to the file as it was.

use std::io::Read;
use std::path::PathBuf;

use serde_json::{Value, json};

const VERSION: u64 = 2;

/// A bookmark, or a folder that bookmarks can go in, with the titles of the folders above it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Item {
    pub id: String,
    pub title: String,
    /// None for a folder.
    pub url: Option<String>,
    pub path: String,
}

pub(super) struct Bookmarks {
    path: PathBuf,
    items: Vec<Value>,
    read_only: bool,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

/// generate_random_uuid() of AK: version 4, variant 1.
fn random_uuid() -> String {
    let mut bytes = [0u8; 16];
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut random| random.read_exact(&mut bytes))
        .is_err()
    {
        // Unique enough for an ID that only has to differ from the other bookmarks.
        bytes[..16].copy_from_slice(&(now_ms() as u128 ^ (std::process::id() as u128) << 64).to_le_bytes());
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

fn is_type(item: &Value, kind: &str) -> bool {
    item.get("type").and_then(Value::as_str) == Some(kind)
}

fn collect(items: &[Value], path: &str, into: &mut Vec<Item>) {
    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_str) else {
            continue;
        };
        let title = item.get("title").and_then(Value::as_str).unwrap_or_default().to_owned();
        if is_type(item, "bookmark") {
            if let Some(url) = item.get("url").and_then(Value::as_str) {
                into.push(Item {
                    id: id.to_owned(),
                    title,
                    url: Some(url.to_owned()),
                    path: path.to_owned(),
                });
            }
        } else if is_type(item, "folder") {
            let inner = if path.is_empty() {
                title.clone()
            } else {
                format!("{path} / {title}")
            };
            into.push(Item {
                id: id.to_owned(),
                title,
                url: None,
                path: path.to_owned(),
            });
            if let Some(children) = item.get("children").and_then(Value::as_array) {
                collect(children, &inner, into);
            }
        }
    }
}

fn children_of<'a>(items: &'a mut Vec<Value>, folder: Option<&str>) -> Option<&'a mut Vec<Value>> {
    let Some(folder) = folder else {
        return Some(items);
    };
    for item in items {
        if !is_type(item, "folder") {
            continue;
        }
        let is_folder = item.get("id").and_then(Value::as_str) == Some(folder);
        let Some(children) = item.get_mut("children").and_then(Value::as_array_mut) else {
            continue;
        };
        if is_folder {
            return Some(children);
        }
        if let Some(found) = children_of(children, Some(folder)) {
            return Some(found);
        }
    }
    None
}

fn remove_ids(items: &mut Vec<Value>, ids: &[String]) {
    items.retain(|item| {
        !item
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| ids.iter().any(|other| other == id))
    });
    for item in items {
        if let Some(children) = item.get_mut("children").and_then(Value::as_array_mut) {
            remove_ids(children, ids);
        }
    }
}

impl Bookmarks {
    /// A file that fails to parse leaves the bookmarks empty and refuses to overwrite the file on disk.
    pub(super) fn open(path: PathBuf) -> Self {
        let (items, read_only) = if !path.exists() {
            (Vec::new(), false)
        } else {
            match std::fs::read(&path) {
                Ok(bytes) => match serde_json::from_slice::<Value>(&bytes)
                    .ok()
                    .and_then(|root| root.get("items")?.as_array().cloned())
                {
                    Some(items) => (items, false),
                    None => {
                        eprintln!("Unable to read the bookmarks in {}", path.display());
                        (Vec::new(), true)
                    }
                },
                Err(error) => {
                    eprintln!("Unable to read the bookmarks in {}: {error}", path.display());
                    (Vec::new(), true)
                }
            }
        };
        Self { path, items, read_only }
    }

    pub(super) fn items(&self) -> Vec<Item> {
        let mut items = Vec::new();
        collect(&self.items, "", &mut items);
        items
    }

    /// The items as about:bookmarks loads them.
    pub(super) fn json(&self) -> Value {
        Value::Array(self.items.clone())
    }

    pub(super) fn find(&self, url: &str) -> Option<Item> {
        self.items().into_iter().find(|item| item.url.as_deref() == Some(url))
    }

    pub(super) fn add(&mut self, url: &str, title: &str, folder: Option<&str>) {
        let now = now_ms();
        let mut bookmark =
            json!({ "id": random_uuid(), "dateAdded": now, "lastModified": now, "type": "bookmark", "url": url });
        if !title.is_empty() {
            bookmark["title"] = json!(title);
        }
        match children_of(&mut self.items, folder) {
            Some(children) => children.push(bookmark),
            None => self.items.push(bookmark),
        }
        self.save();
    }

    /// Changes the title of the bookmark and moves it to the end of the folder.
    pub(super) fn update(&mut self, id: &str, title: &str, folder: Option<&str>) {
        let Some(mut bookmark) = self.take(id) else {
            return;
        };
        bookmark["title"] = json!(title);
        bookmark["lastModified"] = json!(now_ms());
        match children_of(&mut self.items, folder) {
            Some(children) => children.push(bookmark),
            None => self.items.push(bookmark),
        }
        self.save();
    }

    fn take(&mut self, id: &str) -> Option<Value> {
        fn take_from(items: &mut Vec<Value>, id: &str) -> Option<Value> {
            if let Some(index) = items
                .iter()
                .position(|item| item.get("id").and_then(Value::as_str) == Some(id))
            {
                return Some(items.remove(index));
            }
            items
                .iter_mut()
                .find_map(|item| take_from(item.get_mut("children")?.as_array_mut()?, id))
        }
        take_from(&mut self.items, id)
    }

    pub(super) fn remove(&mut self, ids: &[String]) {
        remove_ids(&mut self.items, ids);
        self.save();
    }

    /// Replaces the file whole, so that a crash leaves either the old bookmarks or the new ones.
    fn save(&self) {
        if self.read_only {
            eprintln!("Refusing to overwrite unreadable bookmarks in {}", self.path.display());
            return;
        }
        let root = json!({ "version": VERSION, "items": self.items });
        let temporary = self.path.with_extension("json.tmp");
        let result = serde_json::to_vec_pretty(&root)
            .map_err(std::io::Error::other)
            .and_then(|bytes| std::fs::write(&temporary, bytes))
            .and_then(|()| std::fs::rename(&temporary, &self.path));
        if let Err(error) = result {
            eprintln!("Unable to save the bookmarks in {}: {error}", self.path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(name: &str, contents: Option<&str>) -> Bookmarks {
        let directory = std::env::temp_dir().join(format!("fret-bookmarks-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("Bookmarks.json");
        let _ = std::fs::remove_file(&path);
        if let Some(contents) = contents {
            std::fs::write(&path, contents).unwrap();
        }
        Bookmarks::open(path)
    }

    const QT_FILE: &str = r#"{"version":2,"items":[
        {"id":"a","dateAdded":1,"lastModified":1,"type":"bookmark","url":"https://ladybird.org/","title":"Ladybird",
         "faviconHash":"abc"},
        {"id":"f","dateAdded":1,"lastModified":1,"type":"folder","title":"Work","children":[
            {"id":"b","dateAdded":1,"lastModified":1,"type":"bookmark","url":"https://example.com/"}]}]}"#;

    #[test]
    fn reads_the_file_of_the_qt_ui() {
        let bookmarks = store("read", Some(QT_FILE));
        let items = bookmarks.items();
        assert_eq!(items.len(), 3);
        assert_eq!(items[1].url, None);
        assert_eq!((items[2].path.as_str(), items[2].title.as_str()), ("Work", ""));
        assert_eq!(bookmarks.find("https://example.com/").unwrap().id, "b");
    }

    #[test]
    fn edits_keep_what_they_do_not_change() {
        let mut bookmarks = store("edit", Some(QT_FILE));
        bookmarks.add("https://new.example/", "New", Some("f"));
        bookmarks.update("a", "Renamed", Some("f"));
        bookmarks.remove(&["b".to_owned()]);
        let reopened = Bookmarks::open(bookmarks.path.clone());
        let saved: Value = serde_json::from_slice(&std::fs::read(&bookmarks.path).unwrap()).unwrap();
        assert_eq!(saved["version"], 2);
        let children = saved["items"][0]["children"].as_array().unwrap();
        assert_eq!(children.len(), 2);
        assert_eq!(children[0]["title"], "New");
        assert_eq!(children[1]["faviconHash"], "abc");
        assert_eq!(children[1]["title"], "Renamed");
        let id = children[0]["id"].as_str().unwrap();
        assert_eq!((id.len(), &id[14..15]), (36, "4"));
        assert_eq!(reopened.items().len(), 3);
    }

    #[test]
    fn a_missing_file_starts_empty() {
        let mut bookmarks = store("missing", None);
        assert!(bookmarks.items().is_empty());
        bookmarks.add("https://example.com/", "", None);
        assert_eq!(Bookmarks::open(bookmarks.path.clone()).items().len(), 1);
    }

    #[test]
    fn a_corrupt_file_is_not_overwritten() {
        let mut bookmarks = store("corrupt", Some("{not valid json"));
        bookmarks.add("https://example.com/", "Example", None);
        assert_eq!(std::fs::read_to_string(&bookmarks.path).unwrap(), "{not valid json");
    }
}
