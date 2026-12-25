/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The search engine of the settings, as LibWebView/SearchEngine.cpp and Settings.cpp describe it.

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Engine {
    pub name: String,
    pub query_url: String,
    pub suggestions_url: Option<String>,
}

const BUILTIN_ENGINES: [(&str, &str, Option<&str>); 11] = [
    (
        "Bing",
        "https://www.bing.com/search?q=%s",
        Some("https://www.bing.com/osjson.aspx?query=%s"),
    ),
    (
        "Brave",
        "https://search.brave.com/search?q=%s",
        Some("https://search.brave.com/api/suggest?q=%s"),
    ),
    (
        "DuckDuckGo",
        "https://duckduckgo.com/?q=%s",
        Some("https://duckduckgo.com/ac/?q=%s&type=list"),
    ),
    (
        "Ecosia",
        "https://ecosia.org/search?q=%s",
        Some("https://ac.ecosia.org/autocomplete?q=%s&type=list"),
    ),
    (
        "Google",
        "https://www.google.com/search?q=%s",
        Some("https://www.google.com/complete/search?client=chrome&q=%s"),
    ),
    (
        "Kagi",
        "https://kagi.com/search?q=%s",
        Some("https://kagisuggest.com/api/autosuggest?q=%s"),
    ),
    ("Mojeek", "https://www.mojeek.com/search?q=%s", None),
    (
        "Qwant",
        "https://www.qwant.com/?q=%s&t=web",
        Some("https://api.qwant.com/api/suggest/?client=opensearch&q=%s"),
    ),
    (
        "Startpage",
        "https://startpage.com/search?q=%s",
        Some("https://www.startpage.com/osuggestions?q=%s"),
    ),
    (
        "Yahoo",
        "https://search.yahoo.com/search?p=%s",
        Some("https://search.yahoo.com/sugg/gossip/gossip-us-ura/?output=fxjson&command=%s"),
    ),
    (
        "Yandex",
        "https://yandex.com/search/?text=%s",
        Some("https://suggest.yandex.com/suggest-ff.cgi?part=%s&uil=en&v=3"),
    ),
];

/// Settings::SearchEngineSettings
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct SearchSettings {
    pub engine: Option<Engine>,
    pub suggestions: bool,
}

impl SearchSettings {
    /// The "searchEngine" object of the settings JSON that the Hub sends.
    pub(super) fn from_settings_json(json: &str) -> Self {
        let Some(search) = serde_json::from_str::<Value>(json)
            .ok()
            .and_then(|settings| settings.get("searchEngine").cloned())
        else {
            return Self::default();
        };
        let name = search.get("engine").and_then(Value::as_str);
        let custom = search
            .get("custom")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|engine| {
                let text = |key| engine.get(key).and_then(Value::as_str).map(str::to_owned);
                Some(Engine {
                    name: text("name")?,
                    query_url: text("url").filter(|url| url.contains("%s"))?,
                    suggestions_url: text("suggestionsUrl").filter(|url| url.contains("%s")),
                })
            });
        let engine = name.and_then(|name| {
            BUILTIN_ENGINES
                .iter()
                .map(|&(name, query_url, suggestions_url)| Engine {
                    name: name.to_owned(),
                    query_url: query_url.to_owned(),
                    suggestions_url: suggestions_url.map(str::to_owned),
                })
                .chain(custom)
                .find(|engine| engine.name == name)
        });
        Self {
            engine,
            suggestions: search.get("suggestions").and_then(Value::as_bool).unwrap_or(false),
        }
    }

    /// What a search goes to, which without a search engine in the settings is DuckDuckGo, as it was before the
    /// settings were read.
    pub(super) fn search_url(&self, query: &str) -> String {
        let template = self
            .engine
            .as_ref()
            .map_or("https://duckduckgo.com/?q=%s", |engine| &engine.query_url);
        template.replace("%s", &percent_encode_component(query.trim()))
    }

    pub(super) fn engine_name(&self) -> &str {
        self.engine.as_ref().map_or("DuckDuckGo", |engine| &engine.name)
    }

    /// The engine to ask for suggestions, if the settings allow it.
    pub(super) fn suggestions_engine(&self) -> Option<&Engine> {
        self.engine
            .as_ref()
            .filter(|engine| self.suggestions && engine.suggestions_url.is_some())
    }
}

/// URL::percent_encode() with the component percent-encode set.
pub(super) fn percent_encode_component(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"!'()*-._~".contains(&byte) {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// The suggestions of an OpenSearch response: the query, then an array of suggestions.
pub(super) fn parse_suggestions(body: &[u8]) -> Vec<String> {
    let Ok(Value::Array(response)) = serde_json::from_slice::<Value>(body) else {
        return Vec::new();
    };
    response
        .get(1)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|suggestion| suggestion.as_str().map(str::to_owned))
        .collect()
}

/// single_label_hostname() for ASCII: a word that could be the name of a host on the local network.
/// shortcut: non-ASCII words are not checked, use IDNA once the omnibox handles internationalized hosts.
pub(super) fn is_single_label_host(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with('-')
        && !text.ends_with('-')
        && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        && !text.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_search_engine_of_the_settings() {
        let settings = SearchSettings::from_settings_json(
            r#"{"searchEngine":{"engine":"Mine","suggestions":true,
                "custom":[{"name":"Mine","url":"https://mine.example/?q=%s","suggestionsUrl":"https://mine.example/s?q=%s"}]}}"#,
        );
        assert_eq!(settings.engine_name(), "Mine");
        assert_eq!(settings.search_url(" a b&c "), "https://mine.example/?q=a%20b%26c");
        assert!(settings.suggestions_engine().is_some());

        let settings = SearchSettings::from_settings_json(r#"{"searchEngine":{"engine":"Mojeek","suggestions":true}}"#);
        assert_eq!(settings.engine_name(), "Mojeek");
        assert!(settings.suggestions_engine().is_none());

        let settings = SearchSettings::from_settings_json(r#"{"searchEngine":{"engine":null}}"#);
        assert_eq!(settings, SearchSettings::default());
        assert_eq!(settings.search_url("é"), "https://duckduckgo.com/?q=%C3%A9");
    }

    #[test]
    fn parses_opensearch_suggestions() {
        assert_eq!(
            parse_suggestions(br#"["lady",["ladybird","ladybug"]]"#),
            ["ladybird", "ladybug"]
        );
        assert!(parse_suggestions(b"{}").is_empty());
        assert!(parse_suggestions(b"not json").is_empty());
    }

    #[test]
    fn single_label_hosts() {
        assert!(is_single_label_host("intranet"));
        assert!(is_single_label_host("my-nas2"));
        assert!(!is_single_label_host("88"));
        assert!(!is_single_label_host("two words"));
        assert!(!is_single_label_host("example.com"));
        assert!(!is_single_label_host("-x"));
    }
}
