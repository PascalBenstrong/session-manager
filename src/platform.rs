//! Bindings to `globalThis.smPlatform`, the browser-specific JS shim
//! (see `web/platform-common.js` and `<browser>/platform.js`).

use js_sys::{Function, Promise};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

use crate::cleanup::{Cookie, CookieRemoval, DataTypes};
use crate::model::{BrowserTab, TabId};
use crate::protocol::{Capabilities, Command, Response};

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = smPlatform, js_name = info)]
    fn js_info() -> JsValue;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = queryTabs)]
    fn js_query_tabs() -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = getTab)]
    fn js_get_tab(id: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = reloadTab)]
    fn js_reload_tab(id: f64) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = createTab)]
    fn js_create_tab(opts: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = createWindow)]
    fn js_create_window() -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = removeTabs)]
    fn js_remove_tabs(ids: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = activateTab)]
    fn js_activate_tab(id: f64) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = focusTab)]
    fn js_focus_tab(id: f64) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = moveTabs)]
    fn js_move_tabs(ids: JsValue, window_id: f64, index: f64) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = groupTabs)]
    fn js_group_tabs(ids: JsValue, title: &str, window_id: f64) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = ungroupTabs)]
    fn js_ungroup_tabs(ids: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = discardTabs)]
    fn js_discard_tabs(ids: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = mediaCommand)]
    fn js_media_command(tab_id: f64, cmd: &str, audio: bool) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = streamCommand)]
    fn js_stream_command(tab_id: f64, cmd: &str) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = setStreamHolds)]
    fn js_set_stream_holds(tab_ids: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = setStreamConfig)]
    fn js_set_stream_config(config: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = queryTabGroups)]
    fn js_query_tab_groups() -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = groupInto)]
    fn js_group_into(ids: JsValue, group_id: JsValue, window_id: f64) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = updateTabGroup)]
    fn js_update_tab_group(id: f64, props: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = hideTabs)]
    fn js_hide_tabs(ids: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = showTabs)]
    fn js_show_tabs(ids: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = setTitlePreface)]
    fn js_set_title_preface(window_id: f64, text: &str) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = hasPermission)]
    fn js_has_permission(name: &str) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = currentWindowId)]
    fn js_current_window_id() -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = openUrl)]
    fn js_open_url(url: &str) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(js_namespace = smPlatform, js_name = setGestureAction)]
    pub fn set_gesture_action(name: &str);
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = syncContentScripts)]
    fn js_sync_content_scripts(regs: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = setBlockRules)]
    fn js_set_block_rules(rules: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = setScriptRewrite)]
    fn js_set_script_rewrite(enabled: bool, exceptions: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = openInspector)]
    fn js_open_inspector(tab_id: f64) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = inspectorInject)]
    fn js_inspector_inject(tab_id: f64) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = inspect)]
    fn js_inspect(tab_id: f64, request: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = collectResources)]
    fn js_collect_resources(tab_id: f64) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = inspectorConnect)]
    fn js_inspector_connect(tab_id: f64, cb: &Function) -> std::result::Result<(), JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = moveInspector)]
    fn js_move_inspector(tab_id: f64, place: &str) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = undockInspector)]
    fn js_undock_inspector(tab_id: f64) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = verifyDock)]
    fn js_verify_dock(tab_id: f64, token: &str) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = collectAdSignals)]
    fn js_collect_ad_signals(tab_id: f64, selectors: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = netStart)]
    fn js_net_start(tab_id: f64) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = netCommand)]
    fn js_net_command(tab_id: f64, cmd: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = netReloadAndRecord)]
    fn js_net_reload_and_record(tab_id: f64) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = netStop)]
    fn js_net_stop(tab_id: f64) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = sessionGet)]
    fn js_session_get(key: &str) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = sessionSet)]
    fn js_session_set(key: &str, value: &str) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = getThrottle)]
    fn js_get_throttle() -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = setThrottle)]
    fn js_set_throttle(rules: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = captureElement)]
    fn js_capture_element(tab_id: f64, node: f64, action: &str) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = collectCaptureMedia)]
    fn js_collect_capture_media(tab_id: f64) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = captureFlash)]
    fn js_capture_flash(tab_id: f64, frame_id: f64, id: f64) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = openCapture)]
    fn js_open_capture(params: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = sessionList)]
    fn js_session_list(prefix: &str) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = captureCommand)]
    fn js_capture_command(id: &str, cmd: &str) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smCapture, js_name = call)]
    fn js_capture_call(name: &str, args: &str) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smCapture, js_name = setListener)]
    fn js_capture_set_listener(cb: &Function) -> std::result::Result<(), JsValue>;
    #[wasm_bindgen(catch, js_namespace = smCapture, js_name = head)]
    fn js_capture_head(take: f64, n: f64) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smCapture, js_name = replaceHead)]
    fn js_capture_replace_head(take: f64, bytes: &[u8], old_len: f64) -> std::result::Result<JsValue, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = work)]
    fn js_work(op: &str, text: &str, bytes: &[u8]) -> std::result::Result<Promise, JsValue>;
    /// Whether the page's worker thread is up; starts it if it isn't.
    #[wasm_bindgen(js_namespace = smPlatform, js_name = workerReady)]
    pub fn worker_ready() -> bool;
    #[wasm_bindgen(js_namespace = smPlatform, js_name = locationParam)]
    pub fn location_param(name: &str) -> String;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = getAllCookies)]
    fn js_get_all_cookies() -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = removeCookie)]
    fn js_remove_cookie(c: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = removeSiteData)]
    fn js_remove_site_data(hosts: JsValue, types: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = clearPageData)]
    fn js_clear_page_data(tabs: JsValue, types: JsValue, lock: bool) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = storageGet)]
    fn js_storage_get(key: &str) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = storageSet)]
    fn js_storage_set(key: &str, value: &str) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = getAlarms)]
    fn js_get_alarms() -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = createAlarm)]
    fn js_create_alarm(name: &str, period_minutes: f64) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = clearAlarm)]
    fn js_clear_alarm(name: &str) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = sendMessage)]
    fn js_send_message(payload: &str) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = openManager)]
    fn js_open_manager(view: &str) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = pickTextFile)]
    fn js_pick_text_file(accept: &str) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = readClipboard)]
    fn js_read_clipboard() -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = downloadText)]
    fn js_download_text(filename: &str, text: &str, mime: &str) -> std::result::Result<(), JsValue>;
    #[wasm_bindgen(js_namespace = smPlatform, js_name = locationHash)]
    pub fn location_hash() -> String;
    #[wasm_bindgen(js_namespace = smPlatform, js_name = clearBadge)]
    pub fn clear_badge();
    #[wasm_bindgen(js_namespace = smPlatform, js_name = sleep)]
    fn js_sleep(ms: f64) -> Promise;
    #[wasm_bindgen(js_namespace = smPlatform, js_name = setEventHandler)]
    pub fn set_event_handler(handler: &Function);
    #[wasm_bindgen(js_namespace = smPlatform, js_name = onStateChanged)]
    pub fn on_state_changed(key: &str, cb: &Function);
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = dbOpen)]
    fn js_db_open() -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = dbLoad)]
    fn js_db_load() -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = dbWrite)]
    fn js_db_write(
        header: &str,
        puts: JsValue,
        dels: JsValue,
        clear: bool,
        del_sessions: JsValue,
        snap_puts: JsValue,
        snap_dels: JsValue,
    ) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = dbLoadSnapshots)]
    fn js_db_load_snapshots(sessions: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = dbLoadPartial)]
    fn js_db_load_partial() -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = dbLoadSessions)]
    fn js_db_load_sessions(sessions: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = dbClear)]
    fn js_db_clear() -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = dbGetVectors)]
    fn js_db_get_vectors(session: f64) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = dbPutVectors)]
    fn js_db_put_vectors(session: f64, json: &str) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = dbDeleteVectors)]
    fn js_db_delete_vectors(sessions: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = storageRemove)]
    fn js_storage_remove(keys: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = pageText)]
    fn js_page_text(tab_id: f64, max_chars: f64) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = syncRequest)]
    fn js_sync_request(req: JsValue) -> std::result::Result<Promise, JsValue>;
    #[wasm_bindgen(js_namespace = smPlatform, js_name = randomBytes)]
    fn js_random_bytes(n: u32) -> Vec<u8>;
    #[wasm_bindgen(catch, js_namespace = smPlatform, js_name = httpRequest)]
    fn js_http_request(req: JsValue, timeout_ms: f64) -> std::result::Result<Promise, JsValue>;
}

pub type Result<T> = std::result::Result<T, String>;

pub fn js_error(e: JsValue) -> String {
    if let Some(s) = e.as_string() {
        return s;
    }
    if let Some(err) = e.dyn_ref::<js_sys::Error>() {
        return String::from(err.message());
    }
    js_sys::JSON::stringify(&e).map(String::from).unwrap_or_else(|_| "unknown error".into())
}

async fn call(p: std::result::Result<Promise, JsValue>) -> Result<JsValue> {
    JsFuture::from(p.map_err(js_error)?).await.map_err(js_error)
}

async fn call_as<T: DeserializeOwned>(p: std::result::Result<Promise, JsValue>) -> Result<T> {
    serde_wasm_bindgen::from_value(call(p).await?).map_err(|e| e.to_string())
}

pub fn to_js<T: Serialize + ?Sized>(v: &T) -> JsValue {
    v.serialize(&serde_wasm_bindgen::Serializer::json_compatible()).unwrap_or(JsValue::NULL)
}

pub fn now() -> f64 {
    js_sys::Date::now()
}

pub fn capabilities() -> Capabilities {
    serde_wasm_bindgen::from_value(js_info()).unwrap_or_default()
}

pub async fn sleep(ms: u32) {
    let _ = JsFuture::from(js_sleep(ms as f64)).await;
}

// ---- tabs ----

pub async fn query_tabs() -> Result<Vec<BrowserTab>> {
    call_as(js_query_tabs()).await
}

/// A tab by id, or the active tab of the focused window when `id` is `None`.
pub async fn get_tab(id: Option<TabId>) -> Result<BrowserTab> {
    let id = id.map_or(JsValue::NULL, |id| JsValue::from_f64(id as f64));
    call_as(js_get_tab(id)).await
}

pub async fn reload_tab(id: TabId) -> Result<()> {
    call(js_reload_tab(id as f64)).await.map(drop)
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CreateTab<'a> {
    pub url: &'a str,
    pub title: &'a str,
    pub active: bool,
    pub discarded: bool,
    pub pinned: bool,
    pub window_id: Option<TabId>,
}

pub async fn create_tab(opts: &CreateTab<'_>) -> Result<BrowserTab> {
    call_as(js_create_tab(to_js(opts))).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewWindow {
    pub window_id: TabId,
    pub tab_ids: Vec<TabId>,
}

pub async fn create_window() -> Result<NewWindow> {
    call_as(js_create_window()).await
}

pub async fn remove_tabs(ids: &[TabId]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    call(js_remove_tabs(to_js(ids))).await.map(drop)
}

pub async fn focus_tab(id: TabId) -> Result<()> {
    call(js_focus_tab(id as f64)).await.map(drop)
}

/// Selects a tab in its window, without focusing the window.
pub async fn activate_tab(id: TabId) -> Result<()> {
    call(js_activate_tab(id as f64)).await.map(drop)
}

pub async fn move_tabs(ids: &[TabId], window_id: TabId, index: i64) -> Result<()> {
    call(js_move_tabs(to_js(ids), window_id as f64, index as f64)).await.map(drop)
}

pub async fn group_tabs(ids: &[TabId], title: &str, window_id: TabId) -> Result<bool> {
    Ok(call(js_group_tabs(to_js(ids), title, window_id as f64)).await?.as_bool().unwrap_or(false))
}

pub async fn ungroup_tabs(ids: &[TabId]) -> Result<()> {
    call(js_ungroup_tabs(to_js(ids))).await.map(drop)
}

#[derive(Deserialize)]
pub struct Discarded {
    /// Ids of the hibernated tabs (Chromium may give a tab a new id when discarding it).
    pub discarded: Vec<TabId>,
    pub errors: Vec<String>,
}

/// Unloads tabs (keeping them in the tab strip).
pub async fn discard_tabs(ids: &[TabId]) -> Result<Discarded> {
    call_as(js_discard_tabs(to_js(ids))).await
}

pub async fn query_tab_groups() -> Result<Vec<crate::tab_strip::NativeGroup>> {
    call_as(js_query_tab_groups()).await
}

/// Adds tabs to a native group (`None`: a new group in `window_id`). Returns the group id.
pub async fn group_into(ids: &[TabId], group: Option<i64>, window_id: TabId) -> Result<i64> {
    let group = group.map_or(JsValue::NULL, |g| JsValue::from_f64(g as f64));
    let id = call(js_group_into(to_js(ids), group, window_id as f64)).await?;
    id.as_f64().map(|v| v as i64).ok_or_else(|| "the browser returned no group".to_string())
}

#[derive(Serialize)]
pub struct GroupProps<'a> {
    pub title: &'a str,
    pub color: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collapsed: Option<bool>,
}

pub async fn update_tab_group(id: i64, props: &GroupProps<'_>) -> Result<()> {
    call(js_update_tab_group(id as f64, to_js(props))).await.map(drop)
}

pub async fn hide_tabs(ids: &[TabId]) -> Result<()> {
    call(js_hide_tabs(to_js(ids))).await.map(drop)
}

pub async fn show_tabs(ids: &[TabId]) -> Result<()> {
    call(js_show_tabs(to_js(ids))).await.map(drop)
}

pub async fn set_title_preface(window_id: TabId, text: &str) -> Result<()> {
    call(js_set_title_preface(window_id as f64, text)).await.map(drop)
}

pub async fn has_permission(name: &str) -> bool {
    call(js_has_permission(name)).await.ok().and_then(|v| v.as_bool()).unwrap_or(false)
}

/// The window of this page (sidebar / side panel).
pub async fn current_window_id() -> Result<TabId> {
    let v = call(js_current_window_id()).await?;
    v.as_f64().map(|v| v as TabId).ok_or_else(|| "no window".to_string())
}

pub async fn open_url(url: &str) -> Result<()> {
    call(js_open_url(url)).await.map(drop)
}

// ---- page guards ----

/// Replaces our registered page scripts.
pub async fn sync_content_scripts(regs: &[crate::guards::ScriptRegistration]) -> Result<()> {
    call(js_sync_content_scripts(to_js(regs))).await.map(drop)
}

/// Replaces our declarativeNetRequest dynamic rules.
pub async fn set_block_rules(rules: &[serde_json::Value]) -> Result<()> {
    call(js_set_block_rules(to_js(rules))).await.map(drop)
}

/// Firefox: blank out `debugger` statements in script files, except on `exceptions`.
pub async fn set_script_rewrite(enabled: bool, exceptions: &[String]) -> Result<()> {
    call(js_set_script_rewrite(enabled, to_js(exceptions))).await.map(drop)
}

// ---- inspector ----

pub async fn open_inspector(tab_id: TabId) -> Result<()> {
    call(js_open_inspector(tab_id as f64)).await.map(drop)
}

pub async fn inspector_inject(tab_id: TabId) -> Result<()> {
    call(js_inspector_inject(tab_id as f64)).await.map(drop)
}

/// A request (`{"op": ..., ...}`) to the inspector content script in a tab.
pub async fn inspect(tab_id: TabId, request: &serde_json::Value) -> Result<serde_json::Value> {
    let v = call(js_inspect(tab_id as f64, to_js(request))).await?;
    if v.is_null() || v.is_undefined() {
        return Ok(serde_json::Value::Null);
    }
    serde_wasm_bindgen::from_value(v).map_err(|e| e.to_string())
}

/// A URL found on a page (see `collectPageResources` in platform-common.js).
#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct PageResource {
    /// Element type: video, audio, source, track, poster, iframe, frame, embed, object,
    /// script, or "network" (a media request).
    pub kind: String,
    pub url: String,
    pub detail: String,
    /// The frame it was found in.
    pub frame: String,
    pub top: bool,
}

/// Connects to the inspector content script of a tab; `cb` gets its events as JSON (see
/// `inspectorConnect` in platform-common.js).
pub fn inspector_connect(tab_id: TabId, cb: &Function) -> Result<()> {
    js_inspector_connect(tab_id as f64, cb).map_err(js_error)
}

/// Moves the inspector of a tab to `"bottom"` (docked in the page) or `"window"`, and
/// remembers it. The calling inspector page goes away.
pub async fn move_inspector(tab_id: TabId, place: &str) -> Result<()> {
    call(js_move_inspector(tab_id as f64, place)).await.map(drop)
}

pub async fn undock_inspector(tab_id: TabId) -> Result<()> {
    call(js_undock_inspector(tab_id as f64)).await.map(drop)
}

/// A docked inspector page: is it the one the tab's page docked (and not one a website framed)?
pub async fn verify_dock(tab_id: TabId, token: &str) -> Result<bool> {
    Ok(call(js_verify_dock(tab_id as f64, token)).await?.as_bool().unwrap_or(false))
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct AdSignalOut {
    pub kind: String,
    pub url: String,
    pub detail: String,
    pub frame: String,
}

/// Scripts, frames, requests and ad slots (`selectors`) of every frame of a tab.
pub async fn collect_ad_signals(tab_id: TabId, selectors: &[&str]) -> Result<Vec<AdSignalOut>> {
    call_as(js_collect_ad_signals(tab_id as f64, to_js(selectors))).await
}

#[derive(Deserialize, Clone, Copy, Debug, Default)]
#[serde(default)]
pub struct ShotSize {
    pub width: u32,
    pub height: u32,
}

/// A screenshot of an inspected element: `action` "download" (PNG file) or "copy".
pub async fn capture_element(tab_id: TabId, node: u64, action: &str) -> Result<ShotSize> {
    call_as(js_capture_element(tab_id as f64, node as f64, action)).await
}

// ---- network recording / throttling (inspector) ----

/// Starts recording a tab's requests (now, and from the start of every page it loads).
pub async fn net_start(tab_id: TabId) -> Result<()> {
    call(js_net_start(tab_id as f64)).await.map(drop)
}

/// A command for the page's recorder (`{"cmd": "stop" | "start" | "clear" | "replay", ...}`).
pub async fn net_command(tab_id: TabId, cmd: &serde_json::Value) -> Result<()> {
    call(js_net_command(tab_id as f64, to_js(cmd))).await.map(drop)
}

/// Starts recording a tab and reloads it, to record its page from the start.
pub async fn net_reload_and_record(tab_id: TabId) -> Result<()> {
    call(js_net_reload_and_record(tab_id as f64)).await.map(drop)
}

pub async fn net_stop(tab_id: TabId) -> Result<()> {
    call(js_net_stop(tab_id as f64)).await.map(drop)
}

/// Text kept for the browser session (storage.session).
pub async fn session_get(key: &str) -> Result<Option<String>> {
    Ok(call(js_session_get(key)).await?.as_string())
}

pub async fn session_set(key: &str, value: &str) -> Result<()> {
    call(js_session_set(key, value)).await.map(drop)
}

pub async fn get_throttle() -> Result<Vec<crate::netlog::ThrottleRule>> {
    call_as(js_get_throttle()).await
}

pub async fn set_throttle(rules: &[crate::netlog::ThrottleRule]) -> Result<()> {
    call(js_set_throttle(to_js(rules))).await.map(drop)
}

pub async fn collect_resources(tab_id: TabId) -> Result<Vec<PageResource>> {
    call_as(js_collect_resources(tab_id as f64)).await
}

// ---- capture (inspector's Capture view) ----

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct CaptureMediaList {
    pub media: Vec<crate::capture::PageMedia>,
    pub urls: Vec<crate::capture::PageMediaUrl>,
}

/// Media elements and media URLs of every frame of a tab.
pub async fn collect_capture_media(tab_id: TabId) -> Result<CaptureMediaList> {
    call_as(js_collect_capture_media(tab_id as f64)).await
}

/// Scrolls to a media element and outlines it for a moment.
pub async fn capture_flash(tab_id: TabId, frame_id: i64, id: u64) -> Result<()> {
    call(js_capture_flash(tab_id as f64, frame_id as f64, id as f64)).await.map(drop)
}

/// Opens a capture window; `params` become its query (see web/capture.html).
pub async fn open_capture(params: &std::collections::BTreeMap<&str, String>) -> Result<()> {
    call(js_open_capture(to_js(params))).await.map(drop)
}

/// storage.session entries whose keys start with `prefix`: (key, text).
pub async fn session_list(prefix: &str) -> Result<Vec<(String, String)>> {
    call_as(js_session_list(prefix)).await
}

/// Asks a capture window (by its id) to do something ("stop").
pub async fn capture_command(id: &str, cmd: &str) {
    let _ = call(js_capture_command(id, cmd)).await;
}

// ---- capture window (`smCapture`, web/capture-engine.js) ----

/// A request to the capture engine; arguments and result are JSON.
pub async fn capture_call(name: &str, args: &serde_json::Value) -> Result<serde_json::Value> {
    let v = call(js_capture_call(name, &args.to_string())).await?;
    serde_json::from_str(&v.as_string().unwrap_or_else(|| "null".into())).map_err(|e| e.to_string())
}

/// `cb` gets the engine's events as JSON.
pub fn capture_set_listener(cb: &Function) -> Result<()> {
    js_capture_set_listener(cb).map_err(js_error)
}

/// The first `n` bytes of a take.
pub async fn capture_head(take: u32, n: usize) -> Result<Vec<u8>> {
    let v = call(js_capture_head(take as f64, n as f64)).await?;
    Ok(js_sys::Uint8Array::new(&v).to_vec())
}

/// Replaces the first `old_len` bytes of a take with `bytes`. Returns its new size.
pub fn capture_replace_head(take: u32, bytes: &[u8], old_len: usize) -> Result<u64> {
    Ok(js_capture_replace_head(take as f64, bytes, old_len as f64).map_err(js_error)?.as_f64().unwrap_or(0.0) as u64)
}

/// What a worker job (see [`crate::worker`]) gave back.
pub enum WorkOut {
    Text(String),
    Bytes(Vec<u8>),
}

/// Runs a job on the page's worker thread. `Err`: it didn't run there (run it here).
pub async fn work(op: &str, text: &str, bytes: &[u8]) -> Result<WorkOut> {
    let v = call(js_work(op, text, bytes)).await?;
    match v.as_string() {
        Some(s) => Ok(WorkOut::Text(s)),
        None => Ok(WorkOut::Bytes(js_sys::Uint8Array::new(&v).to_vec())),
    }
}

/// Sends `"pause"` / `"resume"` to the media content script of every frame of a tab.
/// `audio` includes audio-only media. Tabs without the content script are ignored.
pub async fn media_command(tab_id: TabId, cmd: &str, audio: bool) {
    let _ = call(js_media_command(tab_id as f64, cmd, audio)).await;
}

/// Sends `"stop"` / `"resume"` to the media content script of every frame of a tab.
pub async fn stream_command(tab_id: TabId, cmd: &str) {
    let _ = call(js_stream_command(tab_id as f64, cmd)).await;
}

/// Holds back the media data (stream manifests and segments, media files) of these tabs,
/// and lets that of any other tab through again.
pub async fn set_stream_holds(tab_ids: &[TabId]) -> Result<()> {
    call(js_set_stream_holds(to_js(tab_ids))).await.map(drop)
}

/// Stores the stream settings for the media content script.
pub async fn set_stream_config(config: &serde_json::Value) -> Result<()> {
    call(js_set_stream_config(to_js(config))).await.map(drop)
}

// ---- cookies / site data ----

pub async fn get_all_cookies() -> Result<Vec<Cookie>> {
    call_as(js_get_all_cookies()).await
}

/// Starts removing all cookies concurrently; returns how many succeeded.
pub async fn remove_cookies(cookies: &[CookieRemoval]) -> (usize, Vec<String>) {
    let promises = js_sys::Array::new();
    for c in cookies {
        match js_remove_cookie(to_js(c)) {
            Ok(p) => {
                promises.push(&p);
            }
            Err(e) => {
                promises.push(&Promise::reject(&e));
            }
        }
    }
    let settled = match JsFuture::from(Promise::all_settled(&promises)).await {
        Ok(v) => js_sys::Array::from(&v),
        Err(e) => return (0, vec![js_error(e)]),
    };
    let mut ok = 0;
    let mut errors = Vec::new();
    for r in settled.iter() {
        let status = js_sys::Reflect::get(&r, &"status".into()).ok().and_then(|s| s.as_string());
        if status.as_deref() == Some("fulfilled") {
            ok += 1;
        } else if errors.len() < 3 {
            let reason = js_sys::Reflect::get(&r, &"reason".into()).unwrap_or(JsValue::UNDEFINED);
            errors.push(format!("cookie removal failed: {}", js_error(reason)));
        }
    }
    (ok, errors)
}

/// Removes non-cookie site data. `hosts == None` means every site. Returns warnings.
pub async fn remove_site_data(hosts: Option<&[String]>, types: &DataTypes) -> Result<Vec<String>> {
    let hosts = match hosts {
        Some(h) => to_js(h),
        None => JsValue::NULL,
    };
    call_as(js_remove_site_data(hosts, to_js(types))).await
}

/// How clearing site data from inside open pages went.
#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct PageClear {
    pub cleared: usize,
    /// Tabs that couldn't be scripted (browser pages, the add-on store...).
    pub failed: usize,
    pub error: Option<String>,
}

/// Clears the site data of open tabs from inside their pages (every frame). With `lock`,
/// the pages are first stopped from saving any more: reload them right after.
pub async fn clear_page_data(tabs: &[TabId], types: &DataTypes, lock: bool) -> Result<PageClear> {
    call_as(js_clear_page_data(to_js(tabs), to_js(types), lock)).await
}

// ---- storage ----

pub async fn storage_get(key: &str) -> Result<Option<String>> {
    Ok(call(js_storage_get(key)).await?.as_string())
}

pub async fn storage_set(key: &str, value: &str) -> Result<()> {
    call(js_storage_set(key, value)).await.map(drop)
}

// ---- database (IndexedDB; see persist.rs)

pub async fn db_open() -> Result<()> {
    call(js_db_open()).await.map(drop)
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct DbLoad {
    pub header: Option<String>,
    pub tabs: Vec<crate::persist::TabRecord>,
}

pub async fn db_load() -> Result<DbLoad> {
    call_as(js_db_load()).await
}

/// Writes a plan (see `persist.rs`) and the state, in one transaction.
pub async fn db_write(header: &str, plan: &crate::persist::WritePlan) -> Result<()> {
    call(js_db_write(
        header,
        to_js(&plan.puts),
        to_js(&plan.dels),
        plan.clear,
        to_js(&plan.del_sessions),
        to_js(&plan.snap_puts),
        to_js(&plan.snap_dels),
    ))
    .await
    .map(drop)
}

/// The snapshots (with their tabs) of these sessions.
pub async fn db_load_snapshots(sessions: &[crate::model::Id]) -> Result<Vec<crate::persist::SnapRecord>> {
    call_as(js_db_load_snapshots(to_js(sessions))).await
}

/// The state, the active session's tabs and every open tab (what the background keeps).
pub async fn db_load_partial() -> Result<DbLoad> {
    call_as(js_db_load_partial()).await
}

/// Every tab of these sessions.
pub async fn db_load_sessions(sessions: &[crate::model::Id]) -> Result<Vec<crate::persist::TabRecord>> {
    call_as(js_db_load_sessions(to_js(sessions))).await
}

pub async fn db_clear() -> Result<()> {
    call(js_db_clear()).await.map(drop)
}

pub async fn db_get_vectors(session: crate::model::Id) -> Result<Option<String>> {
    Ok(call(js_db_get_vectors(session as f64)).await?.as_string())
}

pub async fn db_put_vectors(session: crate::model::Id, json: &str) -> Result<()> {
    call(js_db_put_vectors(session as f64, json)).await.map(drop)
}

pub async fn db_delete_vectors(sessions: &[crate::model::Id]) -> Result<()> {
    call(js_db_delete_vectors(to_js(sessions))).await.map(drop)
}

pub async fn storage_remove(keys: &[String]) -> Result<()> {
    if keys.is_empty() {
        return Ok(());
    }
    call(js_storage_remove(to_js(keys))).await.map(drop)
}

/// A page's title and visible text (at most `max_chars`).
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct PageText {
    pub title: String,
    pub text: String,
}

pub async fn page_text(tab_id: TabId, max_chars: usize) -> Result<PageText> {
    call_as(js_page_text(tab_id as f64, max_chars as f64)).await
}

/// Sends an HTTP request from the extension. Network failures come back as status 0.
pub async fn http_request(req: &crate::ai::HttpRequest, timeout_ms: u32) -> crate::ai::HttpResponse {
    match call_as(js_http_request(to_js(req), timeout_ms as f64)).await {
        Ok(r) => r,
        Err(e) => crate::ai::HttpResponse { status: 0, body: e },
    }
}

/// A request to the sync hub (see `smPlatform.syncRequest`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncRequest<'a> {
    pub hub: &'a str,
    /// The secret of the sync code.
    pub code: &'a str,
    pub method: &'a str,
    pub name: &'a str,
    pub body: Option<&'a str>,
    /// GET: answer 304 if it's still this version. PUT: only if it is ("" : if there's none).
    pub etag: Option<&'a str>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct SyncReply {
    pub status: u16,
    pub etag: String,
    pub body: String,
}

/// Sends a request to the sync hub, encrypting what's sent and decrypting what's received.
pub async fn sync_request(req: &SyncRequest<'_>) -> Result<SyncReply> {
    call_as(js_sync_request(to_js(req))).await
}

pub fn random_bytes(n: usize) -> Vec<u8> {
    js_random_bytes(n as u32)
}

// ---- alarms ----

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Alarm {
    pub name: String,
    pub period_in_minutes: Option<f64>,
}

pub async fn get_alarms() -> Result<Vec<Alarm>> {
    call_as(js_get_alarms()).await
}

pub async fn create_alarm(name: &str, period_minutes: f64) -> Result<()> {
    call(js_create_alarm(name, period_minutes)).await.map(drop)
}

pub async fn clear_alarm(name: &str) -> Result<()> {
    call(js_clear_alarm(name)).await.map(drop)
}

// ---- UI <-> background messaging ----

pub async fn send_command(cmd: &Command) -> Response {
    let payload = match serde_json::to_string(cmd) {
        Ok(p) => p,
        Err(e) => return Response::err(e.to_string()),
    };
    match call(js_send_message(&payload)).await {
        Ok(v) => match v.as_string() {
            Some(s) => serde_json::from_str(&s).unwrap_or_else(|e| Response::err(format!("bad response: {e}"))),
            None => Response::err("no response from background"),
        },
        Err(e) => Response::err(e),
    }
}

/// Opens (or focuses) the manager page, optionally at a view name (`""` = default).
pub async fn open_manager(view: &str) -> Result<()> {
    call(js_open_manager(view)).await.map(drop)
}

// ---- files / clipboard ----

#[derive(Deserialize)]
pub struct PickedFile {
    pub name: String,
    pub text: String,
}

/// Lets the user pick a text file. `Ok(None)` when cancelled.
pub async fn pick_text_file(accept: &str) -> Result<Option<PickedFile>> {
    let v = call(js_pick_text_file(accept)).await?;
    if v.is_null() || v.is_undefined() {
        return Ok(None);
    }
    serde_wasm_bindgen::from_value(v).map(Some).map_err(|e| e.to_string())
}

pub async fn read_clipboard() -> Result<String> {
    Ok(call(js_read_clipboard()).await?.as_string().unwrap_or_default())
}

pub fn download_text(filename: &str, text: &str, mime: &str) -> Result<()> {
    js_download_text(filename, text, mime).map_err(js_error)
}
