/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Search engines written as Vimium C search engine rules, one per line:
//!
//! ```text
//! a|A|MainName: https://a.com/?q=%s
//! js\:|JS: javascript:\ $S; Run JavaScript
//! key: https://c.com/$s/space=\s\ space_end
//! # this is a comment
//! ```
//!
//! See https://github.com/gdh1995/vimium-c/wiki/Search-engine-rules. Parsing page URLs back into searches (`re=`)
//! is not supported, so those parts are read and ignored.

/// One search engine: the keywords that choose it, the URL pattern its searches fill in, and its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchEngine {
    pub keywords: Vec<String>,
    pub url: String,
    /// The URL to open for an empty query, from `blank=`.
    pub blank: Option<String>,
    pub name: String,
}

impl SearchEngine {
    /// The URL of a search for `query`: `$s` (or `%s`) is the url-encoded words joined by `+`, `$S` (or `%S`) the
    /// words as typed joined by spaces. `$s{_}` joins with `_`, and `$s{$1/$2}` places words: `$N` is word N, `$-N`
    /// word N from the end, `$+N` the words from N on, and `$0` all of them.
    pub fn search_url(&self, query: &str) -> String {
        let words: Vec<&str> = query.split_whitespace().collect();
        if words.is_empty()
            && let Some(blank) = &self.blank
        {
            return blank.clone();
        }

        let mut out = String::with_capacity(self.url.len() + query.len());
        let mut rest = self.url.as_str();
        let mut has_placeholder = false;
        while let Some(at) = rest.find(['$', '%']) {
            let (sigil_and_after, letter) = (&rest[at + 1..], rest[at + 1..].chars().next());
            let Some(is_encoded) = (match letter {
                Some('s') => Some(true),
                Some('S') => Some(false),
                _ => None,
            }) else {
                out.push_str(&rest[..=at]);
                rest = &rest[at + 1..];
                continue;
            };
            out.push_str(&rest[..at]);
            has_placeholder = true;
            let after = &sigil_and_after[1..];
            let (spec, next) = match after.strip_prefix('{').and_then(|inner| inner.split_once('}')) {
                Some((spec, next)) => (Some(spec), next),
                None => (None, after),
            };
            out.push_str(&fill(&words, is_encoded, spec));
            rest = next;
        }
        out.push_str(rest);
        if !has_placeholder && !words.is_empty() {
            out.push_str(&fill(&words, true, None));
        }
        out
    }

    /// Where the engine's site lives: the blank-query URL, or the scheme and host of its URL.
    pub fn base_url(&self) -> Option<String> {
        if let Some(blank) = &self.blank {
            return Some(blank.clone());
        }
        let (scheme, rest) = self.url.split_once("://")?;
        let authority = rest.split('/').next()?;
        Some(format!("{scheme}://{authority}/"))
    }
}

fn fill(words: &[&str], is_encoded: bool, spec: Option<&str>) -> String {
    let word = |word: &str| if is_encoded { encode(word) } else { word.to_owned() };
    let default_delimiter = if is_encoded { "+" } else { " " };
    let join = |words: &[&str], delimiter: &str| words.iter().map(|w| word(w)).collect::<Vec<_>>().join(delimiter);
    let Some(spec) = spec.filter(|spec| spec.contains('$')) else {
        return join(words, spec.unwrap_or(default_delimiter));
    };

    let mut out = String::new();
    let mut rest = spec;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let sign = after.chars().next().filter(|c| matches!(c, '+' | '-'));
        let digits_from = sign.map_or(0, char::len_utf8);
        let digits_len = after[digits_from..].bytes().take_while(u8::is_ascii_digit).count();
        let Ok(number) = after[digits_from..digits_from + digits_len].parse::<usize>() else {
            out.push('$');
            rest = after;
            continue;
        };
        out.push_str(&match (sign, number) {
            (None, 0) => join(words, default_delimiter),
            (None, n) => words.get(n - 1).map(|w| word(w)).unwrap_or_default(),
            (Some('-'), n) if n > 0 && n <= words.len() => word(words[words.len() - n]),
            (Some('+'), n) => join(words.get(n.saturating_sub(1)..).unwrap_or_default(), default_delimiter),
            _ => String::new(),
        });
        rest = &after[digits_from + digits_len..];
    }
    out.push_str(rest);
    out
}

fn encode(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    for byte in word.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'!' | b'*' | b'\'' | b'(' | b')')
        {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let Some(byte) = text
                .get(index + 1..index + 3)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(byte);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Joins lines that end in a single `\` with the next one; `\\` at the end is a plain backslash.
fn logical_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for line in text.lines() {
        let trailing = line.len() - line.trim_end_matches('\\').len();
        if trailing % 2 == 1 {
            current.push_str(&line[..line.len() - 1]);
            continue;
        }
        current.push_str(&line[..line.len() - trailing / 2]);
        lines.push(std::mem::take(&mut current));
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

/// Splits on spaces, except a space after `\`, which stays in the part as a plain space.
fn parts(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&' ') => {
                chars.next();
                current.push(' ');
            }
            c if c.is_whitespace() => {
                if !current.is_empty() {
                    parts.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

fn parse_keywords(keywords_text: &str) -> Vec<String> {
    let mut unescaped = String::new();
    let mut chars = keywords_text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(escaped @ (':' | '\\')) => unescaped.push(escaped),
                Some(other) => {
                    unescaped.push('\\');
                    unescaped.push(other);
                }
                None => unescaped.push('\\'),
            },
            c => unescaped.push(c),
        }
    }
    unescaped
        .split('|')
        .map(str::trim)
        .filter(|keyword| !keyword.is_empty() && *keyword != "__proto__" && !keyword.contains(char::is_whitespace))
        .map(str::to_owned)
        .collect()
}

fn parse_rhs(keywords: Vec<String>, rest: &str) -> Option<SearchEngine> {
    let mut parts = parts(rest).into_iter();
    let url = parts.next()?;
    if keywords.is_empty() || url == "." {
        return None;
    }
    let remaining: Vec<String> = parts.collect();
    let mut blank = None;
    let mut name_parts = Vec::new();
    for (idx, part) in remaining.iter().enumerate() {
        if name_parts.is_empty() {
            if let Some(value) = part.strip_prefix("blank=") {
                blank = Some(value.to_owned());
                continue;
            }
            if part.contains("re=") {
                continue;
            }
            // In Vimium C, a `re=...` matcher may be preceded by a host/prefix token (e.g. `www.google.com re=/.../i`).
            if remaining.get(idx + 1).is_some_and(|next| next.contains("re=")) {
                continue;
            }
        }
        name_parts.push(part.as_str());
    }
    let name = if name_parts.is_empty() {
        keywords.last()?.clone()
    } else {
        decode(&name_parts.join(" "))
    };
    Some(SearchEngine {
        keywords,
        url,
        blank,
        name,
    })
}

/// Parses a `url.searchengines` map entry using Vimium C syntax for both key aliases (`a|A|Name`)
/// and value rules (`$s`, `$S`, `%s`, `blank=`, `re=`, display name).
pub fn parse_entry(keywords_raw: &str, value: &str) -> Option<SearchEngine> {
    let keywords = parse_keywords(keywords_raw);
    parse_rhs(keywords, value)
}

fn parse_rule(line: &str) -> Option<SearchEngine> {
    let line = line.trim();
    if line.is_empty() || line.starts_with(['#', '"', '!']) {
        return None;
    }

    // The keywords end at the first `:` that no backslash escapes.
    let mut chars = line.char_indices();
    let mut split_at = None;
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => {
                let _ = chars.next();
            }
            ':' => {
                split_at = Some(at);
                break;
            }
            _ => {}
        }
    }
    let at = split_at?;
    let keywords = parse_keywords(&line[..at]);
    parse_rhs(keywords, &line[at + 1..])
}

/// Reads every rule in `text`, in order, skipping comments and lines that are not rules.
pub fn parse_rules(text: &str) -> Vec<SearchEngine> {
    logical_lines(text).iter().filter_map(|line| parse_rule(line)).collect()
}

/// Parses the `:settings` textarea format for `url.searchengines`:
/// `Display Name = url [blank] [(kw1, kw2, ...)]`.
///
/// `blank` is optional, and `(kw1, kw2, ...)` is optional when the display name is `DEFAULT`.
pub fn parse_settings_lines(text: &str) -> Result<Vec<SearchEngine>, String> {
    let mut engines = Vec::new();
    for (idx, raw_line) in text.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, rest) = if let Some(after_quote) = line.strip_prefix('"') {
            let mut end = None;
            let mut escaped = false;
            for (at, ch) in after_quote.char_indices() {
                if escaped {
                    escaped = false;
                    continue;
                }
                if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    end = Some(at);
                    break;
                }
            }
            let Some(quote_end) = end else {
                return Err(format!("line {line_no}: unclosed quote in display name"));
            };
            let name = after_quote[..quote_end].replace("\\\"", "\"").replace("\\\\", "\\");
            let after = after_quote[quote_end + 1..].trim_start();
            let Some(rhs) = after.strip_prefix('=') else {
                return Err(format!("line {line_no}: expected '=' after \"{name}\""));
            };
            (name, rhs.trim())
        } else {
            let Some((lhs, rhs)) = line.split_once('=') else {
                return Err(format!(
                    "line {line_no}: expected 'Display Name = url [blank] (kw1, kw2)'"
                ));
            };
            (lhs.trim().to_owned(), rhs.trim())
        };

        if name.is_empty() {
            return Err(format!("line {line_no}: display name cannot be empty"));
        }

        let (before_parens, keywords) = if rest.ends_with(')')
            && let Some(open) = rest.rfind('(')
        {
            let kw_list: Vec<String> = rest[open + 1..rest.len() - 1]
                .split(',')
                .map(str::trim)
                .filter(|kw| !kw.is_empty())
                .map(str::to_owned)
                .collect();
            (rest[..open].trim(), kw_list)
        } else {
            (rest, Vec::new())
        };

        let mut tokens = before_parens.split_whitespace();
        let Some(url_raw) = tokens.next() else {
            return Err(format!("line {line_no}: missing URL for \"{name}\""));
        };
        let blank = tokens.next().map(str::to_owned);
        if tokens.next().is_some() {
            return Err(format!(
                "line {line_no}: unexpected extra token for \"{name}\" (wrap keywords in parentheses)"
            ));
        }
        let keywords = if keywords.is_empty() {
            if name == "DEFAULT" {
                vec!["DEFAULT".to_owned()]
            } else {
                return Err(format!(
                    "line {line_no}: \"{name}\" requires at least one keyword in parentheses"
                ));
            }
        } else {
            keywords
        };

        engines.push(SearchEngine {
            keywords,
            url: url_raw.replace("{}", "$s"),
            blank,
            name,
        });
    }
    Ok(engines)
}

/// Formats search engines for the `:settings` textarea:
/// `Display Name = url [blank] [(kw1, kw2, ...)]`.
pub fn format_settings_lines(engines: &[SearchEngine]) -> String {
    let mut lines = Vec::with_capacity(engines.len());
    for engine in engines {
        let mut line = format!("{} = {}", engine.name, engine.url);
        if let Some(blank) = &engine.blank
            && !blank.trim().is_empty()
        {
            line.push(' ');
            line.push_str(blank.trim());
        }
        let omit_keywords = engine.name == "DEFAULT" && engine.keywords == ["DEFAULT"];
        if !omit_keywords && !engine.keywords.is_empty() {
            line.push_str(" (");
            line.push_str(&engine.keywords.join(", "));
            line.push(')');
        }
        lines.push(line);
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = "Define search engines to build URLs. Format:
a|A|MainName: https://a.com/?q=%s
js\\:|JS: javascript:\\ $S; Run JavaScript
key: https://c.com/$s/space=\\s\\ space_end
# this is a comment
";

    #[test]
    fn the_vimium_c_example_parses() {
        let engines = parse_rules(EXAMPLE);
        assert_eq!(engines.len(), 3);
        assert_eq!(engines[0].keywords, ["a", "A", "MainName"]);
        assert_eq!(engines[0].name, "MainName");
        assert_eq!(engines[0].search_url("rust lang"), "https://a.com/?q=rust+lang");
        assert_eq!(engines[1].keywords, ["js:", "JS"]);
        assert_eq!(engines[1].url, "javascript: $S;");
        assert_eq!(engines[1].name, "Run JavaScript");
        assert_eq!(engines[1].search_url("alert(1)"), "javascript: alert(1);");
        assert_eq!(engines[2].keywords, ["key"]);
        assert_eq!(engines[2].url, "https://c.com/$s/space=\\s space_end");
        assert_eq!(engines[2].name, "key");
        assert_eq!(engines[2].search_url("a b"), "https://c.com/a+b/space=\\s space_end");
    }

    #[test]
    fn placeholders_join_and_place_words() {
        let engine = |url: &str| SearchEngine {
            keywords: vec!["k".into()],
            url: url.into(),
            blank: None,
            name: "k".into(),
        };
        assert_eq!(engine("x/$s{_}").search_url("a b"), "x/a_b");
        assert_eq!(engine("x/$s{$1/$2}").search_url("a b c"), "x/a/b");
        assert_eq!(engine("x/$s{$1/$+2}").search_url("a b c"), "x/a/b+c");
        assert_eq!(engine("x/$s{$1/$-1}").search_url("a b c"), "x/a/c");
        assert_eq!(engine("x/$s{$1/$0}").search_url("a b"), "x/a/a+b");
        assert_eq!(engine("x/$S").search_url("ü ö"), "x/ü ö");
        assert_eq!(engine("x/%s").search_url("c++ & é"), "x/c%2B%2B+%26+%C3%A9");
        assert_eq!(engine("x?q=").search_url("a b"), "x?q=a+b");
        assert_eq!(engine("x/$5$t").search_url("a"), "x/$5$ta");
    }

    #[test]
    fn options_comments_and_continuations() {
        let engines = parse_rules(
            "! comment\n\" comment\ng|google: https://g.com/?q=$s blank=https://g.com/ \\\n  re=/q=([^&]*)/ My%20Search\n\
             w: . re=/x/\nbad keyword: https://b.com/$s\n__proto__: https://p.com/$s\nend: https://e.com/\\\\\n",
        );
        assert_eq!(engines.len(), 2, "{engines:?}");
        assert_eq!(engines[0].keywords, ["g", "google"]);
        assert_eq!(engines[0].blank.as_deref(), Some("https://g.com/"));
        assert_eq!(engines[0].name, "My Search");
        assert_eq!(engines[0].search_url("  "), "https://g.com/");
        assert_eq!(engines[0].base_url().as_deref(), Some("https://g.com/"));
        assert_eq!(engines[1].url, "https://e.com/\\");
    }

    #[test]
    fn parse_entry_supports_vimium_c_syntax_for_map_entries() {
        let engine = parse_entry(
            "w|Wiki",
            "https://w.example/$s{_} blank=https://w.example/ re=/w\\/([^?]+)/ My%20Wiki",
        )
        .unwrap();
        assert_eq!(engine.keywords, ["w", "Wiki"]);
        assert_eq!(engine.name, "My Wiki");
        assert_eq!(engine.blank.as_deref(), Some("https://w.example/"));
        assert_eq!(engine.search_url("rust lang"), "https://w.example/rust_lang");
        assert_eq!(engine.search_url("   "), "https://w.example/");

        let js = parse_entry("js\\:|JS", "javascript:\\ $S; Run JavaScript").unwrap();
        assert_eq!(js.keywords, ["js:", "JS"]);
        assert_eq!(js.search_url("alert(1)"), "javascript: alert(1);");
    }

    #[test]
    fn full_user_vimium_c_config_parses_cleanly() {
        let config = r#"# Bing
bi|bing: https://www.bing.com/search?q=%s \
  blank=https://www.bing.com/ Bing

# GitHub
gh: https://github.com/search?q=$s \
  blank=https://github.com/ GitHub Repo

# Google
g|google|Google: https://www.google.com/search?q=%s \
  www.google.com re=/^(?:\.[a-z]{2,4})?\/search\b.*?[#&?]q=([^#&]*)/i \
  blank=https://www.google.com/ Google
g.m|gm|g.map|gmap: https://www.google.com/maps?q=%s \
  blank=https://www.google.com/maps Google Maps
g.s|gs|gscholar: https://scholar.google.com/scholar?q=$s \
  scholar.google.com re=/^(?:\.[a-z]{2,4})?\/scholar\b.*?[#&?]q=([^#&]*)/i \
  blank=https://scholar.google.com/ Google Scholar

# YouTube
y|yt: https://www.youtube.com/results?search_query=%s \
  blank=https://www.youtube.com/ YouTube

# Amazon
az|amazon: https://www.amazon.com/s?k=%s \
  blank=https://www.amazon.com/ Amazon

# Wikipedia
w|wiki: https://www.wikipedia.org/w/index.php?search=%s \
  blank=https://www.wikipedia.org Wikipedia

# ArchLinux
a: https://archlinux.org/packages/?q=%s \
  blank=https://archlinux.org/packages Arch Packages
aur: https://aur.archlinux.org/packages?O=0&K=%s \
  blank=https://aur.archlinux.org Arch User Repository

# Python Packages
py: https://pypi.org/search/?q=$s \
  blank=https://pypi.org PyPi

# Brave
b|br: https://search.brave.com/search?q=%s Brave
b.s: chrome://settings/?search=$s \
  blank=chrome://settings Browser Settings
b.h: chrome://history/?search=$s \
  blank=chrome://history Browser History
b.b: chrome://bookmarks/?search=$s \
  blank=chrome://bookmarks Browser Bookmarks
b.d: chrome://downloads/?search=$s \
  blank=chrome://downloads/ Browser Downloads
b.w: chrome://wallet/?search=$s \
  blank=chrome://wallet Browser Wallet
b.r: chrome://rewards/?search=$s \
  blank=chrome://rewards/ Browser Rewards
b.x:  chrome://extensions/?search=$s \
  blank=chrome://extensions Browser eXtensions

# Alternate Search Engines
d|dd|ddg|duckduckgo: https://duckduckgo.com/?q=%s DuckDuckGo
yh|yahoo: https://search.yahoo.com/search?p=%s Yahoo
qw|qwant: https://www.qwant.com/?q=%s Qwant
ec|ecosia: https://www.ecosia.org/search?q=%s Ecosia
ya|yd|yandex: https://yandex.com/search/?text=%s Yandex
"#;
        let engines = parse_rules(config);
        assert_eq!(engines.len(), 24);
        let by_key = |key: &str| engines.iter().find(|e| e.keywords.iter().any(|k| k == key)).unwrap();
        assert_eq!(by_key("bi").name, "Bing");
        assert_eq!(by_key("gh").name, "GitHub Repo");
        assert_eq!(by_key("g").name, "Google");
        assert_eq!(by_key("g").blank.as_deref(), Some("https://www.google.com/"));
        assert_eq!(by_key("gs").name, "Google Scholar");
        assert_eq!(by_key("gs").blank.as_deref(), Some("https://scholar.google.com/"));
        assert_eq!(by_key("b.x").url, "chrome://extensions/?search=$s");
        assert_eq!(by_key("b.x").name, "Browser eXtensions");
        assert_eq!(
            by_key("ddg").search_url("rust lang"),
            "https://duckduckgo.com/?q=rust+lang"
        );
        assert_eq!(by_key("ya").name, "Yandex");
    }

    #[test]
    fn settings_lines_parse_and_format_round_trip() {
        let input = r#"
DEFAULT = https://search.brave.com/search?q=$s
Google = https://www.google.com/search?q=$s https://www.google.com (g, goog)
Wiki = https://en.wikipedia.org/w/index.php?search=$s{_} (w)
"#;
        let parsed = parse_settings_lines(input).unwrap();
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].name, "DEFAULT");
        assert_eq!(parsed[0].keywords, ["DEFAULT"]);
        assert_eq!(parsed[0].blank, None);
        assert_eq!(parsed[1].name, "Google");
        assert_eq!(parsed[1].keywords, ["g", "goog"]);
        assert_eq!(parsed[1].blank.as_deref(), Some("https://www.google.com"));
        assert_eq!(
            parsed[2].search_url("rust lang"),
            "https://en.wikipedia.org/w/index.php?search=rust_lang"
        );
        assert_eq!(
            format_settings_lines(&parsed),
            "DEFAULT = https://search.brave.com/search?q=$s\n\
             Google = https://www.google.com/search?q=$s https://www.google.com (g, goog)\n\
             Wiki = https://en.wikipedia.org/w/index.php?search=$s{_} (w)"
        );
        assert!(parse_settings_lines("NoKw = https://example.com/?q=$s").is_err());
    }
}
