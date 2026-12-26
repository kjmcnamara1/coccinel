/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tests for the qutebrowser-format `quickmarks` and `bookmarks/urls` files.

use std::fs;

use super::*;
use crate::config::test_support::TempDir;

fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect()
}

#[test]
fn quickmarks_missing_file_loads_empty_without_creating_it() {
    let temp = TempDir::new("qm-missing");
    let path = temp.path().join("quickmarks");
    let marks = Quickmarks::load(&path).unwrap();
    assert!(marks.is_empty());
    assert_eq!(marks.len(), 0);
    assert_eq!(marks.path(), path.as_path());
    assert!(!path.exists());
}

#[test]
fn quickmarks_parse_name_url_lines_with_spaces_in_names() {
    let temp = TempDir::new("qm-parse");
    let path = temp.path().join("quickmarks");
    fs::write(&path, "gh https://github.com\nmy news site https://news.test/\n").unwrap();
    let marks = Quickmarks::load(&path).unwrap();
    assert_eq!(marks.len(), 2);
    assert_eq!(marks.get("gh"), Some("https://github.com"));
    assert_eq!(marks.get("my news site"), Some("https://news.test/"));
    assert_eq!(marks.get("missing"), None);
}

#[test]
fn quickmarks_skip_blank_and_url_only_lines() {
    let temp = TempDir::new("qm-bad");
    let path = temp.path().join("quickmarks");
    fs::write(&path, "\n   \nonlyoneword\ngood https://good.test\n").unwrap();
    let marks = Quickmarks::load(&path).unwrap();
    assert_eq!(marks.list(), pairs(&[("good", "https://good.test")]));
}

#[test]
fn quickmarks_tolerate_crlf_and_surrounding_whitespace() {
    let temp = TempDir::new("qm-crlf");
    let path = temp.path().join("quickmarks");
    fs::write(&path, "  a   https://a.test  \r\nb\thttps://b.test\r\n").unwrap();
    let marks = Quickmarks::load(&path).unwrap();
    assert_eq!(marks.get("a"), Some("https://a.test"));
    assert_eq!(marks.get("b"), Some("https://b.test"));
}

#[test]
fn quickmarks_add_persists_and_reloads() {
    let temp = TempDir::new("qm-add");
    let path = temp.path().join("sub").join("quickmarks");
    let mut marks = Quickmarks::load(&path).unwrap();
    marks.add(" gh ", " https://github.com ").unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "gh https://github.com\n");
    let reloaded = Quickmarks::load(&path).unwrap();
    assert_eq!(reloaded.get("gh"), Some("https://github.com"));
}

#[test]
fn quickmarks_add_with_existing_name_replaces_url() {
    let temp = TempDir::new("qm-dup");
    let path = temp.path().join("quickmarks");
    let mut marks = Quickmarks::load(&path).unwrap();
    marks.add("gh", "https://old.test").unwrap();
    marks.add("gh", "https://new.test").unwrap();
    assert_eq!(marks.len(), 1);
    assert_eq!(Quickmarks::load(&path).unwrap().get("gh"), Some("https://new.test"));
}

#[test]
fn quickmarks_add_rejects_empty_fields_and_newlines() {
    let temp = TempDir::new("qm-reject");
    let path = temp.path().join("quickmarks");
    let mut marks = Quickmarks::load(&path).unwrap();
    assert!(marks.add("", "https://a.test").is_err());
    assert!(marks.add("   ", "https://a.test").is_err());
    assert!(marks.add("a", "").is_err());
    assert!(marks.add("a\nb", "https://a.test").is_err());
    assert!(marks.add("a", "https://a.test\nevil x").is_err());
    assert!(marks.is_empty());
    assert!(!path.exists());
}

#[test]
fn quickmarks_delete_reports_whether_a_mark_was_removed() {
    let temp = TempDir::new("qm-del");
    let path = temp.path().join("quickmarks");
    let mut marks = Quickmarks::load(&path).unwrap();
    marks.add("a", "https://a.test").unwrap();
    marks.add("b", "https://b.test").unwrap();
    assert!(marks.delete("a").unwrap());
    assert!(!marks.delete("a").unwrap());
    assert!(!marks.delete("never").unwrap());
    assert_eq!(
        Quickmarks::load(&path).unwrap().list(),
        pairs(&[("b", "https://b.test")])
    );
}

#[test]
fn quickmarks_replace_keeps_previous_file_as_prev() {
    let temp = TempDir::new("qm-replace");
    let path = temp.path().join("quickmarks");
    let mut marks = Quickmarks::load(&path).unwrap();
    marks.add("old", "https://old.test").unwrap();
    marks
        .replace(pairs(&[
            ("new", "https://new.test"),
            ("", "https://skip.test"),
            ("x", " "),
        ]))
        .unwrap();
    assert_eq!(marks.list(), pairs(&[("new", "https://new.test")]));
    assert_eq!(marks.backup_path(), temp.path().join("quickmarks.prev"));
    assert_eq!(
        fs::read_to_string(marks.backup_path()).unwrap(),
        "old https://old.test\n"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "new https://new.test\n");
}

#[test]
fn quickmarks_replace_without_existing_file_writes_no_backup() {
    let temp = TempDir::new("qm-replace-new");
    let path = temp.path().join("quickmarks");
    let mut marks = Quickmarks::load(&path).unwrap();
    marks.replace(pairs(&[("a", "https://a.test")])).unwrap();
    assert!(!marks.backup_path().exists());
    assert!(path.exists());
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
