//! Pure state transitions on [`AppState`]: tab tracking, reconciliation and edits.
//! The background script drives these from browser events; they never touch the browser.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::model::{AppState, AutoRule, BrowserTab, EntryRef, Id, Session, Snapshot, TabEntry, TabId};
use crate::pattern::CompiledPattern;
use crate::url;
use crate::workspace::Placer;

const MAX_CLEANUP_LOG: usize = 20;
/// Windows remembered as closing (see `AppState::closing_windows`).
const MAX_CLOSING_WINDOWS: usize = 16;

/// How a snapshot is brought back.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreMode {
    /// The session's tab list becomes the snapshot (the current list is snapshotted first).
    Replace,
    /// Add the snapshot's tabs that are not in the session yet.
    Merge,
    /// Create a new session from the snapshot.
    NewSession,
}

/// Where imported URLs go.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum ImportTarget {
    Session(Id),
    NewSession(String),
}

/// The enabled auto rules, compiled once for a batch of entries.
struct AutoRules {
    rules: Vec<(CompiledPattern, BTreeSet<String>, Option<String>)>,
}

impl AutoRules {
    fn new(rules: &[AutoRule]) -> Self {
        let rules =
            rules.iter().filter(|r| r.enabled).filter_map(|r| Some((r.pattern.compile().ok()?, r.tags.clone(), r.group.clone()))).collect();
        Self { rules }
    }

    fn apply(&self, e: &mut TabEntry) {
        if self.rules.is_empty() {
            return;
        }
        let host = e.host();
        for (p, tags, group) in &self.rules {
            if p.matches(&host, &e.url) {
                e.tags.extend(tags.iter().cloned());
                if e.group.is_none() {
                    e.group = group.clone();
                }
            }
        }
    }
}

/// Whether a URL should be tracked in sessions.
pub fn trackable(u: &str, ignore_internal: bool) -> bool {
    if u.is_empty() || u == "about:blank" {
        return false;
    }
    !ignore_internal || matches!(url::scheme(u).as_str(), "http" | "https" | "file" | "ftp")
}

impl AppState {
    /// Fix up invariants after loading from storage.
    pub fn normalize(&mut self) {
        // Favicons aren't kept any more (they were never shown); drop the ones saved before.
        for s in &mut self.sessions {
            for e in s.snapshots.iter_mut().flat_map(|x| x.entries.iter_mut()) {
                e.fav_icon_url = None;
            }
            // Snapshots saved before they described themselves (tab count, fingerprint).
            for snap in s.snapshots.iter_mut().filter(|x| x.tabs != x.entries.len() && !x.entries.is_empty()) {
                snap.seal();
            }
            // Only tabs that have one change (and get saved again).
            for mut e in s.entries.iter_mut().filter(|e| e.fav_icon_url.is_some()) {
                e.fav_icon_url = None;
            }
        }
        if self.sessions.is_empty() {
            *self = AppState { settings: self.settings.clone(), ..AppState::default() };
        }
        if self.session(self.active_session).is_none() {
            self.active_session = self.sessions[0].id;
        }
        let max_id = self
            .sessions
            .iter()
            .flat_map(|s| std::iter::once(s.id).chain(s.entries.iter().map(|e| e.id)))
            .chain(self.sessions.iter().flat_map(|s| s.snapshots.iter().map(|x| x.id)))
            .chain(self.auto_rules.iter().map(|r| r.id))
            .chain(self.cleanup_rules.iter().map(|r| r.id))
            .chain(self.workspaces.iter().map(|w| w.id))
            .chain(self.block_rules.iter().map(|r| r.id))
            .chain(self.sent_tabs.iter().map(|x| x.id))
            .max()
            .unwrap_or(0);
        self.next_id = self.next_id.max(max_id + 1);
        self.drop_dangling_workspaces();
        // Sessions saved before last open tabs were recorded: the tabs that were open when
        // the state was last saved (before the browser quit) start their first generation.
        if self.settings.tracking.last_closed {
            let ids: Vec<Id> =
                self.sessions.iter().filter(|s| s.last_closed.is_empty() && s.entries.iter().any(|e| e.is_open())).map(|s| s.id).collect();
            for id in ids {
                self.renew_last_closed(id);
            }
        }
    }

    /// The time to record tab state changes at, if they're recorded.
    fn tab_time(&self, now: f64) -> Option<f64> {
        self.settings.tracking.tab_times.then_some(now)
    }

    /// The session's current `last_closed` generation (made if it has none yet), or empty
    /// when last opened tabs aren't recorded.
    fn generation(&mut self, session: Id) -> String {
        if !self.settings.tracking.last_closed || self.session(session).is_none() {
            return String::new();
        }
        if self.session(session).is_some_and(|s| s.last_closed.is_empty()) {
            let token = format!("g{}", self.alloc_id());
            self.session_mut(session).expect("checked").last_closed = token;
        }
        self.session(session).map(|s| s.last_closed.clone()).unwrap_or_default()
    }

    /// Starts a new `last_closed` generation in a session (its tabs were restored): its open
    /// tabs join it, and the closed tabs of the previous one stop being its last opened tabs.
    pub fn renew_last_closed(&mut self, session: Id) {
        if !self.settings.tracking.last_closed || self.session(session).is_none() {
            return;
        }
        let token = format!("g{}", self.alloc_id());
        let s = self.session_mut(session).expect("checked");
        s.last_closed = token.clone();
        for mut e in s.entries.iter_mut().filter(|e| e.is_open()) {
            e.last_closed = token.clone();
        }
    }

    /// The closed entries that were open when the session's tabs were last closed.
    pub fn last_closed_refs(&self, session: Id) -> Vec<EntryRef> {
        self.session(session).map(|s| s.last_closed_entries().map(|e| EntryRef { session, entry: e.id }).collect()).unwrap_or_default()
    }

    /// Whether a tab closing with its window stays saved: other tabs of its window close
    /// with it. Closing the last tab of a window by hand closes the window too (browsers
    /// report that as the window closing), but it's closing a tab: it is removed.
    fn closes_with_window(&mut self, r: EntryRef) -> bool {
        let Some(window) = self.entry(r).and_then(|e| e.window_id) else { return true };
        if self.closing_windows.contains(&window) {
            return true;
        }
        let others = self.sessions.iter().flat_map(|s| &s.entries).any(|e| e.is_open() && e.window_id == Some(window) && e.id != r.entry);
        if others {
            self.closing_windows.push(window);
            if self.closing_windows.len() > MAX_CLOSING_WINDOWS {
                self.closing_windows.remove(0);
            }
        }
        others
    }

    /// The entry linked to a browser tab. O(sessions), not O(tabs): see `entries.rs`.
    pub fn locate_tab(&self, tab_id: TabId) -> Option<EntryRef> {
        self.sessions.iter().find_map(|s| s.entries.position_of_tab(tab_id).map(|p| EntryRef { session: s.id, entry: s.entries[p].id }))
    }

    pub fn entry(&self, r: EntryRef) -> Option<&TabEntry> {
        self.session(r.session)?.entry(r.entry)
    }

    pub fn entry_mut(&mut self, r: EntryRef) -> Option<&mut TabEntry> {
        self.session_mut(r.session)?.entry_mut(r.entry)
    }

    pub fn entry_for_tab(&self, tab_id: TabId) -> Option<&TabEntry> {
        self.locate_tab(tab_id).and_then(|r| self.entry(r))
    }

    /// The entry of each open tab ([`AppState::entry_for_tab`] for all of them at once),
    /// for code that looks up many tabs.
    pub fn entries_by_tab(&self) -> HashMap<TabId, &TabEntry> {
        let mut map = HashMap::new();
        for e in self.sessions.iter().flat_map(|s| &s.entries) {
            if let Some(t) = e.tab_id {
                map.entry(t).or_insert(e);
            }
        }
        map
    }

    /// Applies enabled auto rules (tags + group if none) to an entry.
    fn apply_auto_rules(&self, e: &mut TabEntry) {
        AutoRules::new(&self.auto_rules).apply(e);
    }

    /// Applies auto rules to every entry (after rules change). Returns true if anything changed.
    pub fn apply_auto_rules_all(&mut self) -> bool {
        let rules = AutoRules::new(&self.auto_rules);
        let mut changed = false;
        for s in &mut self.sessions {
            for mut e in s.entries.iter_mut() {
                changed |= e.update(|e| rules.apply(e));
            }
        }
        changed
    }

    /// A browser tab was created or updated. Returns true if state changed.
    pub fn on_tab_upsert(&mut self, tab: &BrowserTab, now: f64) -> bool {
        if self.ignored_tab_ids.contains(&tab.id) {
            return false;
        }
        if let Some(r) = self.locate_tab(tab.id) {
            let mut e = self.entry(r).cloned().expect("located");
            let before = e.clone();
            let url_changed = !tab.url.is_empty() && e.url != tab.url;
            if !tab.url.is_empty() {
                e.url = tab.url.clone();
            }
            if !tab.title.is_empty() {
                e.title = tab.title.clone();
            }
            e.pinned = tab.pinned;
            e.discarded = tab.discarded;
            e.window_id = Some(tab.window_id);
            if tab.active && self.settings.tracking.last_used {
                e.last_accessed = e.last_accessed.max(now);
            }
            let group_changed = e.browser_group != tab.group_title;
            e.browser_group = tab.group_title.clone();
            if url_changed {
                self.apply_auto_rules(&mut e);
            }
            if group_changed {
                self.follow_native_group(&mut e, before.browser_group.as_deref(), before.window_id, false);
            }
            if url_changed || group_changed {
                self.place_entry(&mut e);
            }
            e.stamp(before.is_open(), before.is_loaded(), self.tab_time(now));
            let changed = e != before;
            // Unchanged (frequent: loading, favicons, titles set again): nothing to save.
            if changed {
                *self.entry_mut(r).expect("located") = e;
            }
            return changed;
        }
        if !self.settings.auto_add_tabs || !trackable(&tab.url, self.settings.ignore_internal_urls) {
            return false;
        }
        let id = self.alloc_id();
        let mut e = entry_from_tab(id, tab, now);
        if !self.settings.tracking.tab_times {
            (e.opened_at, e.loaded_at) = (0.0, 0.0);
        }
        if !self.settings.tracking.last_used {
            e.last_accessed = 0.0;
        }
        self.apply_auto_rules(&mut e);
        if let Some(w) = self.pending_workspace.remove(&tab.id) {
            e.workspace = Some(w);
            e.workspace_manual = true;
        } else {
            self.follow_native_group(&mut e, None, None, true);
        }
        self.place_entry(&mut e);
        if e.workspace.is_none() && self.settings.browser_ui.new_tabs_join_active {
            e.workspace = self.active_workspace;
        }
        let active = self.active_session;
        e.last_closed = self.generation(active);
        match self.session_mut(active) {
            Some(s) => s.entries.push(e),
            None => return false,
        }
        true
    }

    /// A browser tab was closed.
    pub fn on_tab_removed(&mut self, tab_id: TabId, window_closing: bool, now: f64) -> bool {
        self.ignored_tab_ids.remove(&tab_id);
        let media = self.media.forget_tab(tab_id) | self.pending_workspace.remove(&tab_id).is_some();
        let Some(r) = self.locate_tab(tab_id) else { return media };
        if window_closing && self.settings.keep_tabs_on_window_close && self.closes_with_window(r) {
            let t = self.tab_time(now);
            keep_closed(self.entry_mut(r).expect("located"), t);
        } else if let Some(s) = self.session_mut(r.session) {
            s.entries.retain(|e| e.id != r.entry);
        }
        true
    }

    pub fn on_tab_activated(&mut self, tab_id: TabId, now: f64) -> bool {
        match self.locate_tab(tab_id) {
            Some(r) => {
                let record = self.settings.tracking.last_used;
                if record {
                    self.entry_mut(r).expect("located").last_accessed = now;
                }
                // The current workspace follows the tab in use.
                let workspace = self.entry(r).expect("located").workspace;
                let before = self.active_workspace;
                if workspace.is_some() {
                    self.active_workspace = workspace;
                }
                record || self.active_workspace != before
            }
            None => false,
        }
    }

    /// The browser replaced a tab (e.g. after discarding in Chromium).
    pub fn on_tab_replaced(&mut self, added: TabId, removed: TabId) -> bool {
        if self.ignored_tab_ids.remove(&removed) {
            self.ignored_tab_ids.insert(added);
        }
        self.media.replace_tab(added, removed);
        if let Some(w) = self.pending_workspace.remove(&removed) {
            self.pending_workspace.insert(added, w);
        }
        match self.locate_tab(removed) {
            Some(r) => {
                self.entry_mut(r).expect("located").tab_id = Some(added);
                true
            }
            None => false,
        }
    }

    /// Links a tab we opened for an entry.
    pub fn link_tab(&mut self, r: EntryRef, tab: &BrowserTab, now: f64) {
        // If the creation event already auto-added this tab as a new entry, drop that duplicate.
        if let Some(dup) = self.locate_tab(tab.id)
            && dup != r
            && let Some(s) = self.session_mut(dup.session)
        {
            s.entries.retain(|e| e.id != dup.entry);
        }
        let (t, generation) = (self.tab_time(now), self.generation(r.session));
        if let Some(e) = self.entry_mut(r) {
            let (was_open, was_loaded) = (e.is_open(), e.is_loaded());
            e.tab_id = Some(tab.id);
            e.window_id = Some(tab.window_id);
            e.discarded = tab.discarded;
            e.browser_group = tab.group_title.clone();
            e.last_closed = generation;
            e.stamp(was_open, was_loaded, t);
        }
    }

    /// Re-links sessions to the currently open tabs (startup / service worker wake-up).
    /// Tabs are matched by id first (extension reload), then by URL (browser restart).
    pub fn reconcile(&mut self, tabs: &[BrowserTab], now: f64) {
        let by_id: std::collections::HashMap<TabId, &BrowserTab> = tabs.iter().map(|t| (t.id, t)).collect();
        let mut linked: HashSet<TabId> = HashSet::new();
        let time = self.tab_time(now);
        for s in &mut self.sessions {
            for mut e in s.entries.iter_mut() {
                if let Some(id) = e.tab_id {
                    let was_loaded = e.is_loaded();
                    match by_id.get(&id) {
                        Some(t) if t.url == e.url && !linked.contains(&id) => {
                            linked.insert(id);
                            // Still open (the extension restarted): usually nothing changed,
                            // and then nothing is saved again.
                            e.update(|e| {
                                e.discarded = t.discarded;
                                e.browser_group = t.group_title.clone();
                                e.stamp(true, was_loaded, time);
                            });
                        }
                        _ => keep_closed(&mut e, time),
                    }
                }
            }
        }
        let open: BTreeSet<TabId> = tabs.iter().map(|t| t.id).collect();
        self.ignored_tab_ids.retain(|id| open.contains(id));
        self.media.retain_open(&open);
        self.pending_workspace.retain(|id, _| open.contains(id));

        for t in tabs {
            if linked.contains(&t.id) || self.ignored_tab_ids.contains(&t.id) {
                continue;
            }
            if !self.link_by_url(t, now) {
                self.on_tab_upsert(t, now);
            }
        }
    }

    /// Links a not yet tracked tab to an unlinked entry with the same URL, preferring the
    /// active session (a tab the browser restored after a restart). Returns true if linked.
    pub fn link_by_url(&mut self, t: &BrowserTab, now: f64) -> bool {
        if t.url.is_empty() || self.locate_tab(t.id).is_some() || self.ignored_tab_ids.contains(&t.id) {
            return false;
        }
        let active = self.active_session;
        let order = self
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| s.id == active)
            .chain(self.sessions.iter().enumerate().filter(|(_, s)| s.id != active))
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        let found = order
            .into_iter()
            .find_map(|si| self.sessions[si].entries.iter().position(|e| e.tab_id.is_none() && e.url == t.url).map(|ei| (si, ei)));
        let Some((si, ei)) = found else { return false };
        let (time, generation) = (self.tab_time(now), self.generation(self.sessions[si].id));
        let e = self.sessions[si].entries.at_mut(ei);
        e.tab_id = Some(t.id);
        e.window_id = Some(t.window_id);
        e.discarded = t.discarded;
        e.browser_group = t.group_title.clone();
        e.last_closed = generation;
        e.stamp(false, false, time);
        true
    }

    // ---- user edits ----

    pub fn create_session(&mut self, name: &str, now: f64) -> Id {
        let id = self.alloc_id();
        let name = if name.trim().is_empty() { format!("Session {id}") } else { name.trim().to_string() };
        self.sessions.push(Session { id, name, created_at: now, ..Default::default() });
        id
    }

    pub fn rename_session(&mut self, id: Id, name: &str) -> Result<(), String> {
        let s = self.session_mut(id).ok_or("no such session")?;
        if name.trim().is_empty() {
            return Err("name cannot be empty".into());
        }
        s.name = name.trim().to_string();
        Ok(())
    }

    /// Deletes a session; returns the open tab ids it contained.
    pub fn delete_session(&mut self, id: Id) -> Result<Vec<TabId>, String> {
        if self.sessions.len() <= 1 {
            return Err("cannot delete the last session".into());
        }
        let idx = self.sessions.iter().position(|s| s.id == id).ok_or("no such session")?;
        let s = self.sessions.remove(idx);
        if self.active_session == id {
            self.active_session = self.sessions[0].id;
        }
        let open: Vec<TabId> = s.entries.iter().filter_map(|e| e.tab_id).collect();
        // Keep those tabs out of the newly active session unless the user re-adds them.
        self.ignored_tab_ids.extend(open.iter().copied());
        Ok(open)
    }

    /// Makes a session active. Its tabs are NOT opened; new tabs will be added to it.
    pub fn set_active(&mut self, id: Id) -> Result<(), String> {
        self.session(id).ok_or("no such session")?;
        self.active_session = id;
        Ok(())
    }

    /// Removes entries; returns the open tab ids of removed entries. Unless those tabs get
    /// closed, they are ignored so they don't get re-added automatically.
    pub fn remove_entries(&mut self, refs: &[EntryRef], ignore_open: bool) -> Vec<TabId> {
        let open: Vec<TabId> = self.take_entries(refs).into_iter().filter_map(|e| e.tab_id).collect();
        if ignore_open {
            self.ignored_tab_ids.extend(open.iter().copied());
        }
        open
    }

    /// Takes entries out of their sessions, in the order of `refs`: one pass over each session
    /// involved (O(tabs of those sessions)), not one per entry.
    fn take_entries(&mut self, refs: &[EntryRef]) -> Vec<TabEntry> {
        let mut by_session: HashMap<Id, HashSet<Id>> = HashMap::new();
        for r in refs {
            by_session.entry(r.session).or_default().insert(r.entry);
        }
        let mut taken: HashMap<Id, TabEntry> = HashMap::new();
        for (sid, ids) in by_session {
            if let Some(s) = self.session_mut(sid) {
                taken.extend(s.entries.retain(|e| !ids.contains(&e.id)).into_iter().map(|e| (e.id, e)));
            }
        }
        refs.iter().filter_map(|r| taken.remove(&r.entry)).collect()
    }

    /// Closes entries' tabs but keeps the entries, as saved (closed) tabs in their session
    /// and workspace. Returns the tab ids to close; their removal is then not news.
    pub fn close_entries(&mut self, refs: &[EntryRef], now: f64) -> Vec<TabId> {
        let mut tabs = Vec::new();
        let time = self.tab_time(now);
        for r in refs {
            if let Some(e) = self.entry_mut(*r)
                && let Some(t) = e.tab_id
            {
                keep_closed(e, time);
                // Closed by hand: not one of the tabs to restore.
                e.last_closed.clear();
                tabs.push(t);
            }
        }
        tabs
    }

    pub fn tag_entries(&mut self, refs: &[EntryRef], tag: &str, add: bool) -> usize {
        let tag = tag.trim();
        if tag.is_empty() {
            return 0;
        }
        let mut n = 0;
        for r in refs {
            if let Some(e) = self.entry_mut(*r) {
                let changed = if add { e.tags.insert(tag.to_string()) } else { e.tags.remove(tag) };
                n += changed as usize;
            }
        }
        self.auto_place(Some(refs), false);
        n
    }

    pub fn set_group(&mut self, refs: &[EntryRef], group: Option<&str>) -> usize {
        let group = group.map(str::trim).filter(|g| !g.is_empty()).map(String::from);
        let mut n = 0;
        for r in refs {
            if let Some(e) = self.entry_mut(*r) {
                n += (e.group != group) as usize;
                e.group = group.clone();
            }
        }
        self.auto_place(Some(refs), false);
        n
    }

    pub fn move_entries(&mut self, refs: &[EntryRef], target: Id) -> Result<usize, String> {
        self.session(target).ok_or("no such session")?;
        let from: Vec<EntryRef> = refs.iter().filter(|r| r.session != target).copied().collect();
        let mut moved = self.take_entries(&from);
        let n = moved.len();
        let generation = self.generation(target);
        for e in &mut moved {
            e.last_closed = if e.is_open() { generation.clone() } else { String::new() };
        }
        self.session_mut(target).expect("checked").entries.extend(moved);
        Ok(n)
    }

    // ---- snapshots ----

    /// Copy of an entry with a fresh id and no live tab.
    fn fresh_entry(&mut self, e: &TabEntry) -> TabEntry {
        TabEntry {
            id: self.alloc_id(),
            tab_id: None,
            window_id: None,
            discarded: false,
            browser_group: None,
            last_closed: String::new(),
            ..e.clone()
        }
    }

    pub fn create_snapshot(&mut self, session: Id, name: &str, auto: bool, now: f64) -> Result<Id, String> {
        let id = self.alloc_id();
        let max_auto = self.settings.max_auto_snapshots.max(1) as usize;
        let s = self.session_mut(session).ok_or("no such session")?;
        let entries = s
            .entries
            .iter()
            .map(|e| TabEntry {
                tab_id: None,
                window_id: None,
                discarded: false,
                browser_group: None,
                last_closed: String::new(),
                ..e.clone()
            })
            .collect();
        let name = match name.trim() {
            "" => format!("Snapshot {}", s.snapshots.len() + 1),
            n => n.to_string(),
        };
        let mut snap = Snapshot { id, name, created_at: now, auto, entries, ..Default::default() };
        snap.seal();
        s.snapshots.push(snap);
        // Prune the oldest automatic snapshots.
        let autos = s.snapshots.iter().filter(|x| x.auto).count();
        if autos > max_auto {
            let mut excess = autos - max_auto;
            s.snapshots.retain(|x| {
                if x.auto && excess > 0 {
                    excess -= 1;
                    false
                } else {
                    true
                }
            });
        }
        Ok(id)
    }

    pub fn delete_snapshot(&mut self, session: Id, snapshot: Id) -> Result<(), String> {
        let s = self.session_mut(session).ok_or("no such session")?;
        let before = s.snapshots.len();
        s.snapshots.retain(|x| x.id != snapshot);
        if s.snapshots.len() == before {
            return Err("no such snapshot".into());
        }
        Ok(())
    }

    /// Restores a snapshot. Returns the session that received the tabs and the ids of
    /// entries that were added and are not open yet.
    pub fn restore_snapshot(&mut self, session: Id, snapshot: Id, mode: RestoreMode, now: f64) -> Result<(Id, Vec<Id>), String> {
        let current = self.session(session).ok_or("no such session")?;
        let snap = current.snapshot(snapshot).ok_or("no such snapshot")?.clone();
        if !snap.loaded() {
            return Err("the snapshot's tabs aren't loaded".into());
        }
        let session_name = current.name.clone();
        match mode {
            RestoreMode::NewSession => {
                let target = self.create_session(&format!("{session_name} ({})", snap.name), now);
                let entries: Vec<TabEntry> = snap.entries.iter().map(|e| self.fresh_entry(e)).collect();
                let added = entries.iter().map(|e| e.id).collect();
                self.session_mut(target).expect("created").entries.replace_all(entries);
                self.drop_dangling_workspaces();
                Ok((target, added))
            }
            RestoreMode::Merge => {
                let existing: HashSet<String> = self.session(session).expect("checked").urls().into_iter().map(String::from).collect();
                let entries: Vec<TabEntry> =
                    snap.entries.iter().filter(|e| !existing.contains(&e.url)).map(|e| self.fresh_entry(e)).collect();
                let added = entries.iter().map(|e| e.id).collect();
                self.session_mut(session).expect("checked").entries.extend(entries);
                self.drop_dangling_workspaces();
                Ok((session, added))
            }
            RestoreMode::Replace => {
                self.create_snapshot(session, &format!("Before restoring \"{}\"", snap.name), true, now)?;
                let current = self.session_mut(session).expect("checked").entries.take_all();
                // Live tabs whose URL is in the snapshot stay linked to the restored entries.
                let mut open: Vec<TabEntry> = current.into_iter().filter(|e| e.is_open()).collect();
                let mut restored = Vec::new();
                let mut added = Vec::new();
                for e in &snap.entries {
                    let mut fresh = self.fresh_entry(e);
                    if let Some(i) = open.iter().position(|o| o.url == e.url) {
                        let live = open.remove(i);
                        fresh.tab_id = live.tab_id;
                        fresh.window_id = live.window_id;
                    } else {
                        added.push(fresh.id);
                    }
                    restored.push(fresh);
                }
                // Tabs that are open but not part of the snapshot stay open, untracked.
                self.ignored_tab_ids.extend(open.iter().filter_map(|e| e.tab_id));
                self.session_mut(session).expect("checked").entries.replace_all(restored);
                self.drop_dangling_workspaces();
                Ok((session, added))
            }
        }
    }

    /// Snapshots every non-empty session whose URLs changed since its latest snapshot.
    /// Sessions not all in memory are skipped: load [`AppState::snapshot_candidates`] first.
    pub fn auto_snapshot_all(&mut self, now: f64) -> usize {
        let due: Vec<Id> = self
            .sessions
            .iter()
            .filter(|s| s.entries.hidden().is_none() && !s.entries.is_empty())
            .filter(|s| {
                s.snapshots.last().is_none_or(|last| last.urls_hash != crate::model::urls_hash(s.entries.iter().map(|e| e.url.as_str())))
            })
            .map(|s| s.id)
            .collect();
        for id in &due {
            let _ = self.create_snapshot(*id, "Automatic", true, now);
        }
        for s in self.sessions.iter_mut().filter(|s| s.entries.hidden().is_none()) {
            s.snapshot_revision = s.tabs_revision;
        }
        due.len()
    }

    /// Sessions not all in memory whose tabs changed since their last automatic snapshot
    /// was considered: the ones to read back before [`AppState::auto_snapshot_all`].
    pub fn snapshot_candidates(&self) -> Vec<Id> {
        self.sessions.iter().filter(|s| s.entries.hidden().is_some() && s.tabs_revision != s.snapshot_revision).map(|s| s.id).collect()
    }

    // ---- import ----

    /// Adds URLs (unloaded) to a session; returns the session and the new entry ids.
    /// URLs already in the session are skipped.
    pub fn import_urls(&mut self, urls: &[String], target: &ImportTarget, now: f64) -> Result<(Id, Vec<Id>), String> {
        let session = match target {
            ImportTarget::Session(id) => {
                self.session(*id).ok_or("no such session")?;
                *id
            }
            ImportTarget::NewSession(name) => self.create_session(name, now),
        };
        let existing: HashSet<String> = self.session(session).expect("exists").urls().into_iter().map(String::from).collect();
        let mut entries = Vec::new();
        let rules = AutoRules::new(&self.auto_rules);
        let placer = Placer::new(&self.workspaces);
        for u in urls.iter().filter(|u| !existing.contains(*u)) {
            let mut e = TabEntry { id: self.alloc_id(), url: u.clone(), created_at: now, ..Default::default() };
            rules.apply(&mut e);
            placer.place(&mut e);
            entries.push(e);
        }
        let added = entries.iter().map(|e| e.id).collect();
        self.session_mut(session).expect("exists").entries.extend(entries);
        Ok((session, added))
    }

    /// Adds imported sessions as new sessions (fresh ids, unique names). Returns their ids.
    pub fn import_sessions(&mut self, sessions: Vec<Session>, now: f64) -> Vec<Id> {
        let mut ids = Vec::new();
        for mut s in sessions {
            let mut name = if s.name.trim().is_empty() { "Imported".to_string() } else { s.name.trim().to_string() };
            if self.sessions.iter().any(|x| x.name == name) {
                name = format!("{name} (imported)");
            }
            let id = self.create_session(&name, now);
            // Workspace ids of another installation mean nothing here.
            let mut entries: Vec<TabEntry> = s.entries.iter().map(|e| self.fresh_entry(e)).collect();
            let placer = Placer::new(&self.workspaces);
            for e in &mut entries {
                e.workspace = None;
                e.workspace_manual = false;
                placer.place(e);
            }
            for snap in &mut s.snapshots {
                snap.id = self.alloc_id();
                for e in &mut snap.entries {
                    e.tab_id = None;
                    e.window_id = None;
                    e.workspace = None;
                    e.workspace_manual = false;
                }
                snap.seal();
            }
            let target = self.session_mut(id).expect("created");
            target.entries.replace_all(entries);
            target.snapshots = s.snapshots;
            ids.push(id);
        }
        ids
    }

    pub fn push_cleanup_report(&mut self, report: crate::cleanup::CleanupReport) {
        if !self.settings.tracking.cleanup_log {
            return;
        }
        self.cleanup_log.insert(0, report);
        self.cleanup_log.truncate(MAX_CLEANUP_LOG);
    }

    /// Hosts of all session entries (cleanup candidates).
    pub fn known_hosts(&self) -> Vec<String> {
        let set: BTreeSet<String> = self.sessions.iter().flat_map(|s| s.entries.iter().map(|e| url::host(&e.url))).collect();
        set.into_iter().collect()
    }
}

pub fn entry_from_tab(id: Id, tab: &BrowserTab, now: f64) -> TabEntry {
    TabEntry {
        id,
        url: tab.url.clone(),
        title: tab.title.clone(),
        // Not kept: never shown, and often a large data: URL in every save.
        fav_icon_url: None,
        tags: BTreeSet::new(),
        group: None,
        pinned: tab.pinned,
        tab_id: Some(tab.id),
        window_id: Some(tab.window_id),
        created_at: now,
        last_accessed: if tab.active { now } else { 0.0 },
        discarded: tab.discarded,
        browser_group: tab.group_title.clone(),
        workspace: None,
        workspace_manual: false,
        opened_at: now,
        closed_at: 0.0,
        loaded_at: if tab.discarded { 0.0 } else { now },
        unloaded_at: 0.0,
        last_closed: String::new(),
        closed_loaded: false,
        description: String::new(),
        description_url: String::new(),
    }
}

/// The tab of an entry is gone, but the entry stays as a saved (closed) tab.
fn keep_closed(e: &mut TabEntry, now: Option<f64>) {
    let (was_open, was_loaded) = (e.is_open(), e.is_loaded());
    if was_open {
        e.closed_loaded = was_loaded;
    }
    e.tab_id = None;
    e.window_id = None;
    e.discarded = false;
    e.browser_group = None;
    e.stamp(was_open, was_loaded, now);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AutoRule;
    use crate::pattern::{PatternKind, SitePattern};

    fn tab(id: TabId, url: &str) -> BrowserTab {
        BrowserTab { id, window_id: 1, url: url.into(), title: format!("T{id}"), ..Default::default() }
    }

    #[test]
    fn records_open_close_load_and_unload_times() {
        let mut s = AppState::default();
        s.on_tab_upsert(&tab(1, "https://a.com"), 1.0);
        let e = s.entry_for_tab(1).unwrap();
        assert_eq!((e.created_at, e.opened_at, e.loaded_at, e.closed_at, e.unloaded_at), (1.0, 1.0, 1.0, 0.0, 0.0));
        // Hibernated by the browser, then woken up.
        s.on_tab_upsert(&BrowserTab { discarded: true, ..tab(1, "https://a.com") }, 2.0);
        assert_eq!(s.entry_for_tab(1).unwrap().unloaded_at, 2.0);
        s.on_tab_upsert(&tab(1, "https://a.com"), 3.0);
        assert_eq!(s.entry_for_tab(1).unwrap().loaded_at, 3.0);
        // Closed with its window (with another tab) but kept, then reopened unloaded.
        s.on_tab_upsert(&tab(9, "https://other.com"), 3.0);
        let r = s.locate_tab(1).unwrap();
        s.on_tab_removed(1, true, 4.0);
        let e = s.entry(r).unwrap();
        assert_eq!((e.closed_at, e.unloaded_at, e.opened_at), (4.0, 4.0, 1.0));
        s.link_tab(r, &BrowserTab { discarded: true, ..tab(2, "https://a.com") }, 5.0);
        let e = s.entry(r).unwrap();
        assert_eq!((e.opened_at, e.loaded_at), (5.0, 3.0));
        // Unchanged state stamps nothing.
        s.on_tab_upsert(&BrowserTab { discarded: true, ..tab(2, "https://a.com") }, 6.0);
        let e = s.entry(r).unwrap();
        assert_eq!((e.opened_at, e.loaded_at, e.closed_at, e.unloaded_at), (5.0, 3.0, 4.0, 4.0));
        // The browser restarts: the tab is gone, then restored with a new id.
        s.reconcile(&[], 7.0);
        assert_eq!(s.entry(r).unwrap().closed_at, 7.0);
        s.reconcile(&[tab(3, "https://a.com")], 8.0);
        let e = s.entry(r).unwrap();
        assert_eq!((e.opened_at, e.loaded_at), (8.0, 8.0));
    }

    #[test]
    fn auto_add_update_remove() {
        let mut s = AppState::default();
        assert!(s.on_tab_upsert(&tab(1, "https://a.com"), 1.0));
        assert!(!s.on_tab_upsert(&tab(2, "about:newtab"), 1.0));
        assert_eq!(s.active().entries.len(), 1);
        // navigation updates the same entry
        assert!(s.on_tab_upsert(&tab(1, "https://b.com"), 2.0));
        assert_eq!(s.active().entries[0].url, "https://b.com");
        // internal tab navigates to a real page -> added
        assert!(s.on_tab_upsert(&tab(2, "https://c.com"), 3.0));
        assert_eq!(s.active().entries.len(), 2);
        // closing removes it
        assert!(s.on_tab_removed(1, false, 1.0));
        assert_eq!(s.active().entries.len(), 1);
        // the last tab of a window closed by hand (reported as the window closing) goes too
        assert!(s.on_tab_removed(2, true, 1.0));
        assert!(s.active().entries.is_empty());
        // a window closing with several tabs keeps them all, unloaded
        s.on_tab_upsert(&tab(3, "https://d.com"), 4.0);
        s.on_tab_upsert(&tab(4, "https://e.com"), 4.0);
        s.on_tab_upsert(&BrowserTab { window_id: 2, ..tab(5, "https://f.com") }, 4.0);
        assert!(s.on_tab_removed(3, true, 5.0));
        assert!(s.on_tab_removed(4, true, 5.0), "the window's last tab, after the others");
        assert_eq!(s.active().entries.len(), 3);
        assert_eq!(s.active().entries.iter().filter(|e| e.is_open()).count(), 1);
        // a closed-by-hand tab is not found by time filters: it's gone from the session
        assert!(s.on_tab_removed(5, true, 6.0));
        assert!(s.active().entries.iter().all(|e| e.url != "https://f.com"));
    }

    #[test]
    fn last_closed_tabs_are_the_ones_open_when_the_session_closed() {
        let mut s = AppState::default();
        let sid = s.active_session;
        s.on_tab_upsert(&tab(1, "https://a.com"), 1.0);
        s.on_tab_upsert(&tab(2, "https://b.com"), 1.0);
        s.on_tab_upsert(&tab(3, "https://c.com"), 1.0);
        let g1 = s.active().last_closed.clone();
        assert!(!g1.is_empty());
        assert!(s.active().entries.iter().all(|e| e.last_closed == g1));
        // c.com is closed by hand (kept as a saved tab): not one to restore
        let c = s.locate_tab(3).unwrap();
        s.close_entries(&[c], 2.0);
        // the browser quits: the others close with their window
        s.reconcile(&[], 3.0);
        let refs = s.last_closed_refs(sid);
        let urls: Vec<_> = refs.iter().map(|r| s.entry(*r).unwrap().url.clone()).collect();
        assert_eq!(urls, ["https://a.com", "https://b.com"]);
        // restored: they join a new generation; the old closed tabs stop counting
        s.link_tab(refs[0], &tab(10, "https://a.com"), 4.0);
        s.renew_last_closed(sid);
        let g2 = s.active().last_closed.clone();
        assert_ne!(g1, g2);
        assert_eq!(s.entry(refs[0]).unwrap().last_closed, g2);
        assert!(s.last_closed_refs(sid).is_empty(), "b.com wasn't open in the new generation");
        // a tab opened since joins the current generation
        s.on_tab_upsert(&tab(11, "https://d.com"), 5.0);
        assert_eq!(s.entry_for_tab(11).unwrap().last_closed, g2);
        // snapshots and moved closed tabs don't carry generations
        s.create_snapshot(sid, "x", false, 6.0).unwrap();
        assert!(s.active().snapshots[0].entries.iter().all(|e| e.last_closed.is_empty()));
        // turned off: nothing new is recorded, nothing recorded is deleted
        s.settings.tracking.last_closed = false;
        s.renew_last_closed(sid);
        assert_eq!(s.active().last_closed, g2);
        s.on_tab_upsert(&tab(12, "https://e.com"), 7.0);
        assert!(s.entry_for_tab(12).unwrap().last_closed.is_empty());
    }

    #[test]
    fn closed_tabs_remember_whether_they_were_loaded() {
        let mut s = AppState::default();
        let sid = s.active_session;
        s.on_tab_upsert(&tab(1, "https://a.com"), 1.0);
        s.on_tab_upsert(&BrowserTab { discarded: true, ..tab(2, "https://b.com") }, 1.0);
        // the browser quits: a.com was loaded, b.com hibernated
        s.reconcile(&[], 2.0);
        let loaded = |s: &AppState, url: &str| s.active().entries.iter().find(|e| e.url == url).unwrap().closed_loaded;
        assert!(loaded(&s, "https://a.com"));
        assert!(!loaded(&s, "https://b.com"));
        assert_eq!(s.last_closed_refs(sid).len(), 2);
        // reopened unloaded, then closed with its window: now remembered as unloaded
        let a = s.active().entries.iter().find(|e| e.url == "https://a.com").unwrap().id;
        s.link_tab(EntryRef { session: sid, entry: a }, &BrowserTab { discarded: true, ..tab(3, "https://a.com") }, 3.0);
        s.reconcile(&[], 4.0);
        assert!(!loaded(&s, "https://a.com"));
        // closing an already closed entry again changes nothing
        s.on_tab_upsert(&tab(4, "https://c.com"), 5.0);
        s.reconcile(&[], 6.0);
        s.reconcile(&[], 7.0);
        assert!(loaded(&s, "https://c.com"));
        // it is saved with the entry (and left out when false)
        let json = serde_json::to_string(s.active().entries.iter().find(|e| e.url == "https://c.com").unwrap()).unwrap();
        assert!(json.contains("\"closed_loaded\":true"));
        let json = serde_json::to_string(s.active().entries.iter().find(|e| e.url == "https://b.com").unwrap()).unwrap();
        assert!(!json.contains("closed_loaded"));
    }

    #[test]
    fn upgraded_sessions_start_with_the_tabs_open_at_the_last_save() {
        let mut s = AppState::default();
        s.on_tab_upsert(&tab(1, "https://a.com"), 1.0);
        s.on_tab_upsert(&tab(2, "https://b.com"), 1.0);
        s.close_entries(&[s.locate_tab(2).unwrap()], 1.0);
        // As saved by a version without generations.
        let sid = s.active_session;
        s.session_mut(sid).unwrap().last_closed.clear();
        s.session_mut(sid).unwrap().entries.iter_mut().for_each(|mut e| e.last_closed.clear());
        s.normalize();
        s.reconcile(&[], 2.0); // the browser restarted without its tabs
        let urls: Vec<_> = s.last_closed_refs(sid).iter().map(|r| s.entry(*r).unwrap().url.clone()).collect();
        assert_eq!(urls, ["https://a.com"]);
    }

    #[test]
    fn tracking_switches_stop_recording_without_deleting() {
        let mut s = AppState::default();
        s.on_tab_upsert(&BrowserTab { active: true, ..tab(1, "https://a.com") }, 1.0);
        s.settings.tracking.tab_times = false;
        s.settings.tracking.last_used = false;
        s.settings.tracking.popup_log = false;
        s.settings.tracking.cleanup_log = false;
        assert!(!s.on_tab_activated(1, 9.0), "nothing to record");
        s.on_tab_upsert(&BrowserTab { discarded: true, ..tab(1, "https://a.com") }, 9.0);
        let e = s.entry_for_tab(1).unwrap();
        assert_eq!((e.last_accessed, e.opened_at, e.unloaded_at), (1.0, 1.0, 0.0));
        s.on_tab_upsert(&BrowserTab { active: true, ..tab(2, "https://b.com") }, 9.0);
        let e = s.entry_for_tab(2).unwrap();
        assert_eq!((e.last_accessed, e.opened_at, e.created_at), (0.0, 0.0, 9.0));
        s.push_popup(Default::default());
        s.push_cleanup_report(Default::default());
        assert!(s.popup_log.is_empty() && s.cleanup_log.is_empty());
    }

    #[test]
    fn manual_remove_is_sticky() {
        let mut s = AppState::default();
        s.on_tab_upsert(&tab(1, "https://a.com"), 1.0);
        let r = s.locate_tab(1).unwrap();
        assert_eq!(s.remove_entries(&[r], true), vec![1]);
        assert!(!s.on_tab_upsert(&tab(1, "https://a.com/2"), 2.0));
        assert!(s.active().entries.is_empty());
    }

    #[test]
    fn close_keeps_entries_in_session_and_workspace() {
        let mut s = AppState::default();
        s.on_tab_upsert(&tab(1, "https://a.com"), 1.0);
        s.on_tab_upsert(&tab(2, "https://b.com"), 1.0);
        let r = s.locate_tab(1).unwrap();
        s.entry_mut(r).unwrap().workspace = Some(7);
        assert_eq!(s.close_entries(&[r], 1.0), vec![1]);
        // The browser then reports the tab closed: the entry stays, saved.
        s.on_tab_removed(1, false, 1.0);
        let e = s.entry_mut(r).unwrap();
        assert!(!e.is_open() && e.window_id.is_none());
        assert_eq!((e.url.as_str(), e.workspace), ("https://a.com", Some(7)));
        assert_eq!(s.active().entries.len(), 2);
        // Already closed: nothing to close.
        assert!(s.close_entries(&[r], 1.0).is_empty());
    }

    #[test]
    fn active_session_switch_does_not_move_tabs() {
        let mut s = AppState::default();
        let first = s.active_session;
        s.on_tab_upsert(&tab(1, "https://a.com"), 1.0);
        let second = s.create_session("Work", 1.0);
        s.set_active(second).unwrap();
        s.on_tab_upsert(&tab(2, "https://b.com"), 2.0);
        assert_eq!(s.session(first).unwrap().entries.len(), 1);
        assert_eq!(s.session(second).unwrap().entries.len(), 1);
        // closing a tab of an inactive session still removes it there
        s.on_tab_removed(1, false, 1.0);
        assert!(s.session(first).unwrap().entries.is_empty());
    }

    #[test]
    fn reconcile_matches_by_id_then_url() {
        let mut s = AppState::default();
        s.on_tab_upsert(&tab(1, "https://a.com"), 1.0);
        s.on_tab_upsert(&tab(2, "https://b.com"), 1.0);
        s.on_tab_removed(1, true, 1.0);
        s.on_tab_removed(2, true, 1.0);
        // browser restart: new ids
        s.reconcile(&[tab(10, "https://b.com"), tab(11, "https://new.com")], 5.0);
        let e = &s.active().entries;
        assert_eq!(e.len(), 3);
        assert_eq!(e.iter().find(|e| e.url == "https://b.com").unwrap().tab_id, Some(10));
        assert_eq!(e.iter().find(|e| e.url == "https://a.com").unwrap().tab_id, None);
        assert_eq!(e.iter().find(|e| e.url == "https://new.com").unwrap().tab_id, Some(11));
    }

    #[test]
    fn link_by_url_finds_saved_entry_in_any_session() {
        let mut s = AppState::default();
        let other = s.create_session("Other", 0.0);
        s.set_active(other).unwrap();
        s.on_tab_upsert(&tab(1, "https://a.com"), 1.0);
        s.on_tab_upsert(&tab(2, "https://b.com"), 1.0);
        s.on_tab_removed(1, true, 1.0);
        s.on_tab_removed(2, true, 1.0);
        s.set_active(s.sessions[0].id).unwrap();
        // tab restored after a restart lands in its saved entry, not as a new one
        assert!(s.link_by_url(&tab(20, "https://a.com"), 1.0));
        assert_eq!(s.session(other).unwrap().entries[0].tab_id, Some(20));
        assert!(s.active().entries.is_empty());
        // already linked / no saved entry
        assert!(!s.link_by_url(&tab(20, "https://a.com"), 1.0));
        assert!(!s.link_by_url(&tab(21, "https://a.com"), 1.0));
    }

    #[test]
    fn last_accessed_and_auto_rules() {
        let mut s = AppState::default();
        s.auto_rules.push(AutoRule {
            id: 99,
            enabled: true,
            pattern: SitePattern::new(PatternKind::Domain, "github.com"),
            tags: ["code".to_string()].into(),
            group: Some("Dev".into()),
        });
        s.on_tab_upsert(&tab(1, "https://github.com/x"), 1.0);
        s.on_tab_upsert(&tab(2, "https://b.com"), 1.0);
        s.on_tab_activated(1, 7.0);
        s.on_tab_activated(2, 5.0);
        let last = s.active().last_accessed().unwrap();
        assert_eq!(last.tab_id, Some(1));
        assert_eq!(last.group.as_deref(), Some("Dev"));
        assert!(last.tags.contains("code"));
    }

    #[test]
    fn entries_by_tab_matches_lookups() {
        let mut s = AppState::default();
        let same = |s: &AppState| {
            let map = s.entries_by_tab();
            let open = s.sessions.iter().flat_map(|x| &x.entries).filter_map(|e| e.tab_id).collect::<HashSet<_>>();
            assert_eq!(map.len(), open.len());
            for t in open.into_iter().chain([99]) {
                assert_eq!(map.get(&t).map(|e| e.id), s.entry_for_tab(t).map(|e| e.id));
            }
        };
        s.on_tab_upsert(&tab(1, "https://a.com"), 1.0);
        s.on_tab_upsert(&tab(2, "https://b.com"), 1.0);
        same(&s);
        s.on_tab_removed(1, false, 1.0);
        same(&s);
        let other = s.create_session("Other", 0.0);
        s.session_mut(other).unwrap().entries.push(TabEntry { id: 500, url: "https://c.com".into(), ..Default::default() });
        s.on_tab_upsert(&tab(3, "https://c.com"), 1.0);
        s.link_tab(EntryRef { session: other, entry: 500 }, &tab(3, "https://c.com"), 1.0);
        same(&s);
        assert_eq!(s.entries_by_tab()[&3].id, 500);
        s.on_tab_removed(2, true, 1.0);
        same(&s);
    }

    #[test]
    fn link_tab_dedups_auto_added() {
        let mut s = AppState::default();
        let other = s.create_session("Other", 0.0);
        s.session_mut(other).unwrap().entries.push(TabEntry { id: 500, url: "https://a.com".into(), ..Default::default() });
        // creation event raced ahead and auto-added the tab to the active session
        s.on_tab_upsert(&tab(7, "https://a.com"), 1.0);
        s.link_tab(EntryRef { session: other, entry: 500 }, &tab(7, "https://a.com"), 1.0);
        assert!(s.active().entries.is_empty());
        assert_eq!(s.session(other).unwrap().entries[0].tab_id, Some(7));
    }

    #[test]
    fn snapshots_replace_merge_new() {
        let mut s = AppState::default();
        let sid = s.active_session;
        s.on_tab_upsert(&tab(1, "https://a.com"), 1.0);
        s.on_tab_upsert(&tab(2, "https://b.com"), 1.0);
        let snap = s.create_snapshot(sid, "v1", false, 2.0).unwrap();
        // the session changes
        s.on_tab_removed(1, false, 1.0);
        s.on_tab_upsert(&tab(3, "https://c.com"), 3.0);

        // merge: only a.com comes back
        let (target, added) = s.restore_snapshot(sid, snap, RestoreMode::Merge, 4.0).unwrap();
        assert_eq!(target, sid);
        assert_eq!(added.len(), 1);
        assert_eq!(s.active().entries.len(), 3);

        // replace: exactly the snapshot's URLs; b.com keeps its live tab, c.com is untracked
        s.restore_snapshot(sid, snap, RestoreMode::Replace, 5.0).unwrap();
        let urls: Vec<_> = s.active().entries.iter().map(|e| (e.url.as_str(), e.tab_id)).collect();
        assert_eq!(urls, vec![("https://a.com", None), ("https://b.com", Some(2))]);
        assert!(s.ignored_tab_ids.contains(&3));
        let before = s.active().snapshots.last().unwrap();
        assert!(before.auto && before.name.contains("v1") && before.urls().contains("https://c.com"));
        assert!(before.entries.iter().all(|e| e.tab_id.is_none()));

        // new session
        let (new_id, added) = s.restore_snapshot(sid, snap, RestoreMode::NewSession, 6.0).unwrap();
        assert_ne!(new_id, sid);
        assert_eq!(added.len(), 2);
        assert_eq!(s.session(new_id).unwrap().name, "Default (v1)");
    }

    #[test]
    fn auto_snapshots_only_on_change_and_pruned() {
        let mut s = AppState::default();
        s.settings.max_auto_snapshots = 2;
        s.on_tab_upsert(&tab(1, "https://a.com"), 1.0);
        s.create_snapshot(s.active_session, "manual", false, 1.0).unwrap();
        assert_eq!(s.auto_snapshot_all(2.0), 0, "unchanged since last snapshot");
        for i in 0..4 {
            s.on_tab_upsert(&tab(10 + i, &format!("https://x{i}.com")), 3.0);
            assert_eq!(s.auto_snapshot_all(3.0 + i as f64), 1);
        }
        let snaps = &s.active().snapshots;
        assert_eq!(snaps.iter().filter(|x| x.auto).count(), 2);
        assert_eq!(snaps[0].name, "manual", "manual snapshots are never pruned");
    }

    #[test]
    fn import_urls_and_sessions() {
        let mut s = AppState::default();
        s.on_tab_upsert(&tab(1, "https://a.com"), 1.0);
        let urls = vec!["https://a.com".to_string(), "https://b.com".into()];
        let (sid, added) = s.import_urls(&urls, &ImportTarget::Session(s.active_session), 2.0).unwrap();
        assert_eq!((sid, added.len()), (s.active_session, 1), "duplicates skipped");
        let (new_sid, added) = s.import_urls(&urls, &ImportTarget::NewSession("Reading".into()), 2.0).unwrap();
        assert_eq!(added.len(), 2);
        assert_eq!(s.session(new_sid).unwrap().name, "Reading");

        let exported = s.session(new_sid).unwrap().clone();
        let ids = s.import_sessions(vec![exported], 3.0);
        let imported = s.session(ids[0]).unwrap();
        assert_eq!(imported.name, "Reading (imported)");
        assert_eq!(imported.entries.len(), 2);
        let all_ids: HashSet<Id> = s.sessions.iter().flat_map(|x| x.entries.iter().map(|e| e.id)).collect();
        assert_eq!(all_ids.len(), s.sessions.iter().map(|x| x.entries.len()).sum::<usize>(), "entry ids stay unique");
    }

    #[test]
    fn normalize_fixes_ids() {
        let mut s = AppState { next_id: 1, ..Default::default() };
        s.sessions[0].entries.push(TabEntry { id: 40, ..Default::default() });
        s.active_session = 12345;
        s.normalize();
        assert_eq!(s.next_id, 41);
        assert_eq!(s.active_session, s.sessions[0].id);
    }
}
