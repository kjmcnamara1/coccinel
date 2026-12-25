/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Web::HTML::PreparedNavigationDescriptor, field by field as LibWebCommon encodes it. The UI only needs its URL and
//! its id, which loads it in a view, but has to decode all of it to get to the fields of the message that follow it.
//! Enums without an underlying type go as an `int`, so as an `i32`.

#![expect(dead_code, reason = "fields are decoded to get to the ones after them")]

use libipc_rust::wire::{ByteString, Decode, Utf16String};

use crate::hub::codecs::view_state::{Host, Origin, Url};

#[derive(Decode)]
pub struct Navigation {
    pub url: Url,
    document_resource: DocumentResource,
    history_handling: u8,
    navigation_api_state: Option<Vec<u8>>,
    referrer_policy: i32,
    user_involvement: i32,
    pub navigation_id: Utf16String,
    initial_insertion: u8,
    csp_navigation_type: i32,
    source_snapshot_params: SourceSnapshot,
    initiator_origin_snapshot: Origin,
    initiator_base_url_snapshot: Url,
    source_page_id: Option<u64>,
}

/// Web::HTML::DocumentResource
#[derive(Decode)]
enum DocumentResource {
    Empty,
    Text(Utf16String),
    Post {
        request_body: Option<Vec<u8>>,
        request_content_type: i32,
        request_content_type_directives: Vec<PostDirective>,
    },
}

#[derive(Decode)]
struct PostDirective {
    kind: ByteString,
    value: ByteString,
}

/// Web::HTML::NavigationSourceSnapshot
#[derive(Decode)]
struct SourceSnapshot {
    has_transient_activation: bool,
    sandboxing_flags: u32,
    allows_downloading: bool,
    fetch_client: Option<SettingsObject>,
    source_policy_container: PolicyContainer,
    browsing_context_group_has_multiple_contexts: bool,
    browsing_context_group_has_remote_contexts: bool,
}

/// Web::HTML::SerializedEnvironmentSettingsObject
#[derive(Decode)]
struct SettingsObject {
    id: ByteString,
    creation_url: Url,
    top_level_creation_url: Option<Url>,
    top_level_origin: Option<Origin>,
    api_base_url: Url,
    origin: Origin,
    has_cross_site_ancestor: bool,
    is_part_of_the_browser: bool,
    policy_container: PolicyContainer,
    cross_origin_isolated_capability: u8,
    prohibits_mixed_security_contexts: u8,
    agent_cluster_id: Option<u64>,
    agent_cluster_cross_origin_isolation_mode: u8,
    time_origin: f64,
    global: Global,
}

/// Web::HTML::SerializedGlobal
#[derive(Decode)]
#[expect(
    clippy::large_enum_variant,
    reason = "it is decoded to get past it, and dropped at once"
)]
enum Global {
    Window {
        url: Url,
        fallback_base_url: Url,
        site_for_cookies: Origin,
        is_secure_context: bool,
        policy_container: PolicyContainer,
        navigable_is_top_level: bool,
    },
    Worker {
        site_for_cookies: Origin,
        is_secure_context: bool,
        policy_container: PolicyContainer,
        is_supported_animation_frame_provider: bool,
    },
}

/// Web::HTML::SerializedPolicyContainer
#[derive(Decode)]
struct PolicyContainer {
    csp_list: Vec<ContentSecurityPolicy>,
    embedder_policy: EmbedderPolicy,
    referrer_policy: i32,
    force_load_at_top: bool,
    insecure_requests_policy: u8,
    upgrade_insecure_navigations_set: Vec<HostAndPort>,
}

/// Web::ContentSecurityPolicy::SerializedPolicy
#[derive(Decode)]
struct ContentSecurityPolicy {
    directives: Vec<Directive>,
    disposition: u8,
    source: i32,
    self_origin: Origin,
    pre_parsed_policy_string: ByteString,
}

#[derive(Decode)]
struct Directive {
    name: Utf16String,
    value: Vec<Utf16String>,
}

#[derive(Decode)]
struct EmbedderPolicy {
    value: u8,
    reporting_endpoint: Utf16String,
    report_only_value: u8,
    report_only_reporting_endpoint: Utf16String,
}

#[derive(Decode)]
struct HostAndPort {
    host: Host,
    port: Option<u16>,
}

#[cfg(test)]
mod tests {
    use libipc_rust::wire::{Decoder, Encoder};

    use super::*;

    fn string(text: &str) -> Vec<u8> {
        [&(text.len() as u32).to_ne_bytes()[..], text.as_bytes()].concat()
    }

    fn utf16(text: &str) -> Vec<u8> {
        let mut encoder = Encoder::new();
        encoder.encode(&Utf16String::from(text)).unwrap();
        encoder.finish().0
    }

    fn url(text: &str) -> Vec<u8> {
        [string(text), vec![0]].concat()
    }

    /// A tuple origin of https://example.com.
    fn origin() -> Vec<u8> {
        [&[0, 1][..], &string("https"), &[2], &string("example.com"), &[0, 0]].concat()
    }

    /// A policy container with one policy of one directive, and one host to upgrade.
    fn policy_container() -> Vec<u8> {
        [
            &1u32.to_ne_bytes()[..],
            &1u32.to_ne_bytes(),
            &utf16("script-src"),
            &1u32.to_ne_bytes(),
            &utf16("'self'"),
            &[1],
            &0i32.to_ne_bytes(),
            &origin(),
            &string("script-src 'self'"),
            &[0],
            &utf16(""),
            &[0],
            &utf16(""),
            &7i32.to_ne_bytes(),
            &[0, 0],
            &1u32.to_ne_bytes(),
            &[2],
            &string("example.com"),
            &[1],
            &443u16.to_ne_bytes(),
        ]
        .concat()
    }

    #[test]
    fn navigation_decodes_up_to_what_follows_it() {
        let fetch_client = [
            &[1][..],
            &string("6c1c2d4e-0000-4000-8000-000000000000"),
            &url("https://example.com/"),
            &[1],
            &url("https://example.com/"),
            &[0],
            &url("https://example.com/"),
            &origin(),
            &[0, 0],
            &policy_container(),
            &[0, 1, 1],
            &5u64.to_ne_bytes(),
            &[0],
            &1.5f64.to_ne_bytes(),
            &[0],
            &url("https://example.com/"),
            &url("https://example.com/"),
            &origin(),
            &[1],
            &policy_container(),
            &[1],
        ]
        .concat();
        let bytes = [
            &url("https://example.com/next")[..],
            &[2, 1], // A POST resource with a body.
            &3u32.to_ne_bytes(),
            &[1, 2, 3],
            &0i32.to_ne_bytes(),
            &1u32.to_ne_bytes(),
            &string("charset"),
            &string("utf-8"),
            &[0],
            &[1], // The state of the Navigation API.
            &2u32.to_ne_bytes(),
            &[9, 9],
            &7i32.to_ne_bytes(),
            &1i32.to_ne_bytes(),
            &utf16("navigation-1"),
            &[1],
            &1i32.to_ne_bytes(),
            &[1],
            &0u32.to_ne_bytes(),
            &[1],
            &fetch_client,
            &policy_container(),
            &[0, 0],
            &origin(),
            &url("https://example.com/"),
            &[1],
            &9u64.to_ne_bytes(),
            &[0xaa, 0xbb], // What follows it in the message.
        ]
        .concat();
        let mut decoder = Decoder::new(&bytes, []);
        let navigation: Navigation = decoder.decode().unwrap();
        assert_eq!(navigation.url.serialization.0, b"https://example.com/next");
        assert_eq!(navigation.navigation_id.to_string_lossy(), "navigation-1");
        assert_eq!(navigation.source_page_id, Some(9));
        assert_eq!(
            [decoder.decode::<u8>().unwrap(), decoder.decode().unwrap()],
            [0xaa, 0xbb]
        );
    }
}
