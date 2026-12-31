/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! A client of the DevTools server of the engine, which speaks the Firefox remote debugging protocol. Each packet is
//! its length in bytes, a colon and a JSON object; requests name the actor that they are `to`, and answers and events
//! name the actor that they are `from`.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use serde_json::{Value, json};

pub struct Client {
    stream: TcpStream,
}

impl Client {
    /// Connects to the server on this machine, and reads its packets on a thread of their own.
    pub fn connect(port: u16) -> std::io::Result<(Self, UnboundedReceiver<Value>)> {
        let stream = TcpStream::connect(("127.0.0.1", port))?;
        let reader = stream.try_clone()?;
        let (packets, receiver) = unbounded();
        std::thread::Builder::new()
            .name("devtools".to_owned())
            .spawn(move || read_packets(reader, packets))?;
        Ok((Self { stream }, receiver))
    }

    pub fn send(&self, to: &str, kind: &str, mut fields: Value) {
        if !fields.is_object() {
            fields = Value::Object(Default::default());
        }
        fields["to"] = to.into();
        fields["type"] = kind.into();
        let _ = (&self.stream).write_all(&encode_packet(&fields));
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

fn read_packets(mut stream: TcpStream, packets: UnboundedSender<Value>) {
    let mut buffer = Vec::new();
    let mut chunk = vec![0; 64 * 1024];
    loop {
        loop {
            match split_packet(&buffer) {
                Ok(Some((packet, length))) => {
                    buffer.drain(..length);
                    if packets.unbounded_send(packet).is_err() {
                        return;
                    }
                }
                Ok(None) => break,
                Err(()) => return,
            }
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(count) => buffer.extend_from_slice(&chunk[..count]),
        }
    }
}

pub fn encode_packet(packet: &Value) -> Vec<u8> {
    let body = packet.to_string();
    format!("{}:{body}", body.len()).into_bytes()
}

/// The first whole packet in `buffer` and how many bytes it takes, or an error when the stream makes no sense. A packet
/// that is not JSON comes out as null.
pub fn split_packet(buffer: &[u8]) -> Result<Option<(Value, usize)>, ()> {
    let Some(colon) = buffer.iter().position(|byte| *byte == b':') else {
        return if buffer.len() > 20 { Err(()) } else { Ok(None) };
    };
    let length: usize = std::str::from_utf8(&buffer[..colon])
        .ok()
        .and_then(|text| text.parse().ok())
        .ok_or(())?;
    let end = colon + 1 + length;
    if buffer.len() < end {
        return Ok(None);
    }
    Ok(Some((
        serde_json::from_slice(&buffer[colon + 1..end]).unwrap_or(Value::Null),
        end,
    )))
}

/// An element of the page, as the walker of the inspector shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    pub name: String,
    pub node_type: i64,
    pub value: String,
    pub attrs: Vec<(String, String)>,
    pub child_count: usize,
    pub parent: Option<String>,
    pub children: Option<Vec<String>>,
    pub is_expanded: bool,
}

impl Node {
    fn from_form(form: &Value) -> Self {
        let attrs = form["attrs"]
            .as_array()
            .map(|attrs| {
                attrs
                    .iter()
                    .map(|attr| (text(&attr["name"]), text(&attr["value"])))
                    .collect()
            })
            .unwrap_or_default();
        Self {
            name: text(&form["nodeName"]),
            node_type: form["nodeType"].as_i64().unwrap_or(0),
            value: text(&form["nodeValue"]),
            attrs,
            child_count: form["numChildren"].as_u64().unwrap_or(0) as usize,
            parent: form["parent"].as_str().map(str::to_owned),
            children: None,
            is_expanded: false,
        }
    }

    pub fn is_element(&self) -> bool {
        self.node_type == 1
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub selector: String,
    pub declarations: Vec<(String, String)>,
    pub is_inherited: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleLevel {
    Input,
    Result,
    Log,
    Warn,
    Error,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConsoleLine {
    pub level: ConsoleLevel,
    pub text: String,
}

/// What the session asks of the browser once an answer comes.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Hide what this selector matches on the site of the page.
    Hide(String),
    /// The JSON result or error message for a Lua `fret.page.eval` request.
    EvalResult {
        request_id: u64,
        value_json: Option<String>,
        error: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Then {
    Select,
    Hide,
    Delete,
}

#[derive(Clone, Debug, PartialEq)]
enum Ask {
    ListTabs,
    Watcher,
    Walker,
    PageStyle,
    Children(String),
    NodeOf(Then),
    Applied(String),
    Computed(String),
    Ignore,
}

/// One connection's view of one tab: its DOM tree, the styles of the chosen element and the console. Answers come in
/// the order of the requests to each actor, so each actor keeps the requests that wait for theirs.
#[derive(Default)]
pub struct Session {
    pub view: u64,
    tab: Option<String>,
    watcher: Option<String>,
    inspector: Option<String>,
    console: Option<String>,
    walker: Option<String>,
    page_style: Option<String>,
    pending: HashMap<String, VecDeque<Ask>>,
    waiting: Vec<(Then, i64)>,
    waiting_evals: Vec<(u64, String)>,
    pending_evals: VecDeque<Option<u64>>,
    outbox: Vec<(String, &'static str, Value)>,
    pub nodes: HashMap<String, Node>,
    pub root: Option<String>,
    pub selected: Option<String>,
    pub rules: Vec<Rule>,
    pub computed: Vec<(String, String)>,
    pub console_lines: Vec<ConsoleLine>,
    pub error: Option<String>,
}

impl Session {
    pub fn new(view: u64) -> Self {
        Self {
            view,
            ..Self::default()
        }
    }

    pub fn is_ready(&self) -> bool {
        self.walker.is_some() && self.page_style.is_some() && self.console.is_some()
    }

    /// The requests to send, in order.
    pub fn take_outbox(&mut self) -> Vec<(String, &'static str, Value)> {
        std::mem::take(&mut self.outbox)
    }

    fn ask(&mut self, to: &str, kind: &'static str, fields: Value, ask: Ask) {
        self.pending.entry(to.to_owned()).or_default().push_back(ask);
        self.outbox.push((to.to_owned(), kind, fields));
    }

    /// Shows the element with this DOM node ID, as the accessibility tree names it.
    pub fn inspect(&mut self, node_id: i64) {
        self.find(Then::Select, node_id);
    }

    /// Hides the element with this DOM node ID now, and asks for a rule that hides it on later visits.
    pub fn hide(&mut self, node_id: i64) {
        self.find(Then::Hide, node_id);
    }

    pub fn delete(&mut self, node_id: i64) {
        self.find(Then::Delete, node_id);
    }

    fn find(&mut self, then: Then, node_id: i64) {
        let Some(walker) = self.walker.clone().filter(|_| self.is_ready()) else {
            self.waiting.push((then, node_id));
            return;
        };
        let reference = json!({ "contentDomReference": { "browsingContextId": self.view, "id": node_id } });
        self.ask(
            &walker,
            "getNodeActorFromContentDomReference",
            reference,
            Ask::NodeOf(then),
        );
    }

    pub fn select(&mut self, actor: &str) {
        let Some(page_style) = self.page_style.clone() else {
            return;
        };
        self.selected = Some(actor.to_owned());
        self.rules.clear();
        self.computed.clear();
        let node = json!({ "node": actor, "inherited": true, "matchedSelectors": true });
        self.ask(&page_style, "getApplied", node.clone(), Ask::Applied(actor.to_owned()));
        self.ask(&page_style, "getComputed", node, Ask::Computed(actor.to_owned()));
    }

    pub fn toggle(&mut self, actor: &str) {
        let Some(node) = self.nodes.get_mut(actor) else {
            return;
        };
        node.is_expanded = !node.is_expanded;
        if node.is_expanded && node.children.is_none() {
            self.load_children(actor);
        }
    }

    fn load_children(&mut self, actor: &str) {
        if let Some(walker) = self.walker.clone() {
            self.ask(
                &walker,
                "children",
                json!({ "node": actor }),
                Ask::Children(actor.to_owned()),
            );
        }
    }

    pub fn evaluate(&mut self, source: &str) {
        let Some(console) = self.console.clone() else {
            return;
        };
        self.console_lines.push(ConsoleLine {
            level: ConsoleLevel::Input,
            text: source.to_owned(),
        });
        self.pending_evals.push_back(None);
        self.ask(&console, "evaluateJSAsync", json!({ "text": source }), Ask::Ignore);
    }

    /// Evaluates a JavaScript expression for a Lua `fret.page.eval` request, returning JSON via `Effect::EvalResult`.
    pub fn evaluate_for_request(&mut self, request_id: u64, source: &str) {
        let Some(console) = self.console.clone().filter(|_| self.is_ready()) else {
            self.waiting_evals.push((request_id, source.to_owned()));
            return;
        };
        let wrapped =
            format!("JSON.stringify((() => {{ const __v = ({source}); return __v === undefined ? null : __v; }})())");
        self.pending_evals.push_back(Some(request_id));
        self.ask(&console, "evaluateJSAsync", json!({ "text": wrapped }), Ask::Ignore);
    }

    /// The rows of the DOM tree that show, with their depth.
    pub fn visible_rows(&self) -> Vec<(usize, String)> {
        let mut rows = Vec::new();
        let mut stack: Vec<(usize, String)> = self.root.iter().map(|root| (0, root.clone())).collect();
        while let Some((depth, actor)) = stack.pop() {
            let Some(node) = self.nodes.get(&actor) else {
                continue;
            };
            // The document itself is not a row; its children are the top of the tree.
            let child_depth = if node.node_type == 9 { depth } else { depth + 1 };
            if node.node_type != 9 {
                rows.push((depth, actor.clone()));
            }
            if node.is_expanded || node.node_type == 9 {
                for child in node.children.iter().flatten().rev() {
                    stack.push((child_depth, child.clone()));
                }
            }
        }
        rows
    }

    pub fn handle(&mut self, packet: &Value) -> Vec<Effect> {
        let mut effects = Vec::new();
        if packet.get("applicationType").is_some() {
            self.ask("root", "listTabs", json!({}), Ask::ListTabs);
            return effects;
        }
        if let Some(kind) = packet["type"].as_str() {
            self.handle_event(kind, packet, &mut effects);
            return effects;
        }
        let from = text(&packet["from"]);
        let Some(ask) = self.pending.get_mut(&from).and_then(VecDeque::pop_front) else {
            return effects;
        };
        if let Some(error) = packet["error"].as_str() {
            self.error = Some(packet["message"].as_str().unwrap_or(error).to_owned());
            return effects;
        }
        match ask {
            Ask::ListTabs => {
                let tabs = packet["tabs"].as_array().cloned().unwrap_or_default();
                match tabs.iter().find(|tab| tab["browserId"].as_u64() == Some(self.view)) {
                    Some(tab) => {
                        let actor = text(&tab["actor"]);
                        self.tab = Some(actor.clone());
                        self.ask(&actor, "getWatcher", json!({}), Ask::Watcher);
                    }
                    None => self.error = Some("The inspector could not find this tab.".to_owned()),
                }
            }
            Ask::Watcher => {
                let watcher = text(&packet["actor"]);
                self.watcher = Some(watcher.clone());
                self.ask(&watcher, "watchTargets", json!({ "targetType": "frame" }), Ask::Ignore);
                let resources = json!({ "resourceTypes": ["console-message", "error-message"] });
                self.ask(&watcher, "watchResources", resources, Ask::Ignore);
            }
            Ask::Walker => {
                let walker = &packet["walker"];
                self.walker = Some(text(&walker["actor"]));
                let root = text(&walker["root"]["actor"]);
                let mut node = Node::from_form(&walker["root"]);
                node.is_expanded = true;
                self.nodes.insert(root.clone(), node);
                self.root = Some(root.clone());
                self.load_children(&root);
                self.run_waiting();
            }
            Ask::PageStyle => {
                self.page_style = Some(text(&packet["pageStyle"]["actor"]));
                self.run_waiting();
            }
            Ask::Children(parent) => {
                let mut children = Vec::new();
                for form in packet["nodes"].as_array().into_iter().flatten() {
                    let actor = text(&form["actor"]);
                    let node = self.nodes.entry(actor.clone()).or_insert_with(|| Node::from_form(form));
                    node.parent = Some(parent.clone());
                    // The tree opens at the body, as in the inspectors of other browsers.
                    let opens = node.is_element() && matches!(node.name.to_ascii_lowercase().as_str(), "html" | "body");
                    children.push((actor, opens));
                }
                if let Some(node) = self.nodes.get_mut(&parent) {
                    node.children = Some(children.iter().map(|(actor, _)| actor.clone()).collect());
                }
                for (actor, opens) in children {
                    if opens && !self.nodes[&actor].is_expanded {
                        self.toggle(&actor);
                    }
                }
            }
            Ask::NodeOf(then) => {
                let front = &packet["nodeFront"];
                if front.is_null() {
                    self.error = Some("The element is not in the page anymore.".to_owned());
                    return effects;
                }
                let mut chain = Vec::new();
                for form in front["newParents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .chain([&front["node"]])
                {
                    let actor = text(&form["actor"]);
                    self.nodes.entry(actor.clone()).or_insert_with(|| Node::from_form(form));
                    chain.push(actor);
                }
                let Some(actor) = chain.last().cloned() else {
                    return effects;
                };
                match then {
                    Then::Select => {
                        let mut ancestor = self.nodes[&actor].parent.clone();
                        while let Some(parent) = ancestor {
                            let Some(node) = self.nodes.get(&parent) else {
                                break;
                            };
                            ancestor = node.parent.clone();
                            if !node.is_expanded {
                                self.toggle(&parent);
                            }
                        }
                        self.select(&actor);
                    }
                    Then::Delete => {
                        if let Some(walker) = self.walker.clone() {
                            self.ask(&walker, "removeNode", json!({ "node": actor }), Ask::Ignore);
                        }
                    }
                    Then::Hide => {
                        let hidden = json!({ "modifications": [{ "attributeName": "style", "newValue": "display: none !important" }] });
                        self.ask(&actor, "modifyAttributes", hidden, Ask::Ignore);
                        effects.push(Effect::Hide(self.selector_for(&actor)));
                    }
                }
            }
            Ask::Applied(actor) => {
                if self.selected.as_deref() == Some(&actor) {
                    self.rules = packet["entries"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|entry| Rule {
                            selector: entry["rule"]["selectors"]
                                .as_array()
                                .map(|selectors| selectors.iter().map(text).collect::<Vec<_>>().join(", "))
                                .filter(|selectors| !selectors.is_empty())
                                .unwrap_or_else(|| "element".to_owned()),
                            declarations: entry["rule"]["declarations"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .map(|declaration| (text(&declaration["name"]), text(&declaration["value"])))
                                .collect(),
                            is_inherited: !entry["inherited"].is_null(),
                        })
                        .collect();
                }
            }
            Ask::Computed(actor) => {
                if self.selected.as_deref() == Some(&actor) {
                    let mut computed: Vec<_> = packet["computed"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .map(|(name, property)| (name.clone(), text(&property["value"])))
                        .collect();
                    computed.sort();
                    self.computed = computed;
                }
            }
            Ask::Ignore => {}
        }
        effects
    }

    fn handle_event(&mut self, kind: &str, packet: &Value, effects: &mut Vec<Effect>) {
        match kind {
            // A new document: the old tree is gone.
            "target-available-form" => {
                let target = &packet["target"];
                let (Some(inspector), Some(console)) =
                    (target["inspectorActor"].as_str(), target["consoleActor"].as_str())
                else {
                    return;
                };
                self.inspector = Some(inspector.to_owned());
                self.console = Some(console.to_owned());
                self.walker = None;
                self.page_style = None;
                self.nodes.clear();
                self.root = None;
                self.selected = None;
                self.rules.clear();
                self.computed.clear();
                self.ask(inspector, "getWalker", json!({}), Ask::Walker);
                self.ask(inspector, "getPageStyle", json!({}), Ask::PageStyle);
            }
            "inspectObject" => {
                if let Some(id) = packet["objectActor"]["contentDomReference"]["id"].as_i64() {
                    self.inspect(id);
                }
            }
            "evaluationResult" => {
                if let Some(request_id) = self.pending_evals.pop_front().flatten() {
                    if let Some(message) = packet["exceptionMessage"].as_str() {
                        effects.push(Effect::EvalResult {
                            request_id,
                            value_json: None,
                            error: Some(message.to_owned()),
                        });
                    } else {
                        let value_json = match &packet["result"] {
                            Value::String(s) => s.clone(),
                            Value::Object(map) if map.get("type").and_then(Value::as_str) == Some("undefined") => {
                                "null".to_owned()
                            }
                            other => other.to_string(),
                        };
                        effects.push(Effect::EvalResult {
                            request_id,
                            value_json: Some(value_json),
                            error: None,
                        });
                    }
                    return;
                }
                let (level, text) = match packet["exceptionMessage"].as_str() {
                    Some(message) => (ConsoleLevel::Error, message.to_owned()),
                    None => (ConsoleLevel::Result, describe(&packet["result"])),
                };
                self.console_lines.push(ConsoleLine { level, text });
            }
            "resources-available-array" => {
                for entry in packet["array"].as_array().into_iter().flatten() {
                    let resources = entry[1].as_array().into_iter().flatten();
                    match entry[0].as_str() {
                        Some("console-message") => {
                            for resource in resources {
                                let message = if resource["message"].is_object() {
                                    &resource["message"]
                                } else {
                                    resource
                                };
                                let level = match message["level"].as_str() {
                                    Some("error") => ConsoleLevel::Error,
                                    Some("warn") => ConsoleLevel::Warn,
                                    _ => ConsoleLevel::Log,
                                };
                                let args = message["arguments"].as_array().into_iter().flatten();
                                let text = args.map(describe_argument).collect::<Vec<_>>().join(" ");
                                self.console_lines.push(ConsoleLine { level, text });
                            }
                        }
                        Some("error-message") => {
                            for resource in resources {
                                let error = &resource["pageError"];
                                let text = error["errorMessage"]
                                    .as_str()
                                    .or(error["exception"]["preview"]["message"].as_str())
                                    .unwrap_or("Uncaught error");
                                self.console_lines.push(ConsoleLine {
                                    level: ConsoleLevel::Error,
                                    text: text.to_owned(),
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn run_waiting(&mut self) {
        if self.is_ready() {
            for (then, node_id) in std::mem::take(&mut self.waiting) {
                self.find(then, node_id);
            }
            for (request_id, source) in std::mem::take(&mut self.waiting_evals) {
                self.evaluate_for_request(request_id, &source);
            }
        }
    }

    /// A selector for the element: its tag, ID and classes, and those of its parents up to one with an ID, for at most
    /// four levels, as Fret's element picker writes them.
    /// shortcut: no :nth-of-type, so a rule can also hide siblings of the same kind; count them when that matters.
    pub fn selector_for(&self, actor: &str) -> String {
        let mut parts = Vec::new();
        let mut current = self.nodes.get(actor);
        while let Some(node) = current {
            let name = node.name.to_ascii_lowercase();
            if !node.is_element() || name == "html" || name == "body" || parts.len() == 4 {
                break;
            }
            let id = node.attr("id").filter(|id| is_plain_identifier(id));
            let mut part = name;
            match id {
                Some(id) => {
                    part.push('#');
                    part.push_str(id);
                }
                None => {
                    for class in node
                        .attr("class")
                        .unwrap_or("")
                        .split_whitespace()
                        .filter(|class| is_plain_identifier(class))
                    {
                        part.push('.');
                        part.push_str(class);
                    }
                }
            }
            parts.push(part);
            if id.is_some() {
                break;
            }
            current = node.parent.as_ref().and_then(|parent| self.nodes.get(parent));
        }
        parts.reverse();
        parts.join(" > ")
    }
}

fn is_plain_identifier(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// A result of the console as a line of text: plain values as JavaScript writes them, and objects by their class.
pub fn describe(value: &Value) -> String {
    match value {
        Value::String(text) => format!("{text:?}"),
        Value::Object(grip) => match grip.get("type").and_then(Value::as_str) {
            Some("undefined") => "undefined".to_owned(),
            Some("null") => "null".to_owned(),
            Some("Infinity") | Some("-Infinity") | Some("NaN") | Some("-0") => text(&value["type"]),
            Some("longString") => text(&value["initial"]),
            Some("object") => {
                let class = grip.get("class").map(text).unwrap_or_else(|| "Object".to_owned());
                match value["preview"]["message"].as_str() {
                    Some(message) => format!("{class}: {message}"),
                    None => class,
                }
            }
            _ => value.to_string(),
        },
        other => other.to_string(),
    }
}

fn describe_argument(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => describe(other),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn node(actor: &str, name: &str, node_type: i64, children: usize, attrs: Value) -> Value {
        json!({ "actor": actor, "nodeName": name, "nodeType": node_type, "numChildren": children, "attrs": attrs })
    }

    /// The packets of a real session with the server, cut down to the fields that the session reads.
    fn ready_session() -> Session {
        let mut session = Session::new(1);
        session.handle(&json!({ "applicationType": "browser", "from": "root" }));
        session.handle(&json!({ "from": "root", "tabs": [{ "actor": "tab2", "browserId": 2 }, { "actor": "tab1", "browserId": 1 }] }));
        session.handle(&json!({ "from": "tab1", "actor": "watcher" }));
        session.handle(&json!({ "type": "target-available-form", "from": "watcher", "target": { "inspectorActor": "inspector", "consoleActor": "console" } }));
        session.handle(&json!({ "from": "watcher" }));
        session.handle(&json!({ "from": "watcher" }));
        session.handle(&json!({ "from": "inspector", "walker": { "actor": "walker", "root": node("doc", "#document", 9, 1, json!([])) } }));
        session.handle(&json!({ "from": "inspector", "pageStyle": { "actor": "style" } }));
        session.handle(&json!({ "from": "walker", "nodes": [node("html", "HTML", 1, 1, json!([]))] }));
        session.handle(&json!({ "from": "walker", "nodes": [node("body", "BODY", 1, 1, json!([]))] }));
        session.handle(&json!({ "from": "walker", "nodes": [node("div", "DIV", 1, 2, json!([{ "name": "class", "value": "ad banner 9x" }]))] }));
        session
    }

    #[test]
    fn a_session_finds_its_tab_and_opens_the_tree_at_the_body() {
        let mut session = ready_session();
        assert!(session.is_ready());
        let sent: Vec<_> = session
            .take_outbox()
            .into_iter()
            .map(|(to, kind, _)| format!("{to} {kind}"))
            .collect();
        assert_eq!(
            sent,
            [
                "root listTabs",
                "tab1 getWatcher",
                "watcher watchTargets",
                "watcher watchResources",
                "inspector getWalker",
                "inspector getPageStyle",
                "walker children",
                "walker children",
                "walker children",
            ]
        );
        let rows: Vec<_> = session
            .visible_rows()
            .into_iter()
            .map(|(depth, actor)| format!("{depth}{actor}"))
            .collect();
        assert_eq!(rows, ["0html", "1body", "2div"]);
    }

    #[test]
    fn inspecting_selects_the_element_and_hiding_writes_a_selector() {
        let mut session = ready_session();
        session.take_outbox();
        session.inspect(42);
        session.handle(
            &json!({ "from": "walker", "nodeFront": { "node": node("p", "P", 1, 0, json!([])), "newParents": [] } }),
        );
        assert_eq!(session.selected.as_deref(), Some("p"));
        session.handle(&json!({ "from": "style", "entries": [{ "rule": { "selectors": [".ad"], "declarations": [{ "name": "height", "value": "80px" }] }, "inherited": null }] }));
        assert_eq!(session.rules[0].selector, ".ad");
        assert_eq!(
            session.rules[0].declarations,
            [("height".to_owned(), "80px".to_owned())]
        );

        session.nodes.get_mut("div").unwrap().parent = Some("body".to_owned());
        session.hide(7);
        let mut front = node("span", "SPAN", 1, 0, json!([{ "name": "id", "value": "x" }]));
        front["parent"] = json!("div");
        let effects = session.handle(&json!({ "from": "walker", "nodeFront": { "node": node("img", "IMG", 1, 0, json!([])), "newParents": [] } }));
        session.nodes.get_mut("img").unwrap().parent = Some("div".to_owned());
        assert_eq!(effects, [Effect::Hide("img".to_owned())]);
        assert_eq!(session.selector_for("img"), "div.ad.banner > img");
        session.nodes.insert("span".to_owned(), Node::from_form(&front));
        assert_eq!(session.selector_for("span"), "span#x");
    }

    #[test]
    fn console_lines_come_from_results_and_page_messages() {
        let mut session = ready_session();
        session.evaluate("1+1");
        session.handle(&json!({ "from": "console", "resultID": "r" }));
        session
            .handle(&json!({ "type": "evaluationResult", "from": "console", "result": 2, "exceptionMessage": null }));
        session.handle(&json!({ "type": "evaluationResult", "from": "console", "result": { "type": "undefined" } }));
        session.handle(&json!({ "type": "resources-available-array", "from": "watcher", "array": [["console-message", [{ "level": "warn", "arguments": ["a", 1] }]]] }));
        let lines: Vec<_> = session
            .console_lines
            .iter()
            .map(|line| (line.level, line.text.as_str()))
            .collect();
        assert_eq!(
            lines,
            [
                (ConsoleLevel::Input, "1+1"),
                (ConsoleLevel::Result, "2"),
                (ConsoleLevel::Result, "undefined"),
                (ConsoleLevel::Warn, "a 1"),
            ]
        );
        assert_eq!(
            describe(&json!({ "type": "object", "class": "HTMLDivElement" })),
            "HTMLDivElement"
        );
    }

    #[test]
    fn evaluate_for_request_returns_json_and_errors_without_polluting_console() {
        let mut session = ready_session();
        session.evaluate_for_request(7, "1 + 2");
        session.evaluate("console_expr");
        session.evaluate_for_request(8, "boom()");
        let effects_1 = session.handle(&json!({
            "type": "evaluationResult",
            "from": "console",
            "result": "3",
            "exceptionMessage": null
        }));
        assert_eq!(
            effects_1,
            vec![Effect::EvalResult {
                request_id: 7,
                value_json: Some("3".to_owned()),
                error: None,
            }]
        );
        let effects_2 = session.handle(&json!({
            "type": "evaluationResult",
            "from": "console",
            "result": 99,
            "exceptionMessage": null
        }));
        assert!(effects_2.is_empty());
        assert_eq!(session.console_lines.last().unwrap().text, "99");
        let effects_3 = session.handle(&json!({
            "type": "evaluationResult",
            "from": "console",
            "result": null,
            "exceptionMessage": "ReferenceError: boom is not defined"
        }));
        assert_eq!(
            effects_3,
            vec![Effect::EvalResult {
                request_id: 8,
                value_json: None,
                error: Some("ReferenceError: boom is not defined".to_owned()),
            }]
        );
    }

    #[test]
    fn packets_are_split_by_their_length() {
        let mut bytes = encode_packet(&json!({ "from": "root", "text": "a:b" }));
        bytes.extend_from_slice(b"7:{\"a\":1");
        let (first, length) = split_packet(&bytes).unwrap().unwrap();
        assert_eq!(first, json!({ "from": "root", "text": "a:b" }));
        assert_eq!(split_packet(&bytes[length..]), Ok(None));
        bytes.push(b'}');
        assert_eq!(split_packet(&bytes[length..]).unwrap().unwrap().0, json!({ "a": 1 }));
        assert_eq!(split_packet(b"x:{}"), Err(()));
        assert_eq!(split_packet(b"2:no").unwrap().unwrap().0, Value::Null);
    }
}
