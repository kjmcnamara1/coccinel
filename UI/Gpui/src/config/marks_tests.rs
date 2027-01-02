/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tests for the `bookmarks/urls` file.

use std::fs;

use super::*;
use crate::config::test_support::TempDir;

fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect()
}

#[test]
fn bookmarks_missing_file_loads_empty() {
    let temp = TempDir::new("bm-missing");
    let path = temp.path().join("bookmarks").join("urls");
    let bookmarks = PlainBookmarks::load(&path).unwrap();
    assert!(bookmarks.is_empty());
    assert_eq!(bookmarks.path(), path.as_path());
    assert!(!path.exists());
}

#[test]
fn bookmarks_parse_url_title_lines_in_file_order() {
    let temp = TempDir::new("bm-parse");
    let path = temp.path().join("urls");
    fs::write(
        &path,
        "https://z.test Zed site\nhttps://a.test\n\nhttps://m.test   Multi  word  \n",
    )
    .unwrap();
    let bookmarks = PlainBookmarks::load(&path).unwrap();
    assert_eq!(
        bookmarks.list(),
        pairs(&[
            ("https://z.test", "Zed site"),
            ("https://a.test", ""),
            ("https://m.test", "Multi  word"),
        ])
    );
    assert!(bookmarks.contains("https://a.test"));
    assert!(!bookmarks.contains("https://b.test"));
    assert_eq!(bookmarks.get("https://z.test"), Some("Zed site"));
    assert_eq!(bookmarks.get("https://b.test"), None);
}

#[test]
fn bookmarks_duplicate_urls_in_file_collapse_to_one_entry() {
    let temp = TempDir::new("bm-dupfile");
    let path = temp.path().join("urls");
    fs::write(&path, "https://a.test First\nhttps://b.test B\nhttps://a.test Second\n").unwrap();
    let bookmarks = PlainBookmarks::load(&path).unwrap();
    assert_eq!(bookmarks.len(), 2);
    assert_eq!(bookmarks.list()[0].0, "https://a.test");
}

#[test]
fn bookmarks_add_appends_and_persists_without_trailing_space_for_empty_title() {
    let temp = TempDir::new("bm-add");
    let path = temp.path().join("bookmarks").join("urls");
    let mut bookmarks = PlainBookmarks::load(&path).unwrap();
    bookmarks.add("https://b.test", "Bee").unwrap();
    bookmarks.add(" https://a.test ", "  ").unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "https://b.test Bee\nhttps://a.test\n"
    );
    let reloaded = PlainBookmarks::load(&path).unwrap();
    assert_eq!(
        reloaded.list(),
        pairs(&[("https://b.test", "Bee"), ("https://a.test", "")])
    );
}

#[test]
fn bookmarks_add_duplicate_url_does_not_add_second_entry() {
    let temp = TempDir::new("bm-dup");
    let path = temp.path().join("urls");
    let mut bookmarks = PlainBookmarks::load(&path).unwrap();
    bookmarks.add("https://a.test", "A").unwrap();
    bookmarks.add("https://a.test", "A").unwrap();
    assert_eq!(bookmarks.len(), 1);
    assert_eq!(PlainBookmarks::load(&path).unwrap().len(), 1);
}

#[test]
fn bookmarks_add_rejects_empty_url_and_newlines() {
    let temp = TempDir::new("bm-reject");
    let path = temp.path().join("urls");
    let mut bookmarks = PlainBookmarks::load(&path).unwrap();
    assert!(bookmarks.add("", "title").is_err());
    assert!(bookmarks.add("  ", "title").is_err());
    assert!(bookmarks.add("https://a.test", "line\nbreak").is_err());
    assert!(bookmarks.is_empty());
    assert!(!path.exists());
}

#[test]
fn bookmarks_delete_reports_whether_a_bookmark_was_removed() {
    let temp = TempDir::new("bm-del");
    let path = temp.path().join("urls");
    let mut bookmarks = PlainBookmarks::load(&path).unwrap();
    bookmarks.add("https://a.test", "A").unwrap();
    bookmarks.add("https://b.test", "B").unwrap();
    assert!(bookmarks.delete("https://a.test").unwrap());
    assert!(!bookmarks.delete("https://a.test").unwrap());
    assert_eq!(
        PlainBookmarks::load(&path).unwrap().list(),
        pairs(&[("https://b.test", "B")])
    );
}

#[test]
fn bookmarks_replace_keeps_order_drops_empty_urls_and_backs_up() {
    let temp = TempDir::new("bm-replace");
    let path = temp.path().join("bookmarks").join("urls");
    let mut bookmarks = PlainBookmarks::load(&path).unwrap();
    bookmarks.add("https://old.test", "Old").unwrap();
    bookmarks
        .replace(pairs(&[("https://z.test", "Z"), ("", "skip"), ("https://a.test", "")]))
        .unwrap();
    assert_eq!(
        bookmarks.list(),
        pairs(&[("https://z.test", "Z"), ("https://a.test", "")])
    );
    assert_eq!(bookmarks.backup_path(), temp.path().join("bookmarks").join("urls.prev"));
    assert_eq!(
        fs::read_to_string(bookmarks.backup_path()).unwrap(),
        "https://old.test Old\n"
    );
}
