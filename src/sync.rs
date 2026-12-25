//! Sync between devices, over a small hub on the local network (`hub/`): pure merging,
//! tested natively; the background does the I/O.
//!
//! Browsers don't let extensions accept connections, so devices don't talk to each other:
//! they all read and write one document on the hub, encrypted with a key made from the sync
//! code (`smPlatform.syncRequest`). The hub can't read it.
//!
//! The document ([`Doc`]) has one record per session, tab, workspace, rule, kept snapshot
//! and (optionally) the settings, under ids that are the same on every device. Each device
//! remembers what it last had in common with the document ([`Base`]): for each record, a
//! hash of each field and the record's stamp. That tells what changed here and what changed
//! elsewhere, so [`merge`] combines them field by field:
//!
//! - changes to different fields of a record are both kept; when the same field changed on
//!   both sides, the device merging last wins (lists such as tags are joined);
//! - an edit wins over a deletion, and a tab open here is never removed by another device;
//! - browser tabs are never opened, closed or navigated: other devices' tabs arrive as
//!   saved tabs. If a tab open here is on another page than its record now says, it gets a
//!   record of its own and the other page is added as a saved tab;
//! - deleted records leave a tombstone for [`TOMBSTONE_MS`].
//!
//! A record known here with a newer stamp than the hub's (a write that failed, a hub that
//! was reset or restored) is written again, so the hub's copy can be lost without harm.
//!
//! The tabs *Restore* brings back are sent only by hand ([`SentTabs`]), and kept apart from
//! the other devices' own.
//!
//! Not synced: which tabs are open, their order, the active session, automatic snapshots,
//! logs, AI providers and keys, and the settings in [`LOCAL_SETTINGS`].

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::model::{AppState, EntryRef, Id, Session, Settings, Snapshot, TabEntry};

/// `storage.local` key of the [`Base`].
pub const BASE_KEY: &str = "sm_sync_base";
/// The port the hub listens on unless told otherwise (`hub/src/main.rs`).
pub const DEFAULT_PORT: u16 = 47615;
/// The document's name on the hub.
pub const DOC_NAME: &str = "main";
const DOC_VERSION: u32 = 1;
/// How long a deletion is remembered. A device away for longer brings deleted tabs back.
const TOMBSTONE_MS: u64 = 180 * 24 * 3600 * 1000;
/// Settings that stay each device's own: they depend on the browser, or hold secrets.
const LOCAL_SETTINGS: [&str; 4] = ["ai", "tracking", "browser_ui", "sync"];

const SESSION: &str = "session";
const WORKSPACE: &str = "workspace";
const AUTO_RULE: &str = "auto_rule";
const BLOCK_RULE: &str = "block_rule";
const CLEANUP_RULE: &str = "cleanup_rule";
const SETTINGS: &str = "settings";
const TAB: &str = "tab";
const SNAPSHOT: &str = "snapshot";
const SENT_TABS: &str = "sent_tabs";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct SyncSettings {
    pub enabled: bool,
    /// The hub's address, as typed (see [`hub_url`]).
    pub hub: String,
    /// The secret all devices share (see [`new_code`]).
    pub code: String,
    pub device_name: String,
    /// How often to look for other devices' changes (changes here are sent soon after).
    pub interval_minutes: u32,
    pub snapshots: bool,
    /// Also the settings and the clean-up rules.
    pub settings: bool,
}

impl Default for SyncSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            hub: String::new(),
            code: String::new(),
            device_name: String::new(),
            interval_minutes: 2,
            snapshots: true,
            settings: false,
        }
    }
}

impl SyncSettings {
    fn kinds(&self) -> Vec<&'static str> {
        // Sessions and workspaces first: tabs refer to them.
        let mut v = vec![SESSION, WORKSPACE, AUTO_RULE, BLOCK_RULE, SENT_TABS];
        if self.settings {
            v.extend([CLEANUP_RULE, SETTINGS]);
        }
        v.push(TAB);
        if self.snapshots {
            v.push(SNAPSHOT);
        }
        v
    }
}

/// How the last sync went (shown in the settings).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct SyncStatus {
    /// The last sync that worked (ms since epoch; 0: none yet).
    pub at: f64,
    /// Why the last one failed; empty if it worked.
    pub error: String,
    /// The names of the devices sharing the document.
    pub devices: Vec<String>,
}

// ---------------------------------------------------------------- tabs sent by hand

/// The tabs *Restore* brings back, sent to the other devices by hand: what describes them.
/// The tabs ([`SentTab`]) are on the hub, under `body`, and read when they're opened.
/// They're a copy: closing one of them later doesn't take it out.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct SentTabs {
    pub id: Id,
    /// The device that sent them, and its name then.
    pub device: String,
    pub from: String,
    /// The uid of their session (empty if it wasn't synced yet), and its name.
    pub session: String,
    pub session_name: String,
    pub at: f64,
    pub tabs: usize,
    /// How many were loaded.
    pub loaded: usize,
    pub body: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct SentTab {
    pub url: String,
    pub title: String,
    pub pinned: bool,
    pub loaded: bool,
}

/// What *Restore* would bring back if the session's tabs were closed now: its open tabs,
/// and those that were open when its tabs were last closed. Only web pages: other
/// addresses mean nothing on another device.
pub fn restore_set(s: &Session) -> Vec<SentTab> {
    let web = |e: &&TabEntry| matches!(crate::url::scheme(&e.url).as_str(), "http" | "https");
    s.entries
        .iter()
        .filter(|e| e.is_open() || e.in_last_closed(&s.last_closed))
        .filter(web)
        .map(|e| SentTab {
            url: e.url.clone(),
            title: e.title.clone(),
            pinned: e.pinned,
            loaded: if e.is_open() { e.is_loaded() } else { e.closed_loaded },
        })
        .collect()
}

/// Notes a set as sent, in place of the one this device sent before for the same session.
/// Returns the name of the replaced one's tabs on the hub.
pub fn put_sent(state: &mut AppState, mut new: SentTabs) -> Option<String> {
    let same = |x: &&mut SentTabs| {
        x.device == new.device && if x.session.is_empty() { x.session_name == new.session_name } else { x.session == new.session }
    };
    if let Some(x) = state.sent_tabs.iter_mut().find(same) {
        new.id = x.id;
        return Some(std::mem::replace(x, new).body);
    }
    new.id = state.alloc_id();
    state.sent_tabs.push(new);
    None
}

/// The local session a sent set belongs to: the same one, or one with its name.
pub fn sent_session(state: &AppState, base: Option<&Base>, set: &SentTabs) -> Option<Id> {
    let known = base.and_then(|b| b.known.get(&set.session)).filter(|k| !k.deleted).map(|k| k.id);
    known.filter(|id| state.session(*id).is_some()).or_else(|| state.sessions.iter().find(|s| s.name == set.session_name).map(|s| s.id))
}

/// Gets a session ready to open sent tabs: adds those it doesn't have, and notes which
/// were loaded. Returns the entries to open; pages open in the session are left out.
pub fn prepare_sent(state: &mut AppState, session: Id, tabs: &[SentTab], now: f64) -> Result<Vec<Id>, String> {
    let mut seen = HashSet::new();
    let urls: Vec<String> = tabs.iter().filter(|t| seen.insert(&t.url)).map(|t| t.url.clone()).collect();
    let (_, added) = state.import_urls(&urls, &crate::state::ImportTarget::Session(session), now)?;
    let added: HashSet<Id> = added.into_iter().collect();
    let entries = &mut state.session_mut(session).ok_or("no such session")?.entries;
    let mut closed: HashMap<String, usize> = HashMap::new();
    let mut open: HashSet<String> = HashSet::new();
    for (i, e) in entries.iter().enumerate() {
        if e.is_open() {
            open.insert(e.url.clone());
        } else {
            closed.entry(e.url.clone()).or_insert(i);
        }
    }
    let mut ids = Vec::new();
    for t in tabs {
        // Taken out: a page sent twice is opened once.
        let Some(i) = closed.remove(&t.url).filter(|_| !open.contains(&t.url)) else { continue };
        let mut e = entries.at(i);
        let new = added.contains(&e.id);
        e.update(|e| {
            e.closed_loaded = t.loaded;
            if new {
                e.title = t.title.clone();
                e.pinned = t.pinned;
            }
        });
        ids.push(e.id);
    }
    Ok(ids)
}

// ---------------------------------------------------------------- code and address

/// No I, L, O or U: they're read as 1, 1, 0 (or are left out).
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_CHARS: usize = 32;
const CHECK_CHARS: usize = 4;

fn check_chars(code: &str) -> String {
    let h = crate::ai::hash(code);
    (0..CHECK_CHARS).map(|i| ALPHABET[(h >> (5 * i)) as usize & 31] as char).collect()
}

/// A sync code from 20 random bytes (160 bits), with check characters, in groups of four.
pub fn new_code(random: &[u8]) -> Result<String, String> {
    if random.len() * 8 != CODE_CHARS * 5 {
        return Err("could not make a sync code".into());
    }
    let mut code = String::new();
    let (mut acc, mut bits) = (0u32, 0);
    for b in random {
        acc = (acc << 8 | *b as u32) & 0xffff;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            code.push(ALPHABET[(acc >> bits) as usize & 31] as char);
        }
    }
    let full: Vec<char> = (code.clone() + &check_chars(&code)).chars().collect();
    Ok(full.chunks(4).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join("-"))
}

/// The secret in a typed or pasted sync code, or what's wrong with it. A mistyped code must
/// not pass: it would quietly start another, empty document.
pub fn parse_code(text: &str) -> Result<String, String> {
    let mut code = String::new();
    for c in text.chars().filter(|c| !c.is_whitespace() && *c != '-') {
        let c = match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        };
        if !c.is_ascii() || !ALPHABET.contains(&(c as u8)) {
            return Err(format!("the sync code can't contain \"{c}\""));
        }
        code.push(c);
    }
    if code.is_empty() {
        return Err("no sync code: make one, or paste the one from your other device".into());
    }
    if code.len() != CODE_CHARS + CHECK_CHARS {
        return Err("the sync code is incomplete or too long".into());
    }
    let check = code.split_off(CODE_CHARS);
    if check != check_chars(&code) { Err("the sync code has a typo".into()) } else { Ok(code) }
}

/// `http://host:port` from what the user typed (scheme, port and path optional).
pub fn hub_url(text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("enter the hub's address, e.g. 192.168.1.20".into());
    }
    let (scheme, rest) = text.split_once("://").unwrap_or(("http", text));
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err("the hub's address starts with http:// or https://".into());
    }
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let bad = |c: char| c.is_whitespace() || c.is_control() || matches!(c, '@' | '\\' | '"' | '<' | '>');
    if host.is_empty() || host.starts_with(':') || host.contains(bad) {
        return Err("that isn't a valid hub address".into());
    }
    // After an IPv6 address's bracket, if it is one.
    let (name, port) = match host.rfind(']') {
        Some(i) => host.split_at(i + 1),
        None => host.split_at(host.find(':').unwrap_or(host.len())),
    };
    match port.strip_prefix(':') {
        Some(p) if p.parse::<u16>().is_ok_and(|p| p > 0) => Ok(format!("{scheme}://{host}")),
        None if port.is_empty() && scheme == "http" => Ok(format!("http://{name}:{DEFAULT_PORT}")),
        None if port.is_empty() => Ok(format!("https://{name}")),
        _ => Err("the hub's port isn't valid".into()),
    }
}

// ---------------------------------------------------------------- document and base

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Record {
    /// What it is (kinds this version doesn't know are kept as they are).
    pub k: String,
    /// When it was written: ms since epoch, but always above every earlier stamp.
    pub t: u64,
    /// The device that wrote it (settles equal stamps).
    pub by: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    pub d: Value,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Doc {
    pub version: u32,
    pub records: BTreeMap<String, Record>,
    /// Device id -> name.
    pub devices: BTreeMap<String, String>,
}

impl Default for Doc {
    fn default() -> Self {
        Self { version: DOC_VERSION, records: BTreeMap::new(), devices: BTreeMap::new() }
    }
}

impl Doc {
    pub fn parse(text: &str) -> Result<Doc, String> {
        let doc: Doc = serde_json::from_str(text).map_err(|e| format!("the synced data is unreadable: {e}"))?;
        if doc.version > DOC_VERSION {
            return Err("another device uses a newer version of the extension: update this one to sync".into());
        }
        Ok(doc)
    }
}

type Fields = BTreeMap<String, u32>;

/// A record as this device last had it in common with the document.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Known {
    pub k: String,
    /// The local id.
    pub id: Id,
    /// Tabs and snapshots: their local session.
    pub s: Id,
    /// Hash of each field, as it was here after the last merge.
    pub h: Fields,
    pub t: u64,
    pub by: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Base {
    /// This device's id: also in the state (`AppState::sync_device`). If they differ, one of
    /// them was lost, and the base can't tell deletions from missing data: it's dropped.
    pub device: String,
    /// Fingerprint of the sync code it's for.
    pub code: u64,
    /// The hub's version of the document it matches (empty: read it again).
    pub etag: String,
    /// Something in it didn't reach the hub yet.
    pub unpushed: bool,
    /// The number of the next record made here.
    pub next: u64,
    /// `tabs_revision` of each session when its tabs were last compared.
    pub revs: BTreeMap<Id, u64>,
    pub known: BTreeMap<String, Known>,
}

impl Base {
    /// The base to go on from: `saved` if it's this state's and this code's, else a new one
    /// (the device joins again: what it has is matched with the document's by content).
    pub fn resume(saved: Option<Base>, state: &mut AppState, code: &str, random_id: &str) -> Base {
        let code = crate::ai::hash(code);
        match saved {
            Some(b) if !b.device.is_empty() && b.device == state.sync_device && b.code == code => b,
            _ => {
                state.sync_device = random_id.to_string();
                Base { device: random_id.to_string(), code, ..Default::default() }
            }
        }
    }

    /// Notes the sessions whose tabs were compared and are saved.
    pub fn note_revisions(&mut self, state: &AppState) {
        self.revs.retain(|id, _| state.session(*id).is_some());
        for s in state.sessions.iter().filter(|s| s.entries.hidden().is_none() && !s.entries.has_changes()) {
            self.revs.insert(s.id, s.tabs_revision);
        }
    }

    fn uid_ids(&self) -> impl Iterator<Item = (&String, &Known)> {
        self.known.iter().filter(|(_, k)| !k.deleted)
    }
}

/// Whether a record is newer than what's known of it.
fn newer(r: &Record, k: Option<&Known>) -> bool {
    k.is_none_or(|k| (r.t, &r.by) > (k.t, &k.by))
}

/// Whether what's known is newer than the document's record (which may be missing).
fn behind(r: Option<&Record>, k: &Known) -> bool {
    r.is_none_or(|r| (k.t, &k.by) > (r.t, &r.by))
}

// ---------------------------------------------------------------- fields

/// Not compared, only carried along: it changes at every tab switch.
const USED: &str = "used";

fn field_hash(name: &str, v: &Value) -> u32 {
    let text = match (name, v) {
        // Counters and clocks in titles ("(3) Inbox", "▶ 1:23") aren't changes.
        ("title", Value::String(s)) => s.chars().filter(|c| c.is_alphabetic()).collect(),
        _ => v.to_string(),
    };
    crate::ai::hash(&text) as u32
}

fn fields(d: &Value) -> Fields {
    d.as_object().into_iter().flatten().filter(|(k, _)| *k != USED).map(|(k, v)| (k.clone(), field_hash(k, v))).collect()
}

fn same(a: &Value, b: &Value) -> bool {
    fields(a) == fields(b)
}

/// Both lists, without repeats.
fn join(a: &[Value], b: &[Value]) -> Value {
    let mut out = a.to_vec();
    out.extend(b.iter().filter(|x| !a.contains(x)).cloned());
    Value::Array(out)
}

/// Combines a record here and in the document. `base`: the fields as they last were in
/// common; without it (the device joins), the document's fields win and lists are joined.
fn combine(base: Option<&Fields>, here: &Value, there: &Value) -> Value {
    let empty = Map::new();
    let (l, r) = (here.as_object().unwrap_or(&empty), there.as_object().unwrap_or(&empty));
    let mut out = Map::new();
    for key in l.keys().chain(r.keys()).collect::<BTreeSet<_>>() {
        let (lv, rv) = (l.get(key), r.get(key));
        let v = if key == USED {
            let used = |v: Option<&Value>| v.and_then(Value::as_f64).unwrap_or(0.0);
            if used(lv) > used(rv) { lv } else { rv }.cloned()
        } else {
            let was = |v: Option<&Value>| base.is_some_and(|b| b.get(key).copied() == v.map(|v| field_hash(key, v)));
            match (lv, rv) {
                (l, r) if was(l) => r.cloned(),
                (l, r) if was(r) => l.cloned(),
                (Some(Value::Array(a)), Some(Value::Array(b))) => Some(join(b, a)),
                (l, r) if base.is_some() => l.or(r).cloned(),
                (l, r) => r.or(l).cloned(),
            }
        };
        if let Some(v) = v {
            out.insert(key.clone(), v);
        }
    }
    Value::Object(out)
}

fn text(d: &Value, key: &str) -> String {
    d.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn number(d: &Value, key: &str) -> f64 {
    d.get(key).and_then(Value::as_f64).filter(|n| n.is_finite()).unwrap_or(0.0)
}

fn flag(d: &Value, key: &str) -> bool {
    d.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// A tab as a record: empty fields are left out.
fn tab_data(e: &TabEntry, session: Option<&String>, workspace: Option<&String>) -> Value {
    let mut d = Map::new();
    let mut put = |k: &str, v: Value| drop(d.insert(k.into(), v));
    put("url", json!(e.url));
    put("created", json!(e.created_at));
    if let Some(s) = session {
        put("session", json!(s));
    }
    if !e.title.is_empty() {
        put("title", json!(e.title));
    }
    if !e.tags.is_empty() {
        put("tags", json!(e.tags));
    }
    if let Some(g) = &e.group {
        put("group", json!(g));
    }
    if e.pinned {
        put("pinned", json!(true));
    }
    if let Some(w) = workspace {
        put("workspace", json!(w));
    }
    if e.workspace_manual {
        put("by_hand", json!(true));
    }
    if !e.description.is_empty() {
        put("description", json!(e.description));
        put("description_url", json!(e.description_url));
    }
    if e.last_accessed > 0.0 {
        put(USED, json!(e.last_accessed));
    }
    Value::Object(d)
}

/// Writes a record's fields into a tab (not its session). An open tab keeps the page,
/// title and pin the browser shows.
fn set_tab(e: &mut TabEntry, d: &Value, workspace: Option<Id>) {
    if !e.is_open() {
        e.url = text(d, "url");
        e.title = text(d, "title");
        e.pinned = flag(d, "pinned");
    }
    e.tags = d.get("tags").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
    e.group = Some(text(d, "group")).filter(|g| !g.is_empty());
    e.workspace = workspace;
    e.workspace_manual = flag(d, "by_hand");
    e.description = text(d, "description");
    e.description_url = text(d, "description_url");
    e.created_at = number(d, "created");
    e.last_accessed = e.last_accessed.max(number(d, USED));
}

fn without(v: impl Serialize, keys: &[&str]) -> Value {
    let mut v = serde_json::to_value(v).unwrap_or_default();
    if let Some(o) = v.as_object_mut() {
        keys.iter().for_each(|k| drop(o.remove(*k)));
    }
    v
}

fn settings_data(state: &AppState) -> Value {
    let mut d = without(&state.settings, &LOCAL_SETTINGS);
    if let Some(o) = d.as_object_mut() {
        o.insert("no_storage_sites".into(), json!(state.no_storage_sites));
    }
    d
}

fn is_kept(s: &Snapshot) -> bool {
    !s.auto
}

/// The name on the hub of a snapshot's tabs (kept apart: they're large and never change).
pub fn snapshot_name(uid: &str) -> String {
    format!("s-{uid}")
}

/// A snapshot's tabs, to keep on the hub.
pub fn snapshot_body(snap: &Snapshot, base: &Base) -> String {
    let uids: HashMap<Id, &String> = base.uid_ids().filter(|(_, k)| k.k == WORKSPACE).map(|(u, k)| (k.id, u)).collect();
    let tabs: Vec<Value> = snap.entries.iter().map(|e| tab_data(e, None, e.workspace.and_then(|w| uids.get(&w).copied()))).collect();
    Value::Array(tabs).to_string()
}

// ---------------------------------------------------------------- what to read first

/// The sessions whose tabs must be read back from the database before [`merge`] (or, without
/// a document, before [`has_local_changes`]).
pub fn sessions_to_load(state: &AppState, base: &Base, doc: Option<&Doc>) -> Vec<Id> {
    let mut want: BTreeSet<Id> = state.sessions.iter().filter(|s| base.revs.get(&s.id) != Some(&s.tabs_revision)).map(|s| s.id).collect();
    if let Some(doc) = doc {
        let local = |uid: &str| match base.known.get(uid) {
            Some(k) => Some(k.id),
            // Not known yet: it may be matched by name.
            None => {
                let name = text(&doc.records.get(uid)?.d, "name");
                state.sessions.iter().find(|s| s.name == name).map(|s| s.id)
            }
        };
        for (uid, r) in doc.records.iter().filter(|(uid, r)| newer(r, base.known.get(*uid))) {
            match r.k.as_str() {
                TAB => {
                    want.extend(base.known.get(uid).map(|k| k.s));
                    want.extend(local(&text(&r.d, "session")));
                }
                SESSION => want.extend(local(uid)),
                _ => {}
            }
        }
        want.extend(base.uid_ids().filter(|(uid, k)| k.k == TAB && behind(doc.records.get(*uid), k)).map(|(_, k)| k.s));
    }
    want.into_iter().filter(|id| state.session(*id).is_some_and(|s| s.entries.hidden().is_some())).collect()
}

/// The snapshots whose tabs must be fetched from the hub before [`merge`].
pub fn snapshots_to_fetch(state: &AppState, base: &Base, doc: &Doc) -> Vec<String> {
    if !state.settings.sync.snapshots {
        return Vec::new();
    }
    let here =
        |uid: &str| base.known.get(uid).is_some_and(|k| !k.deleted && state.session(k.s).is_some_and(|s| s.snapshot(k.id).is_some()));
    doc.records
        .iter()
        .filter(|(uid, r)| r.k == SNAPSHOT && !r.deleted && newer(r, base.known.get(*uid)) && !here(uid))
        .map(|(uid, _)| uid.clone())
        .collect()
}

/// Whether anything synced changed here since `base`.
pub fn has_local_changes(state: &mut AppState, base: &Base) -> bool {
    let kinds = state.settings.sync.kinds();
    let m = Merger::new(state, base.clone(), Doc::default(), HashMap::new(), 0.0);
    for kind in kinds {
        let locals = m.locals(kind);
        let mut seen: HashSet<&String> = HashSet::new();
        for l in &locals {
            match m.uids.get(&l.id).and_then(|u| Some((u, m.base.known.get(u)?))) {
                Some((uid, k)) if k.h == fields(&l.d) => drop(seen.insert(uid)),
                _ => return true,
            }
        }
        if m.base.uid_ids().any(|(uid, k)| k.k == kind && !seen.contains(uid) && !m.unread(k)) {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------- merging

#[derive(Debug, Default)]
pub struct Outcome {
    /// What this device and `doc` have in common now. Save it before writing `doc`, with
    /// `unpushed` set if there's something to write.
    pub base: Base,
    pub doc: Doc,
    /// `doc` has changes to write to the hub.
    pub push: bool,
    /// The state changed.
    pub changed: bool,
    /// Settings or rules changed (what depends on them must follow).
    pub rules_changed: bool,
    /// Something couldn't be merged yet: read the document again next time.
    pub incomplete: bool,
    /// Snapshots whose tabs must be on the hub before `doc`: (uid, session, snapshot).
    pub upload: Vec<(String, Id, Id)>,
    /// Snapshots deleted: their tabs can go from the hub after `doc` is written.
    pub remove: Vec<String>,
}

/// Something of the state, as a record.
struct Local {
    id: Id,
    /// Tabs and snapshots: their session.
    s: Id,
    d: Value,
    /// The browser has it open.
    open: bool,
}

struct Merger<'a> {
    state: &'a mut AppState,
    base: Base,
    bodies: HashMap<String, String>,
    /// The stamp of everything written now.
    tick: u64,
    now: f64,
    /// Local id -> uid, and back (ids are unique across kinds; the settings have id 0).
    uids: HashMap<Id, String>,
    ids: HashMap<String, Id>,
    /// Sessions (uids) that can't be deleted: something in them is used or new.
    needed: HashSet<String>,
    /// Tabs to remove, all at once.
    removed: Vec<EntryRef>,
    out: Outcome,
}

/// Merges the document into the state, and the state into the document. `bodies`: the tabs
/// of [`snapshots_to_fetch`]. Sessions that aren't all in memory ([`sessions_to_load`])
/// are left for the next time.
pub fn merge(state: &mut AppState, base: Base, doc: Doc, bodies: HashMap<String, String>, now: f64) -> Outcome {
    let mut m = Merger::new(state, base, doc, bodies, now);
    m.base.note_revisions(m.state);
    m.run();
    let Merger { base, mut out, state, .. } = m;
    let name = state.settings.sync.device_name.trim();
    let name = if name.is_empty() { "Unnamed device" } else { name };
    if out.doc.devices.get(&base.device).map(String::as_str) != Some(name) {
        out.doc.devices.insert(base.device.clone(), name.to_string());
        out.push = true;
    }
    state.sync_status.devices = out.doc.devices.values().cloned().collect::<BTreeSet<_>>().into_iter().collect();
    out.base = base;
    out
}

impl<'a> Merger<'a> {
    fn new(state: &'a mut AppState, base: Base, doc: Doc, bodies: HashMap<String, String>, now: f64) -> Self {
        let last = doc.records.values().map(|r| r.t).chain(base.known.values().map(|k| k.t)).max().unwrap_or(0);
        let tick = (now.max(0.0) as u64).max(last.saturating_add(1));
        let uids = base.uid_ids().map(|(u, k)| (k.id, u.clone())).collect();
        let ids = base.uid_ids().map(|(u, k)| (u.clone(), k.id)).collect();
        let out = Outcome { doc, ..Default::default() };
        Self { state, base, bodies, tick, now, uids, ids, needed: HashSet::new(), removed: Vec::new(), out }
    }

    /// A known tab whose session isn't all in memory: missing doesn't mean deleted.
    fn unread(&self, k: &Known) -> bool {
        k.k == TAB && self.state.session(k.s).is_some_and(|s| s.entries.hidden().is_some())
    }

    /// Everything of a kind in the state. Uids of sessions and workspaces must be set first.
    fn locals(&self, kind: &str) -> Vec<Local> {
        let one = |id, d| Local { id, s: 0, d, open: false };
        let st = &*self.state;
        match kind {
            SESSION => st.sessions.iter().map(|s| one(s.id, json!({ "name": s.name, "created": s.created_at }))).collect(),
            WORKSPACE => st.workspaces.iter().map(|w| one(w.id, without(w, &["id"]))).collect(),
            AUTO_RULE => st.auto_rules.iter().map(|r| one(r.id, without(r, &["id"]))).collect(),
            BLOCK_RULE => st.block_rules.iter().map(|r| one(r.id, without(r, &["id"]))).collect(),
            SENT_TABS => st.sent_tabs.iter().map(|x| one(x.id, without(x, &["id"]))).collect(),
            CLEANUP_RULE => st.cleanup_rules.iter().map(|r| one(r.id, without(r, &["id", "last_run"]))).collect(),
            SETTINGS => vec![one(0, settings_data(st))],
            TAB => {
                let all = st.sessions.iter().filter(|s| s.entries.hidden().is_none());
                all.flat_map(|s| s.entries.iter().map(move |e| (s.id, e)))
                    .map(|(s, e)| Local { id: e.id, s, d: self.tab_record(s, e), open: e.is_open() })
                    .collect()
            }
            SNAPSHOT => st
                .sessions
                .iter()
                .flat_map(|s| s.snapshots.iter().filter(|x| is_kept(x)).map(move |x| (s.id, x)))
                .map(|(s, x)| Local { id: x.id, s, d: self.snapshot_record(s, x), open: false })
                .collect(),
            _ => Vec::new(),
        }
    }

    fn tab_record(&self, session: Id, e: &TabEntry) -> Value {
        tab_data(e, self.uids.get(&session), e.workspace.and_then(|w| self.uids.get(&w)))
    }

    fn snapshot_record(&self, session: Id, x: &Snapshot) -> Value {
        json!({ "session": self.uids.get(&session), "name": x.name, "created": x.created_at, "tabs": x.tabs, "urls": x.urls_hash })
    }

    /// The fields of something as they are in the state now.
    fn fields_now(&self, kind: &str, l: &Local) -> Fields {
        match kind {
            // Not by listing every tab for each one.
            TAB => self.state.entry(EntryRef { session: l.s, entry: l.id }).map(|e| fields(&self.tab_record(l.s, e))).unwrap_or_default(),
            _ => self.locals(kind).iter().find(|x| x.id == l.id).map(|x| fields(&x.d)).unwrap_or_default(),
        }
    }

    fn new_uid(&mut self) -> String {
        self.base.next += 1;
        format!("{}-{}", self.base.device, self.base.next)
    }

    fn link(&mut self, id: Id, uid: &str) {
        self.uids.insert(id, uid.to_string());
        self.ids.insert(uid.to_string(), id);
    }

    /// Gives what has no uid yet the one of an equal record of the document this device
    /// doesn't know (both had it before they synced, or both just added it), or a new one.
    fn identify(&mut self, kind: &str) -> Vec<Local> {
        let key = |d: &Value| match kind {
            SESSION | WORKSPACE => text(d, "name"),
            TAB => format!("{}\n{}", text(d, "session"), text(d, "url")),
            SNAPSHOT => format!("{}\n{}\n{}", text(d, "session"), number(d, "created"), text(d, "name")),
            SETTINGS => String::new(),
            _ => d.to_string(),
        };
        let locals = self.locals(kind);
        let new: Vec<&Local> = locals.iter().filter(|l| !self.uids.contains_key(&l.id)).collect();
        if new.is_empty() {
            return locals;
        }
        let mut free: HashMap<String, VecDeque<String>> = HashMap::new();
        for (uid, r) in &self.out.doc.records {
            if r.k == kind && !r.deleted && !self.base.known.contains_key(uid) {
                free.entry(key(&r.d)).or_default().push_back(uid.clone());
            }
        }
        let pairs: Vec<(Id, Option<String>)> = new.iter().map(|l| (l.id, free.get_mut(&key(&l.d)).and_then(VecDeque::pop_front))).collect();
        for (id, uid) in pairs {
            let uid = uid.unwrap_or_else(|| if kind == SETTINGS { SETTINGS.into() } else { self.new_uid() });
            self.link(id, &uid);
        }
        locals
    }

    fn write(&mut self, uid: &str, kind: &str, d: Value, deleted: bool, stamp: (u64, String)) {
        let r = Record { k: kind.into(), t: stamp.0, by: stamp.1, deleted, d };
        self.out.doc.records.insert(uid.to_string(), r);
        self.out.push = true;
        if kind == SNAPSHOT {
            if deleted {
                self.out.remove.push(uid.to_string());
            } else if let Some(id) = self.ids.get(uid)
                && let Some(s) = self.state.sessions.iter().find(|s| s.snapshot(*id).is_some())
            {
                self.out.upload.push((uid.to_string(), s.id, *id));
            }
        }
    }

    fn stamp(&self) -> (u64, String) {
        (self.tick, self.base.device.clone())
    }

    /// Notes what's now in common about something that's here.
    fn know(&mut self, uid: &str, kind: &str, l: &Local, h: Fields, stamp: (u64, String)) {
        let k = Known { k: kind.into(), id: l.id, s: l.s, h, t: stamp.0, by: stamp.1, deleted: false };
        self.base.known.insert(uid.to_string(), k);
    }

    fn know_deleted(&mut self, uid: &str, kind: &str, stamp: (u64, String)) {
        if let Some(id) = self.ids.remove(uid) {
            self.uids.remove(&id);
        }
        let k = Known { k: kind.into(), t: stamp.0, by: stamp.1, deleted: true, ..Default::default() };
        self.base.known.insert(uid.to_string(), k);
    }

    fn run(&mut self) {
        let old = (self.now.max(0.0) as u64).saturating_sub(TOMBSTONE_MS);
        let before = self.out.doc.records.len();
        self.out.doc.records.retain(|_, r| !r.deleted || r.t >= old);
        self.out.push |= self.out.doc.records.len() != before;
        self.base.known.retain(|_, k| !k.deleted || k.t >= old);

        let kinds = self.state.settings.sync.kinds();
        // In order: tabs' and snapshots' records name sessions and workspaces.
        let all: Vec<(&str, Vec<Local>)> = kinds.into_iter().map(|k| (k, self.identify(k))).collect();
        self.find_needed(&all);
        let mut gone = Vec::new();
        for (kind, locals) in all {
            self.merge_kind(kind, locals, &mut gone);
        }
        // Deleted sessions go last: tabs may have moved out of them.
        for (uid, l) in gone {
            self.delete_session(&uid, &l);
        }
        self.state.drop_dangling_workspaces();
    }

    fn find_needed(&mut self, all: &[(&str, Vec<Local>)]) {
        let mut needed: HashSet<String> = self.uids.get(&self.state.active_session).cloned().into_iter().collect();
        for (kind, locals) in all.iter().filter(|(k, _)| matches!(*k, TAB | SNAPSHOT)) {
            for l in locals {
                let known = self.uids.get(&l.id).and_then(|u| self.base.known.get(u));
                if l.open || known.is_none_or(|k| k.h != fields(&l.d)) {
                    needed.insert(text(&l.d, "session"));
                }
            }
            for (uid, r) in &self.out.doc.records {
                if r.k == *kind && !r.deleted && newer(r, self.base.known.get(uid)) {
                    needed.insert(text(&r.d, "session"));
                }
            }
        }
        self.needed = needed;
    }

    fn merge_kind(&mut self, kind: &str, locals: Vec<Local>, gone: &mut Vec<(String, Local)>) {
        let mut here: HashMap<String, Local> = locals.into_iter().filter_map(|l| Some((self.uids.get(&l.id)?.clone(), l))).collect();
        let mut uids: BTreeSet<String> = here.keys().cloned().collect();
        uids.extend(self.base.known.iter().filter(|(_, k)| k.k == kind).map(|(u, _)| u.clone()));
        uids.extend(self.out.doc.records.iter().filter(|(_, r)| r.k == kind).map(|(u, _)| u.clone()));
        // New ones are added in the order they were made.
        let mut uids: Vec<(f64, String)> =
            uids.into_iter().map(|u| (self.out.doc.records.get(&u).map_or(0.0, |r| number(&r.d, "created")), u)).collect();
        uids.sort_by(|a, b| a.0.total_cmp(&b.0));

        for (_, uid) in uids {
            let known = self.base.known.get(&uid).cloned();
            let record = self.out.doc.records.get(&uid).cloned();
            match here.remove(&uid) {
                Some(l) => self.merge_present(&uid, kind, l, known, record, gone),
                None => self.merge_absent(&uid, kind, known, record),
            }
        }
        let removed = std::mem::take(&mut self.removed);
        self.state.remove_entries(&removed, true);
    }

    /// Something that's in the state.
    fn merge_present(
        &mut self,
        uid: &str,
        kind: &str,
        l: Local,
        known: Option<Known>,
        record: Option<Record>,
        gone: &mut Vec<(String, Local)>,
    ) {
        let h = fields(&l.d);
        let edited = known.as_ref().is_none_or(|k| k.h != h);
        let Some(r) = record.filter(|r| newer(r, known.as_ref())) else {
            // Nothing new in the document: write what's new here.
            let current = self.out.doc.records.get(uid);
            if edited {
                let d = match (&known, current) {
                    (Some(k), Some(r)) if !r.deleted && !behind(Some(r), k) => combine(Some(&k.h), &l.d, &r.d),
                    _ => l.d.clone(),
                };
                self.write(uid, kind, d, false, self.stamp());
                self.know(uid, kind, &l, h, self.stamp());
            } else if let Some(k) = known
                && behind(current, &k)
            {
                self.write(uid, kind, l.d, false, (k.t, k.by));
            }
            return;
        };
        let stamp = (r.t, r.by.clone());
        if r.deleted {
            if edited || l.open || (kind == SESSION && self.needed.contains(uid)) {
                self.write(uid, kind, l.d.clone(), false, self.stamp());
                self.know(uid, kind, &l, h, self.stamp());
            } else if kind == SESSION {
                gone.push((uid.to_string(), l));
            } else {
                self.delete(kind, &l);
                self.know_deleted(uid, kind, stamp);
            }
            return;
        }
        let merged = combine(known.as_ref().map(|k| &k.h), &l.d, &r.d);
        if kind == TAB && l.open && text(&merged, "url") != text(&l.d, "url") {
            // The tab open here shows another page: it becomes a tab of its own.
            let own = self.new_uid();
            self.link(l.id, &own);
            self.write(&own, kind, l.d.clone(), false, self.stamp());
            self.know(&own, kind, &l, h, self.stamp());
            self.ids.remove(uid);
            self.base.known.remove(uid);
            return self.add(uid, kind, &r);
        }
        let mut l = l;
        if !same(&merged, &l.d) {
            match self.update(kind, &l, &merged) {
                Some(session) => l.s = session,
                None => return self.out.incomplete = true,
            }
        }
        let h = self.fields_now(kind, &l);
        if same(&merged, &r.d) {
            self.know(uid, kind, &l, h, stamp);
        } else {
            self.write(uid, kind, merged, false, self.stamp());
            self.know(uid, kind, &l, h, self.stamp());
        }
    }

    /// Something that isn't in the state (any more, or yet).
    fn merge_absent(&mut self, uid: &str, kind: &str, known: Option<Known>, record: Option<Record>) {
        if let Some(k) = known.as_ref().filter(|k| !k.deleted && self.unread(k)) {
            self.out.incomplete |= record.as_ref().is_some_and(|r| newer(r, Some(k))) || behind(record.as_ref(), k);
            return;
        }
        let needed = kind == SESSION && self.needed.contains(uid);
        match (record, known) {
            // New elsewhere, or changed there since it was deleted here.
            (Some(r), k) if !r.deleted && (needed || newer(&r, k.as_ref())) => self.add(uid, kind, &r),
            // Deleted there, but one of its tabs is new or changed.
            (Some(r), _) if r.deleted && needed => {
                let r = Record { deleted: false, t: self.tick, by: self.base.device.clone(), ..r };
                self.write(uid, kind, r.d.clone(), false, self.stamp());
                self.add(uid, kind, &r);
            }
            (Some(r), k) if r.deleted && newer(&r, k.as_ref()) => {
                if k.is_some() {
                    self.know_deleted(uid, kind, (r.t, r.by));
                }
            }
            // Deleted here. A session's record keeps its name, in case it's needed again.
            (r, Some(k)) if !k.deleted => {
                let d = r.filter(|_| kind == SESSION).map_or(Value::Null, |r| r.d);
                self.write(uid, kind, d, true, self.stamp());
                self.know_deleted(uid, kind, self.stamp());
            }
            (r, Some(k)) if behind(r.as_ref(), &k) => {
                let d = r.filter(|_| kind == SESSION).map_or(Value::Null, |r| r.d);
                self.write(uid, kind, d, true, (k.t, k.by));
            }
            _ => {}
        }
    }

    /// The local id a record's field refers to.
    fn local(&self, d: &Value, key: &str) -> Option<Id> {
        self.ids.get(d.get(key)?.as_str()?).copied()
    }

    /// The local session of a tab's or snapshot's record, if it's here with all its tabs.
    fn session_of(&self, d: &Value) -> Option<Id> {
        let id = self.local(d, "session")?;
        self.state.session(id).filter(|s| s.entries.hidden().is_none()).map(|s| s.id)
    }

    /// Adds a record of the document to the state.
    fn add(&mut self, uid: &str, kind: &str, r: &Record) {
        let d = &r.d;
        let mut session = 0;
        let id = match kind {
            SESSION => {
                let id = self.state.alloc_id();
                self.state.sessions.push(Session { id, name: text(d, "name"), created_at: number(d, "created"), ..Default::default() });
                Some(id)
            }
            TAB => {
                let Some(s) = self.session_of(d) else { return self.out.incomplete = true };
                session = s;
                let id = self.state.alloc_id();
                let mut e = TabEntry { id, ..Default::default() };
                set_tab(&mut e, d, self.local(d, "workspace"));
                self.state.session_mut(s).map(|s| s.entries.push(e)).map(|_| id)
            }
            SNAPSHOT => {
                let (Some(s), Some(tabs)) =
                    (self.local(d, "session"), self.bodies.get(uid).and_then(|b| serde_json::from_str::<Vec<Value>>(b).ok()))
                else {
                    return self.out.incomplete = true;
                };
                session = s;
                let id = self.state.alloc_id();
                let entries = tabs.iter().map(|t| {
                    let mut e = TabEntry { id: self.state.alloc_id(), ..Default::default() };
                    set_tab(&mut e, t, t.get("workspace").and_then(Value::as_str).and_then(|w| self.ids.get(w)).copied());
                    e
                });
                let mut snap = Snapshot {
                    id,
                    name: text(d, "name"),
                    created_at: number(d, "created"),
                    entries: entries.collect(),
                    ..Default::default()
                };
                snap.seal();
                self.state.session_mut(s).map(|s| {
                    s.snapshots.push(snap);
                    s.snapshots.sort_by(|a, b| a.created_at.total_cmp(&b.created_at));
                    id
                })
            }
            SETTINGS => Some(0),
            _ => {
                let id = self.state.alloc_id();
                self.put_rule(kind, id, d).then_some(id)
            }
        };
        // Unreadable (from another version): left alone.
        let Some(id) = id else { return };
        self.out.changed = true;
        self.link(id, uid);
        let l = Local { id, s: session, d: Value::Null, open: false };
        let h = self.fields_now(kind, &l);
        self.know(uid, kind, &l, h, (r.t, r.by.clone()));
    }

    /// Creates or replaces a workspace or a rule. Returns false if it can't be read.
    fn put_rule(&mut self, kind: &str, id: Id, d: &Value) -> bool {
        fn put<T: serde::de::DeserializeOwned>(list: &mut Vec<T>, id: Id, d: &Value, id_of: fn(&T) -> Id, keep: fn(&T, &mut T)) -> bool {
            let mut d = d.clone();
            if let Some(o) = d.as_object_mut() {
                o.insert("id".into(), json!(id));
            }
            let Ok(mut new) = serde_json::from_value::<T>(d) else { return false };
            match list.iter_mut().find(|x| id_of(x) == id) {
                Some(x) => {
                    keep(x, &mut new);
                    *x = new;
                }
                None => list.push(new),
            }
            true
        }
        self.out.rules_changed |= kind != SENT_TABS;
        let st = &mut *self.state;
        match kind {
            WORKSPACE => put(&mut st.workspaces, id, d, |x| x.id, |_, _| {}),
            AUTO_RULE => put(&mut st.auto_rules, id, d, |x| x.id, |_, _| {}),
            BLOCK_RULE => put(&mut st.block_rules, id, d, |x| x.id, |_, _| {}),
            SENT_TABS => put(&mut st.sent_tabs, id, d, |x| x.id, |_, _| {}),
            CLEANUP_RULE => put(&mut st.cleanup_rules, id, d, |x| x.id, |old, new| new.last_run = old.last_run),
            _ => false,
        }
    }

    /// Changes something to what was merged. Returns its session, or `None` if it can't be
    /// changed now.
    fn update(&mut self, kind: &str, l: &Local, d: &Value) -> Option<Id> {
        let mut session = l.s;
        match kind {
            SESSION => {
                let s = self.state.session_mut(l.id)?;
                s.name = text(d, "name");
                s.created_at = number(d, "created");
            }
            TAB => {
                session = self.session_of(d)?;
                let workspace = self.local(d, "workspace");
                if session != l.s {
                    self.state.move_entries(&[EntryRef { session: l.s, entry: l.id }], session).ok()?;
                }
                let entries = &mut self.state.session_mut(session)?.entries;
                let at = entries.position(l.id)?;
                entries.at(at).update(|e| set_tab(e, d, workspace));
            }
            // They don't change once taken.
            SNAPSHOT => {}
            SETTINGS => {
                let mut all = serde_json::to_value(&self.state.settings).ok()?;
                let into = all.as_object_mut()?;
                for (k, v) in d.as_object()?.iter().filter(|(k, _)| !LOCAL_SETTINGS.contains(&k.as_str())) {
                    into.insert(k.clone(), v.clone());
                }
                self.state.settings = serde_json::from_value::<Settings>(all).ok()?;
                if let Some(sites) = d.get("no_storage_sites") {
                    self.state.no_storage_sites = serde_json::from_value(sites.clone()).ok()?;
                }
                self.out.rules_changed = true;
            }
            _ => {
                if !self.put_rule(kind, l.id, d) {
                    return None;
                }
            }
        }
        self.out.changed = true;
        Some(session)
    }

    fn delete(&mut self, kind: &str, l: &Local) {
        let st = &mut *self.state;
        match kind {
            TAB => self.removed.push(EntryRef { session: l.s, entry: l.id }),
            SNAPSHOT => drop(st.delete_snapshot(l.s, l.id)),
            WORKSPACE => drop(st.delete_workspace(l.id)),
            AUTO_RULE => st.auto_rules.retain(|r| r.id != l.id),
            BLOCK_RULE => st.block_rules.retain(|r| r.id != l.id),
            SENT_TABS => st.sent_tabs.retain(|x| x.id != l.id),
            CLEANUP_RULE => st.cleanup_rules.retain(|r| r.id != l.id),
            _ => {}
        }
        self.out.changed = true;
        self.out.rules_changed |= !matches!(kind, TAB | SNAPSHOT | SENT_TABS);
    }

    /// Deletes a session deleted on another device, unless something is left in it.
    fn delete_session(&mut self, uid: &str, l: &Local) {
        let Some(s) = self.state.session(l.id) else { return };
        if s.entries.hidden().is_some() {
            return self.out.incomplete = true;
        }
        let left = !s.entries.is_empty() || s.snapshots.iter().any(is_kept);
        if !left && self.state.delete_session(l.id).is_ok() {
            let stamp = self.out.doc.records.get(uid).map(|r| (r.t, r.by.clone())).unwrap_or_else(|| self.stamp());
            self.know_deleted(uid, SESSION, stamp);
            self.out.changed = true;
        } else {
            self.write(uid, SESSION, l.d.clone(), false, self.stamp());
            self.know(uid, SESSION, l, fields(&l.d), self.stamp());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BrowserTab, TabId};
    use crate::workspace::Workspace;

    /// The hub: the document's text and version, and the snapshots' tabs.
    #[derive(Default)]
    struct Hub {
        doc: Option<String>,
        version: u32,
        objects: HashMap<String, String>,
    }

    struct Device {
        state: AppState,
        base: Base,
        next_tab: TabId,
        now: f64,
    }

    impl Device {
        fn new(id: &str) -> Self {
            let mut state = AppState::default();
            state.settings.sync.device_name = id.to_uppercase();
            let base = Base::resume(None, &mut state, "code", id);
            Self { state, base, next_tab: 1, now: 1000.0 }
        }

        /// As the background does, but nothing waits. Returns whether it wrote the document.
        fn sync(&mut self, hub: &mut Hub) -> bool {
            self.sync_with(hub, true)
        }

        fn sync_with(&mut self, hub: &mut Hub, reaches: bool) -> bool {
            self.now += 10.0;
            let doc = hub.doc.as_deref().map_or_else(Doc::default, |d| Doc::parse(d).unwrap());
            assert!(sessions_to_load(&self.state, &self.base, Some(&doc)).is_empty(), "everything is in memory here");
            let bodies = snapshots_to_fetch(&self.state, &self.base, &doc)
                .into_iter()
                .filter_map(|u| hub.objects.get(&u).cloned().map(|b| (u, b)))
                .collect();
            let out = merge(&mut self.state, self.base.clone(), doc, bodies, self.now);
            assert!(!out.incomplete);
            // The base is saved as JSON.
            self.base = serde_json::from_str(&serde_json::to_string(&out.base).unwrap()).unwrap();
            assert_eq!(self.base, out.base);
            assert!(!has_local_changes(&mut self.state, &self.base), "everything here is accounted for");
            if out.push && reaches {
                for (uid, session, snap) in &out.upload {
                    let snap = self.state.session(*session).unwrap().snapshot(*snap).unwrap();
                    hub.objects.insert(uid.clone(), snapshot_body(snap, &self.base));
                }
                out.remove.iter().for_each(|u| drop(hub.objects.remove(u)));
                hub.doc = Some(serde_json::to_string(&out.doc).unwrap());
                hub.version += 1;
            }
            out.push
        }

        fn open(&mut self, url: &str) -> TabId {
            self.now += 1.0;
            let id = self.next_tab;
            self.next_tab += 1;
            self.show(id, url);
            id
        }

        fn show(&mut self, id: TabId, url: &str) {
            let tab = BrowserTab { id, window_id: 1, url: url.into(), title: format!("Title of {url}"), ..Default::default() };
            self.state.on_tab_upsert(&tab, self.now);
        }

        fn find(&self, url: &str) -> Option<EntryRef> {
            let mut all = self.state.sessions.iter().flat_map(|s| s.entries.iter().map(move |e| (s.id, e)));
            all.find(|(_, e)| e.url == url).map(|(session, e)| EntryRef { session, entry: e.id })
        }

        fn entry(&self, url: &str) -> &TabEntry {
            self.state.entry(self.find(url).unwrap_or_else(|| panic!("no {url}"))).unwrap()
        }

        fn delete(&mut self, url: &str) {
            let r = self.find(url).unwrap();
            self.state.remove_entries(&[r], false);
        }

        fn session(&self, name: &str) -> Option<Id> {
            self.state.sessions.iter().find(|s| s.name == name).map(|s| s.id)
        }

        /// What should be the same on every device.
        fn view(&self) -> Vec<String> {
            let ws = |id: Option<Id>| id.and_then(|w| self.state.workspace(w)).map(|w| w.name.clone());
            let mut v = Vec::new();
            for s in &self.state.sessions {
                v.push(format!("session {}", s.name));
                v.extend(s.entries.iter().map(|e| format!("{}: {} {:?} {:?} {:?}", s.name, e.url, e.tags, e.group, ws(e.workspace))));
                v.extend(s.snapshots.iter().filter(|x| is_kept(x)).map(|x| format!("{}: snapshot {} {}", s.name, x.name, x.tabs)));
            }
            v.extend(self.state.workspaces.iter().map(|w| format!("workspace {}", w.name)));
            v.sort();
            v
        }
    }

    /// Syncs everyone until nobody has anything to write.
    fn settle(hub: &mut Hub, devices: &mut [&mut Device]) {
        for _ in 0..6 {
            let mut wrote = false;
            for d in devices.iter_mut() {
                wrote |= d.sync(hub);
            }
            if !wrote {
                for d in &devices[1..] {
                    assert_eq!(d.view(), devices[0].view(), "devices agree");
                }
                return;
            }
        }
        panic!("the devices keep writing");
    }

    fn pair() -> (Hub, Device, Device) {
        (Hub::default(), Device::new("a"), Device::new("b"))
    }

    #[test]
    fn devices_joining_keep_what_both_had() {
        let (mut hub, mut a, mut b) = pair();
        a.open("https://both.com/");
        a.open("https://a.com/");
        b.open("https://both.com/");
        b.open("https://b.com/");
        let (ra, rb) = (a.find("https://both.com/").unwrap(), b.find("https://both.com/").unwrap());
        a.state.tag_entries(&[ra], "from-a", true);
        b.state.tag_entries(&[rb], "from-b", true);
        for d in [&mut a, &mut b] {
            d.state.save_workspace(Workspace { name: "Work".into(), ..Default::default() }).unwrap();
        }
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert_eq!(a.state.sessions.len(), 1, "the sessions with the same name are one");
        assert_eq!(a.state.workspaces.len(), 1);
        assert_eq!(a.state.active().entries.len(), 3, "the page both had is there once");
        assert_eq!(a.entry("https://both.com/").tags.len(), 2);
        assert!(a.entry("https://a.com/").is_open() && !a.entry("https://b.com/").is_open(), "others' tabs are saved tabs");
        assert_eq!(a.state.sync_status.devices, ["A", "B"]);
    }

    #[test]
    fn edits_moves_and_deletions_travel() {
        let (mut hub, mut a, mut b) = pair();
        let one = a.open("https://one.com/");
        a.open("https://two.com/");
        settle(&mut hub, &mut [&mut a, &mut b]);
        let work = a.state.create_session("Work", 1.0);
        let ws = a.state.save_workspace(Workspace { name: "W".into(), ..Default::default() }).unwrap();
        let r = a.find("https://two.com/").unwrap();
        a.state.move_entries(&[r], work).unwrap();
        a.state.assign_workspace(&[EntryRef { session: work, entry: r.entry }], Some(ws)).unwrap();
        a.show(one, "https://one.com/next");
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert_eq!(b.find("https://two.com/").unwrap().session, b.session("Work").unwrap());
        assert!(b.find("https://one.com/").is_none() && b.find("https://one.com/next").is_some());
        // The tab is closed there: it goes here, as it does there.
        a.state.on_tab_removed(one, false, 5.0);
        a.state.rename_session(work, "Job").unwrap();
        a.state.delete_workspace(ws).unwrap();
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert!(b.find("https://one.com/next").is_none() && b.session("Job").is_some() && b.state.workspaces.is_empty());
        // A session deleted there goes here with its (saved) tabs.
        a.state.delete_session(work).unwrap();
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert!(b.session("Job").is_none() && b.find("https://two.com/").is_none());
    }

    #[test]
    fn different_fields_changed_on_both_sides_are_both_kept() {
        let (mut hub, mut a, mut b) = pair();
        a.open("https://x.com/");
        settle(&mut hub, &mut [&mut a, &mut b]);
        let (ra, rb) = (a.find("https://x.com/").unwrap(), b.find("https://x.com/").unwrap());
        a.state.tag_entries(&[ra], "t", true);
        b.state.set_group(&[rb], Some("G"));
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert!(a.entry("https://x.com/").tags.contains("t"));
        assert_eq!(a.entry("https://x.com/").group.as_deref(), Some("G"));
        // Removing a tag isn't undone by the other device's copy.
        a.state.tag_entries(&[ra], "t", false);
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert!(b.entry("https://x.com/").tags.is_empty());
    }

    #[test]
    fn edits_win_over_deletions_and_open_tabs_stay() {
        let (mut hub, mut a, mut b) = pair();
        for u in ["https://edited.com/", "https://open.com/", "https://plain.com/"] {
            a.open(u);
        }
        settle(&mut hub, &mut [&mut a, &mut b]);
        for u in ["https://edited.com/", "https://open.com/", "https://plain.com/"] {
            a.delete(u);
        }
        let r = b.find("https://edited.com/").unwrap();
        b.state.tag_entries(&[r], "keep", true);
        let r = b.find("https://open.com/").unwrap();
        let tab = BrowserTab { id: 50, window_id: 1, url: "https://open.com/".into(), title: "T".into(), ..Default::default() };
        b.state.link_tab(r, &tab, 2.0);
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert!(a.find("https://edited.com/").is_some() && a.find("https://open.com/").is_some());
        assert!(b.entry("https://open.com/").is_open());
        assert!(a.find("https://plain.com/").is_none() && b.find("https://plain.com/").is_none());
        // The other way: deleted here before the other device's edit arrived.
        let r = a.find("https://edited.com/").unwrap();
        a.state.set_group(&[r], Some("G"));
        a.sync(&mut hub);
        b.delete("https://edited.com/");
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert_eq!(b.entry("https://edited.com/").group.as_deref(), Some("G"));
    }

    #[test]
    fn a_page_open_on_both_devices_splits_when_one_navigates() {
        let (mut hub, mut a, mut b) = pair();
        let ta = a.open("https://x.com/");
        let tb = b.open("https://x.com/");
        settle(&mut hub, &mut [&mut a, &mut b]);
        a.show(ta, "https://x.com/2");
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert_eq!(b.state.entry_for_tab(tb).unwrap().url, "https://x.com/", "the open tab keeps its page");
        assert!(!b.entry("https://x.com/2").is_open());
        // Different titles of the same page don't go back and forth.
        b.show(tb, "https://x.com/3");
        a.show(ta, "https://x.com/4");
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert_eq!(a.state.active().entries.len(), 2);
    }

    #[test]
    fn counters_in_titles_and_tab_switches_are_not_changes() {
        let (mut hub, mut a, mut b) = pair();
        let t = a.open("https://mail.com/");
        settle(&mut hub, &mut [&mut a, &mut b]);
        a.state.on_tab_activated(t, 77.0);
        let tab = BrowserTab {
            id: t,
            window_id: 1,
            url: "https://mail.com/".into(),
            title: "(3) Title of https://mail.com/".into(),
            ..Default::default()
        };
        a.state.on_tab_upsert(&tab, 78.0);
        assert!(!has_local_changes(&mut a.state, &a.base));
        assert!(!a.sync(&mut hub));
    }

    #[test]
    fn a_session_deleted_elsewhere_stays_if_it_has_something_new() {
        let (mut hub, mut a, mut b) = pair();
        let work = a.state.create_session("Work", 1.0);
        a.state.import_urls(&["https://old.com/".into()], &crate::state::ImportTarget::Session(work), 1.0).unwrap();
        settle(&mut hub, &mut [&mut a, &mut b]);
        a.state.delete_session(work).unwrap();
        a.sync(&mut hub);
        let bw = b.session("Work").unwrap();
        b.state.import_urls(&["https://new.com/".into()], &crate::state::ImportTarget::Session(bw), 1.0).unwrap();
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert!(a.session("Work").is_some() && a.find("https://new.com/").is_some());
        assert!(a.find("https://old.com/").is_none());
        // The active session is never deleted from elsewhere.
        b.state.set_active(bw).unwrap();
        let aw = a.session("Work").unwrap();
        a.state.delete_session(aw).unwrap();
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert_eq!(b.state.active().name, "Work");
    }

    #[test]
    fn failed_writes_and_lost_hubs_lose_nothing() {
        let (mut hub, mut a, mut b) = pair();
        a.open("https://x.com/");
        a.open("https://y.com/");
        settle(&mut hub, &mut [&mut a, &mut b]);
        // An edit and a deletion that don't reach the hub.
        let r = a.find("https://x.com/").unwrap();
        a.state.tag_entries(&[r], "t", true);
        a.delete("https://y.com/");
        assert!(a.sync_with(&mut hub, false));
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert!(b.entry("https://x.com/").tags.contains("t") && b.find("https://y.com/").is_none());
        // The hub is reset: nobody takes that for deletions.
        let before = a.view();
        hub = Hub::default();
        settle(&mut hub, &mut [&mut b, &mut a]);
        assert_eq!(a.view(), before);
        // A device whose data is lost joins again: nothing is deleted elsewhere.
        a.state = AppState::default();
        a.base = Base::resume(Some(a.base.clone()), &mut a.state, "code", "a2");
        assert!(a.base.known.is_empty());
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert_eq!(b.view(), before);
    }

    #[test]
    fn kept_snapshots_travel_with_their_tabs() {
        let (mut hub, mut a, mut b) = pair();
        a.open("https://x.com/");
        let ws = a.state.save_workspace(Workspace { name: "W".into(), ..Default::default() }).unwrap();
        let r = a.find("https://x.com/").unwrap();
        a.state.assign_workspace(&[r], Some(ws)).unwrap();
        let sid = a.state.active_session;
        let snap = a.state.create_snapshot(sid, "v1", false, 5.0).unwrap();
        a.state.create_snapshot(sid, "auto", true, 6.0).unwrap();
        settle(&mut hub, &mut [&mut a, &mut b]);
        let got = &b.state.active().snapshots;
        assert_eq!(got.len(), 1, "automatic ones stay each device's own");
        assert_eq!((got[0].entries[0].url.as_str(), got[0].entries[0].workspace), ("https://x.com/", Some(b.state.workspaces[0].id)));
        a.state.delete_snapshot(sid, snap).unwrap();
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert!(b.state.active().snapshots.is_empty() && hub.objects.is_empty());
    }

    #[test]
    fn settings_are_synced_only_if_asked_and_never_secrets() {
        let (mut hub, mut a, mut b) = pair();
        a.state.settings.prevent_duplicates = true;
        a.state.settings.ai.providers.push(crate::ai::AiProvider { api_key: "sk-secret".into(), ..Default::default() });
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert!(!b.state.settings.prevent_duplicates);
        a.state.settings.sync.settings = true;
        a.state.settings.sync.code = "the-code".into();
        a.state.no_storage_sites = vec!["ads.com".into()];
        a.sync(&mut hub);
        b.state.settings.sync.settings = true;
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert!(b.state.settings.prevent_duplicates);
        assert_eq!(b.state.no_storage_sites, ["ads.com"]);
        assert!(b.state.settings.ai.providers.is_empty() && b.state.settings.sync.code.is_empty());
        let doc = hub.doc.clone().unwrap();
        assert!(!doc.contains("sk-secret") && !doc.contains("the-code"));
        // A setting turned off travels too (false isn't "missing").
        b.state.settings.auto_add_tabs = false;
        b.state.settings.prevent_duplicates = false;
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert!(!a.state.settings.auto_add_tabs && !a.state.settings.prevent_duplicates);
        // Turning a category off isn't deleting it.
        a.state.settings.sync.settings = false;
        a.state.settings.sync.snapshots = false;
        assert!(!a.sync(&mut hub));
    }

    #[test]
    fn inactive_sessions_left_in_the_database_are_not_deletions() {
        let (mut hub, mut a, mut b) = pair();
        let work = a.state.create_session("Work", 1.0);
        a.state.import_urls(&["https://w.com/".into()], &crate::state::ImportTarget::Session(work), 1.0).unwrap();
        crate::persist::plan_full(&mut a.state, &mut HashSet::new(), 1);
        a.sync(&mut hub);
        a.base.note_revisions(&a.state);
        crate::persist::evict_inactive(&mut a.state);
        assert!(!has_local_changes(&mut a.state, &a.base));
        assert!(!a.sync(&mut hub));
        // Changed elsewhere: it has to be read back first; without it nothing is lost.
        b.sync(&mut hub);
        let r = b.find("https://w.com/").unwrap();
        b.state.tag_entries(&[r], "t", true);
        b.sync(&mut hub);
        let doc = Doc::parse(hub.doc.as_deref().unwrap()).unwrap();
        assert_eq!(sessions_to_load(&a.state, &a.base, Some(&doc)), [work]);
        let out = merge(&mut a.state, a.base.clone(), doc, HashMap::new(), 9999.0);
        assert!(out.incomplete && !out.push);
        // A reset hub needs its tabs again.
        assert_eq!(sessions_to_load(&a.state, &a.base, Some(&Doc::default())), [work]);
    }

    #[test]
    fn unknown_and_broken_records_are_left_alone() {
        let (mut hub, mut a, _) = pair();
        a.open("https://x.com/");
        a.sync(&mut hub);
        let mut doc = Doc::parse(hub.doc.as_deref().unwrap()).unwrap();
        let rec = |k: &str, d: Value| Record { k: k.into(), t: u64::MAX, by: "z".into(), deleted: false, d };
        doc.records.insert("z-1".into(), rec("hologram", json!({ "a": 1 })));
        doc.records.insert("z-2".into(), rec(WORKSPACE, json!({ "name": 5 })));
        doc.records.insert("z-3".into(), rec(SESSION, Value::Null));
        doc.records.insert("z-4".into(), rec(TAB, json!([1, 2])));
        doc.records.insert("z-5".into(), rec(AUTO_RULE, json!("x")));
        a.state.settings.sync.settings = true;
        doc.records.insert(SETTINGS.into(), rec(SETTINGS, json!({ "auto_add_tabs": "maybe" })));
        let out = merge(&mut a.state, a.base.clone(), doc.clone(), HashMap::new(), f64::NAN);
        assert_eq!(out.doc.records["z-1"], doc.records["z-1"]);
        assert_eq!(out.doc.records["z-2"], doc.records["z-2"]);
        assert!(a.state.settings.auto_add_tabs && a.find("https://x.com/").is_some());
        assert!(Doc::parse(r#"{"version":99}"#).is_err() && Doc::parse("[").is_err());
    }

    /// Random changes on three devices, syncing at random times and sometimes failing to
    /// write: they always end up the same, and tabs open somewhere are never lost.
    #[test]
    fn random_histories_converge() {
        // Side by side: independent, and the slowest test here.
        std::thread::scope(|scope| {
            for part in 0..6u64 {
                scope.spawn(move || (1..=150).filter(|s| s % 6 == part).for_each(random_history));
            }
        });
    }

    fn random_history(seed: u64) {
        let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut rnd = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 20) as usize % n
        };
        let mut hub = Hub::default();
        let mut devices = [Device::new("a"), Device::new("b"), Device::new("c")];
        for step in 0..60 {
            let d = &mut devices[rnd(3)];
            let sessions: Vec<Id> = d.state.sessions.iter().map(|s| s.id).collect();
            let session = sessions[rnd(sessions.len())];
            let tabs: Vec<EntryRef> =
                d.state.sessions.iter().flat_map(|s| s.entries.iter().map(move |e| EntryRef { session: s.id, entry: e.id })).collect();
            let tab = (!tabs.is_empty()).then(|| tabs[rnd(tabs.len())]);
            match (rnd(13), tab) {
                (0 | 1, _) => drop(d.open(&format!("https://{}.com/", rnd(12)))),
                (2, Some(r)) => match d.state.entry(r).and_then(|e| e.tab_id) {
                    Some(t) => d.show(t, &format!("https://{}.com/", rnd(12))),
                    None => {
                        let url = d.state.entry(r).unwrap().url.clone();
                        let id = 1000 + step;
                        d.state.link_tab(r, &BrowserTab { id, window_id: 1, url, ..Default::default() }, 1.0);
                    }
                },
                (3, Some(r)) => drop(d.state.remove_entries(&[r], false)),
                (4, Some(r)) => drop(d.state.tag_entries(&[r], ["x", "y"][rnd(2)], rnd(2) == 0)),
                (5, Some(r)) => drop(d.state.move_entries(&[r], session)),
                (6, _) => drop(d.state.create_session(["S", "T"][rnd(2)], 1.0)),
                (7, _) => drop(d.state.delete_session(session)),
                (8, _) => drop(d.state.set_active(session)),
                (9, Some(r)) => {
                    let ws = d.state.save_workspace(Workspace { name: format!("W{}", rnd(3)), ..Default::default() }).unwrap();
                    d.state.assign_workspace(&[r], Some(ws)).unwrap();
                }
                (10, _) => drop(d.state.create_snapshot(session, "s", false, step as f64)),
                _ => {
                    let reaches = rnd(4) != 0;
                    d.sync_with(&mut hub, reaches);
                }
            }
        }
        let open: Vec<Vec<(TabId, String)>> = devices
            .iter()
            .map(|d| d.state.sessions.iter().flat_map(|s| &s.entries).filter_map(|e| Some((e.tab_id?, e.url.clone()))).collect())
            .collect();
        let [a, b, c] = &mut devices;
        settle(&mut hub, &mut [a, b, c]);
        for (d, open) in devices.iter().zip(open) {
            for (t, url) in open {
                assert_eq!(d.state.entry_for_tab(t).map(|e| e.url.clone()), Some(url), "seed {seed}: open tabs are untouched");
            }
        }
    }

    #[test]
    fn restore_tabs_are_sent_by_hand_and_leave_the_others_own_alone() {
        let (mut hub, mut a, mut b) = pair();
        for u in ["https://one.com/", "https://two.com/", "about:config"] {
            a.open(u);
        }
        let asleep = a.open("https://asleep.com/");
        a.state.mark_discarded(&[asleep], 2.0);
        a.state.reconcile(&[], 3.0); // the browser quit
        a.open("https://now.com/");
        b.open("https://own.com/");
        b.open("https://two.com/");
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert!(b.state.sent_tabs.is_empty(), "nothing is sent by itself");

        let set = restore_set(a.state.active());
        let got: Vec<_> = set.iter().map(|t| (t.url.as_str(), t.loaded)).collect();
        assert_eq!(
            got,
            [("https://one.com/", true), ("https://two.com/", true), ("https://asleep.com/", false), ("https://now.com/", true)]
        );
        let session = a.base.uid_ids().find(|(_, k)| k.k == SESSION).unwrap().0.clone();
        let new = |body: &str| SentTabs {
            device: "a".into(),
            from: "A".into(),
            session: session.clone(),
            session_name: "Default".into(),
            tabs: 4,
            body: body.into(),
            ..Default::default()
        };
        assert_eq!(put_sent(&mut a.state, new("s-1")), None);
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert_eq!(put_sent(&mut a.state, new("s-2")).as_deref(), Some("s-1"), "sent again: replaced");
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert_eq!(b.state.sent_tabs.len(), 1);
        assert_eq!(b.state.sent_tabs[0].body, "s-2");

        // Closed on A since: it's still in the set, and comes back when that's opened.
        a.delete("https://one.com/");
        settle(&mut hub, &mut [&mut a, &mut b]);
        let own = b.state.active().last_closed.clone();
        let target = sent_session(&b.state, Some(&b.base), &b.state.sent_tabs[0].clone()).unwrap();
        let twice: Vec<SentTab> = set.iter().chain(&set).cloned().collect();
        let ids = prepare_sent(&mut b.state, target, &twice, 9.0).unwrap();
        let s = b.state.active();
        let opened: Vec<_> = ids.iter().map(|id| s.entry(*id).unwrap()).map(|e| (e.url.as_str(), e.closed_loaded)).collect();
        assert_eq!(opened, [("https://one.com/", true), ("https://asleep.com/", false), ("https://now.com/", true)], "not the open one");
        assert_eq!(b.entry("https://one.com/").title, "Title of https://one.com/");
        assert_eq!(s.last_closed, own);

        // Removed on one device: gone on both.
        b.state.sent_tabs.clear();
        settle(&mut hub, &mut [&mut a, &mut b]);
        assert!(a.state.sent_tabs.is_empty());
        // A session not synced here is found by name, or not at all.
        let other = SentTabs { session: "x-1".into(), session_name: "Nope".into(), ..Default::default() };
        assert_eq!(sent_session(&b.state, Some(&b.base), &other), None);
    }

    #[test]
    fn codes_and_addresses() {
        let code = new_code(&(0..20).collect::<Vec<u8>>()).unwrap();
        assert_eq!(code.len(), 36 + 8);
        let secret = parse_code(&code).unwrap();
        assert_eq!(secret.len(), 32);
        assert_eq!(parse_code(&format!(" {} ", code.to_lowercase().replace('-', " "))).unwrap(), secret);
        let last = if code.starts_with('Z') { "Y" } else { "Z" };
        assert!(parse_code(&format!("{last}{}", &code[1..])).is_err(), "typos are noticed");
        for bad in ["", "abc", "é", "UUUU", &code[..20]] {
            assert!(parse_code(bad).is_err());
        }
        assert!(new_code(&[1, 2]).is_err());

        let ok = |t: &str| hub_url(t).unwrap();
        assert_eq!(ok(" 192.168.1.20 "), "http://192.168.1.20:47615");
        assert_eq!(ok("nas.local:8080/x"), "http://nas.local:8080");
        assert_eq!(ok("https://hub.example.com/"), "https://hub.example.com");
        assert_eq!(ok("[fe80::1]"), "http://[fe80::1]:47615");
        assert_eq!(ok("http://[fe80::1]:99"), "http://[fe80::1]:99");
        for bad in ["", "ftp://x", "http://", "a b", "u@h", "h:0", "h:99999", "h:", ":80", "[::1]x", "fe80::1"] {
            assert!(hub_url(bad).is_err(), "{bad}");
        }
    }
}
