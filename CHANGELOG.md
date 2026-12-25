# Release notes

All notable changes to Session Manager. This file is compiled into the extension and shown on its "What's new" page.

## [0.17.0] - 2026-12-25

### New
- Sync between your devices over your local network, Firefox and Chrome alike: sessions, tabs with their tags and summaries, workspaces, rules and the snapshots you save, and optionally settings and clean-up rules. Other devices' tabs arrive as saved tabs: none of your open tabs are opened, closed or changed. Off by default; set it up in *Settings → Sync*.
  - One computer that is usually on runs a small program, the sync hub (see *Sync between devices* in the README).
  - Everything is encrypted in the browser with your sync code before it's sent, and the hub never gets the code. Keep it like a password.
- *↺ Restore → 📤 Send to my other devices*: send the tabs open in a session, and those Restore would bring back, to your other devices. Nothing is sent until you press it. They show up in the *↺ Restore* menu there, to open as they were, unloaded or loaded.

## [0.16.0] - 2026-11-21

### New
- *↺ Restore* can bring the tabs back *as they were*: tabs that were loaded when they closed load again, and hibernated ones come back unloaded. The menu shows how many of each. Tabs closed before this version come back unloaded.

## [0.15.1] - 2026-11-20

### Changed
- Snapshots are now kept in the browser's database too: each is saved once, and its tabs are only read when you restore it, open the Snapshots view of its session, or save it to a file. Your snapshots move there by themselves. Saving sessions to a file no longer needs every session loaded in the page.

### Fixed
- Tagging or grouping tabs got slower the more tabs you had saved, in every session: it now only looks at the tabs you changed.

## [0.15.0] - 2026-11-20

### New
- *↺ Restore* in the session header and the popup reopens the tabs that were open when the session's tabs were last closed (window closed or browser quit), unloaded or loaded. Tabs you closed yourself are left out. Restoring a session starts a new set, so older closed tabs don't come back with it.
- AI summaries: add an AI provider in *Settings → AI & search* (OpenAI-compatible: OpenAI, Ollama, LM Studio, OpenRouter…; or Anthropic) and *✨ Summarise* selected tabs, or have pages summarised as they load. The summary is saved as the tab's description and shows on hover. Off by default: nothing is sent until you turn it on. Sites can be excluded, and how much page text is sent is limited.
- Search by meaning: the *✨* button in the search bar finds tabs about what you type, over titles, sites and summaries. Uses the provider's embedding model if it has one, otherwise vectors computed on your computer. `desc:` searches summaries as text.
- *Settings → Recording & storage*: switch off what you don't need — last used times, open / close / load times, the last open tabs, the pop-up and clean-up logs, and the database. Turning something off never deletes what was saved.

### Changed
- Your sessions are now kept in the browser's database (IndexedDB) instead of one storage entry: a change saves only the tabs that changed. Your sessions move there by themselves when you update (tab order included); switching *Save in the browser's database* off moves them back.
- Much less memory and work with many tabs: the extension keeps only the active session and open tabs in memory, pages load only the sessions they show, and replies to actions no longer carry every tab. Other sessions' saved tabs are read when you view, search or change them.

### Fixed
- Closing the last tab of a window removed it from the session only as a window closing: it stayed as a saved tab and turned up in `closed:` searches. It's now removed like any closed tab.

## [0.14.0] - 2026-11-07

### New
- Stop a site from saving data: *🚫 Stop it saving data* in the popup (next to *Clear this site's data*). The site and its subdomains can still be used, but forget everything when their pages close or reload:
  - their local and session storage, and the cookies their scripts set, last only as long as the page;
  - the cookies the server sends, and those other sites set while you're on it, are removed as they arrive;
  - IndexedDB, offline caches and service workers are refused.

  What the site saved before is cleared and its tabs reload. *✅ Let it save data* undoes it. The sites are listed in *Cookies & site data*, where you can also add one by name.

## [0.13.0] - 2026-11-07

### New
- *🧹 Clear this site's data* at the top of the popup: one click removes the current site's cookies and stored data, and reloads its tabs (untick *Reload* to leave them).

### Changed
- Clearing a tab's site now covers the whole site with its subdomains (`www.`, `m.`, `login.`…), in every open tab of it, not just the exact address.
- Site data is now also cleared from inside open pages, in all their frames. This removes session storage and `window.name`, which the browser can't clear from outside, and the storage of embedded frames from other sites. When the tabs are reloaded afterwards, they are first stopped from saving again, so a page can't put back what it still holds in memory, such as a count of the links you opened.
- Cookies that other sites (ads, embeds) set while you were on a site are removed with it.
- *Run* on a cleanup rule and the quick clean-ups (all open tabs' sites, all domains) also clear inside open tabs, without reloading them. Scheduled rules don't, and hibernated tabs are left asleep.

## [0.12.0] - 2026-11-07

### New
- Sort tabs by time: *View* → *Sort tabs by* lists each section by when tabs were last used, first opened, last opened, closed, loaded (opened or woken from hibernation) or unloaded (hibernated or closed), newest or oldest first. Rows show the time, e.g. "opened 3 h ago". Tabs open before this version get these times the next time they're opened, closed, hibernated or woken.
- Search by time: `used:`, `added:`, `opened:`, `closed:`, `loaded:` and `unloaded:` take how long ago (`opened:2h`, `closed:>1w`, `used:1d..1w`), a calendar period (`today`, `yesterday`, `week`, `lastweek`, `month`, `lastmonth`, `year`, `lastyear`) or dates in your local time (`2026-11-01`, `2026-11`, `<2026-11-01`, `2026-11-01..2026-11-05`). Weeks start on Monday. Durations, including `idle:`, also take months (`mo`) and years (`y`).

### Fixed
- The search field in *Tabs* lost focus when you typed the first letter.

## [0.11.5] - 2026-11-02

### Changed
- The manager, sidebar, popup and inspector use less CPU and memory with many tabs: they no longer copy all your sessions, or redo searches, duplicate checks and sorting, on every redraw.
- Closing or opening many tabs at once saves once instead of once per tab.
- The inspector's Network view stays fast with thousands of requests. Very long bodies, and very long HTML or text in the Elements view, show their first 50 KB (copying still gives all of it). The log keeps the latest 64 MB of bodies; older ones are dropped, with a note.
- The network recorder does no work while it isn't recording, and keeps a bounded amount for replays (binary WebSocket messages over 64 KB can't be replayed).
- Firefox: script files pass through the debugger filter as they load, instead of being held until their last byte.
- Cookie cleanup rules that run "whenever a new value is set" cost almost nothing when there are none.

### Fixed
- Cropped tab recordings, frames in pages and the inspector's highlight kept running work in the page after they were done.
- Replaying a stopped stream only copies frames of live streams, not of every playing video.

## [0.11.4] - 2026-11-01

### Changed
- Searching many tabs no longer slows down the manager and the sidebar: the search runs on a background thread, and only when what you typed or your tabs change.
- Large imports (files or pastes over 64 KB) are read on a background thread, so the page stays responsive; "Reading…" shows meanwhile.
- Finished WebM recordings get their length written in on a background thread.

## [0.11.3] - 2026-11-01

### Changed
- *Stop stream* is only for live streams now: normal videos get no button and aren't stopped (they still count as playing media, e.g. for the media limit). A video counts as live when it says so, or when its length or seekable range keeps moving forward while it plays.
- Pausing a live stream with the player's own pause button also stops its data; its play button resumes it.

### Fixed
- The browser could freeze when opening or switching tabs: every change saved all sessions with their snapshots and the tabs' icons. Snapshots are now saved apart, only when they change, and tab icons (never shown) aren't kept; page loads are saved together with other frequent changes.
- Pages could load slowly in Firefox while a stream was stopped: the requests of every tab waited for the extension. Only the stopped tab's requests are looked at now.
- Stopping a stream didn't stop its data on sites that serve the stream's pieces as plain binary files.

## [0.11.2] - 2026-11-01

### New
- Settings → *Performance*: turn off the features that work in every page or on every tab change: stream controls, the replay of stopped streams, the media limit, page guards and workspaces as tab groups. With the stream controls and the media limit off, no media script runs in pages at all.

### Improved
- Opening many unloaded tabs (a workspace's or a session's saved tabs) no longer slows the browser down or takes a lot of memory: their changes are saved together instead of tab by tab, and open sidebars and popups only read the newest state. The same goes for tabs restored at startup and the tabs of a closing window.
- Video previews (thumbnails that play when you hover them) no longer slow pages down: they don't count as playing media, get no *Stop stream* button and aren't replayed. The button's hover check runs a few times a second instead of on every mouse move.
- The replay of stopped streams scales its frames with the browser (off the page's main thread) and frees them right away.

## [0.11.1] - 2026-11-01

### Improved
- Uses less CPU and memory while you browse. Playback changes (previews, ads), title and icon updates and tab switches are saved together at most once a second instead of one by one, so open sidebars and popups update less often. Changes you see (navigating, moving a tab to a workspace, switching workspaces) are still saved right away.
- The *Stop stream* button costs nothing on pages without a playing video, and the replay of stopped streams copies at most 10 frames a second, only of the biggest playing video and only while its tab is shown.

## [0.11.0] - 2026-11-01

### New
- Stop a live stream to save data: ⏸ *Stop stream* on a playing video (shown when you hover it), next to its tab in the sidebar and the popup, or in the tab's menu. Its videos pause and its video and audio data is held back until you resume it (▶). In Firefox the requests wait, so the player doesn't see an error; Chrome blocks them, and the page reloads if the player doesn't recover when you resume. A live stream resumes at its live edge.
- ⏸ in the sidebar's footer stops the streams of every background tab at once; the tab you're using keeps playing.
- Optionally, a stopped video shows a low-resolution loop of its last frames (Settings → *Stopped streams*: resolution and number of frames). It's only a picture, kept in the page's memory: no data.
- Close a tab but keep it: 💾 next to a tab in the sidebar (or *Close, keep saved* in its menu) closes it, and it stays in its session and workspace as a saved tab.

### Fixed
- *Remove debugger traps* could stop pages from working, e.g. a video player that never started: code that names `debugger` as a property (`{ debugger: 1 }`) was changed into code that doesn't run. Only `debugger` statements are removed now, and code that would only run unchanged is left as it is.
- With *Collapse the other workspaces*, a workspace's tab group you expanded collapsed again a moment later. Groups now collapse when you switch to another workspace, and otherwise stay as you leave them.
- The sidebar shows which tabs play media (🔊) also when the media limit is off.

## [0.10.0] - 2026-11-01

### New
- Import URLs that are enclosed in single or double quotes: a quoted URL keeps its commas, so `'https://example.com/watch?v=1,2'` is one URL, and a list quoted as a whole (`"https://a.com, https://b.com"`) is still split inside.
- Import a CSV or TSV file with a header row: pick the column that holds the URLs. Each column shows how many URLs it has, the best one is chosen first, and quoted fields, commas inside them and semicolon- or tab-separated files are read properly.

## [0.9.0] - 2026-11-01

### New
- Inspector, Ads: the ad networks a page writes into its own code are found now, not only the ones behind the scripts and frames it loads. Inline ad tags and base64-encoded ad payloads are read, and the networks they name are listed (Monetag, AdMaven, PopAds, ExoClick's PopMagic, AdWheel…), with the tag hosts they build.
- Inspector, Ads: third-party tag hosts that do not name a network are listed by what they are — the `/<token>/<zone>` shape of self-hosted pop-under tags, `/tag.min.js` and `/popunder1000.js` tag libraries, `/iframe/<hex>` banner frames, `/go/<id>?subid=…` direct-link redirects and VAST video ad requests — so a page like a streaming site no longer looks ad-free just because its ad tags come from throwaway domains.

### Improved
- Inspector, Ads: more of the networks these sites use are recognised, including their newer tag domains: Monetag's `llvpn.com`, AdMaven's CloudFront tags (by their `rzqfd` / `zgiqd` zone parameter), PopAds' `predictivadnetwork(s).com` and `displayvertising.com`, ExoClick's `exacdn.com` (PopMagic), AdWheel's `animeapp.org`, Adsterra's `highperformanceformat.com` and `effectivecreativeformat.com`, HilltopAds' `humbleparticular.com`, and OnClickA, RichAds and AdCash's tag domains.
- Inspector, Ads: on shared hosts (CloudFront and other CDNs) a blocking rule names the tag's own host instead of the whole CDN. An unnamed host's badge says where it was found ("ad tag", "from page code").
- Inspector, Ads: the empty state points at ⟳ Refresh, which reads the page again for ads that load after it (late tags, or on a click).

## [0.8.4] - 2026-11-01

### New
- Be in no workspace: "◌ No workspace" in the sidebar's switcher (it replaces "All"), or ⇄ on the "No workspace" header in the Tabs view. It goes to your most recently used tab outside workspaces, and new tabs stay out of workspaces.
- The sidebar lists only the current workspace's tabs (in no workspace, the tabs outside workspaces); a search still looks through every workspace.
- Sidebar: drop a tab on a workspace in the switcher to move it there, or on "◌ No workspace" to take it out of its workspace.

## [0.8.3] - 2026-10-29

### Fixed
- Removing tabs (and other changes) could seem not to work: the tab list sometimes kept showing the tabs until you moved the mouse, or until the next change. A page could get an older copy of the tabs after a newer one and show it; it now keeps the newest.

## [0.8.2] - 2026-10-28

### New
- Select several tabs in the Tabs view: tick their boxes, Ctrl-click them, Shift-click for a range, Ctrl+A for all listed (Esc clears), or ☑ on a workspace's header for its tabs. A bar at the bottom acts on them: move them to a workspace or out of theirs, open the closed ones unloaded, hibernate, tag, group, move to another session, stop tracking, or close them. Dragging a selected tab onto a workspace moves them all.
- Sidebar: ◌ takes a tab out of its workspace, 🗙 closes a tab and 🗑 deletes a saved one (both also take it out of the session and its workspace). Right-click a tab for all of these, and to move it to another workspace.
- Tabs view: ◌ on a tab takes it out of its workspace.

## [0.8.1] - 2026-10-28

### New
- Open a workspace's saved tabs: ⤓ on a workspace's header (in the tab list, or in the sidebar when it shows saved tabs) opens its closed tabs listed there, and "⤓ Open its closed tabs" in the workspace's settings opens all of them in the session. They open unloaded and in the background, in their workspace, and load when you select them.

## [0.8.0] - 2026-10-28

### New
- Inspector, Capture: the video and audio of a page and all its frames, and the streams (HLS, DASH) and media files it loads. Record one, or save one, in a capture window that keeps going when the page reloads.
- Record a video's own stream (picture and sound as the page decodes them, without what's drawn over it), its picture only, or its sound only, as WebM (or MP4 where the browser can). Options: from the start, stop at the end, pause and resume, and "listen here" (silence it in the page and hear it in the capture window instead). Recordings play in the window while they're made, and can be seeked in once saved.
- Or record what the browser shows: choose the tab once, and only the video's area is kept, following it as the page scrolls (videos in the page or in a frame of it). Browsers black out protected (DRM) video in captures, and the extension leaves that as it is.
- Save a stream as it is, in its original quality and faster than playing it: choose the quality and the sound track (and subtitles for DASH); picture and sound that the stream keeps apart are saved as separate files. Its pieces are fetched the way the page's own player fetches them. Encrypted and protected streams are not saved.
- Open any media URL (a file, an .m3u8 or an .mpd): play it in the capture window, save it, or record it while it plays.
- Send what you captured on: save it as a file, upload it to an address of your own (PUT or POST, as the body or a form field, with your own headers such as Authorization), play it on another sound output (speakers, headset), in picture-in-picture or full screen.
- The Capture view lists the open capture windows, with what they're doing; bring one to the front or stop it from there.

## [0.7.0] - 2026-10-27

### New
- Inspector, Network: record the page's requests (fetch, XHR, WebSocket connections and messages, beacons) with their headers, bodies, responses, timing and the code that made them. Filter by type or text; copy URLs, bodies, responses, or a request as cURL or fetch().
- Replay a request, or all of those listed (with a pause between them), into the page: an XHR goes out again and the page's own code handles the new response; a received WebSocket message is delivered to the page again, a sent one sent again; fetch and beacon requests are sent again from the page.
- Recording goes on when the page reloads or navigates, from each page's first request; the log keeps every page's requests, marked by page. Requests of an earlier page can be sent again from what was recorded. Reload and record catches the current page from its start too.
- Throttling: hold back every request, or the requests matching a pattern ("this request", "requests like this", or your own `*` pattern, optionally one method), by a delay you choose. A rule applies to the current tab only (until it closes) unless you keep it for every tab of the site. Rules can be edited (pattern, method, delay, scope) and stay on across reloads. Firefox throttles directly; Chrome does it through its debugger (the extension now asks for that permission when installed or updated) and shows its "debugging this browser" bar while a throttled page is open.
- Network settings (⚙): delay of new rules, pause between replays, whether new rules apply to the tab or to every tab, start recording when the view opens, keep the log across reloads.

### Improved
- Reloading the page no longer restarts the inspector: a window keeps showing the page until the new one is read and selects the same element again; a docked inspector comes back as soon as the page starts loading, on the view, selection, recording and log it had.
- Firefox: the inspector docked at the bottom of the page now works (it showed "Loading…").

## [0.6.0] - 2026-10-27

### New
- Stop ads that hijack the play button (Page guards): clicks on a video player, or on an invisible layer over the page, can't open windows or tabs. A layer laid over the player to catch your click is switched off, so the click starts the video instead.
- Open frame in new tab: right-click any iframe or frame in a page.
- Inspector, Ads: the ad networks a page runs (pop-up networks, display, native, video, exchanges, verification), found in the scripts, frames, requests and ad slots of all its frames and in the tabs it opened, with one-click rules to block a network on the site or everywhere.
- The inspector opens docked at the bottom of the page: 🗗 moves it to its own window, ⬓ docks it again; the choice is remembered, and a docked inspector comes back when the page reloads or navigates. Drag its top edge to resize it.
- The inspector is live: the element tree and the selected element's details follow changes to the page, and it reconnects by itself after a reload.
- Selected elements stay highlighted on the page, with their name and size, and the highlight follows them as the page scrolls.
- Right-click menus in the inspector: copy an element's HTML, inner HTML, text, the text selected on the page or in the inspector, its CSS selector, JS path or XPath, its attributes or computed styles; open or copy a frame's URL; scroll to, select, photograph or delete it. Attribute, style, HTML and source lines have their own copy menus.
- Element screenshots: save a PNG of an element, or copy it, even when it's taller than the window.

## [0.5.0] - 2026-10-27

### New
- Page guards (a new view): protections that run inside pages before the pages' own scripts, with a list of sites to leave alone.
- Pop-ups and ad tabs: block windows and tabs a page opens without a click, or from code that catches clicks anywhere on the page (pop-under ad scripts).
- Custom rules: block a script by its URL (only on chosen sites if you like), close tabs that pages open to an ad site, or block every pop-up on a site. A list of tabs opened by pages turns an ad tab into a rule in one click.
- Always allow right-click, and optionally selecting and copying text, on pages that block them.
- Remove debugger traps: `debugger` statements that pages build at runtime no longer freeze the page when the developer tools are open. In Firefox, also those in script files.
- Hide the developer tools from pages that look for them (window size, console tricks, blocked shortcuts).
- Inspector: inspect any page in a separate window, without the browser's developer tools. Pick elements, browse the DOM, and see attributes, size, computed styles and HTML. Search with CSS selectors, delete elements, and read the page source. Open it with Alt+Shift+I, 🔬 in the popup, or from a tab.
- Media & frames: every video, audio, source, subtitle, iframe, frame, embed and script URL of the page and its frames, plus the streams behind blob: videos. Grouped by element type and searchable, with copy, open and "block this script".

## [0.4.0] - 2026-10-27

### New
- Workspaces as tab groups: each workspace's tabs sit in a native tab group with its icon, name and color. Dragging a tab into or out of a group moves it between workspaces. Optionally, only the group of the workspace you're in stays open.
- Workspace sidebar (Firefox sidebar, Chrome side panel): the window's tabs listed by workspace, a workspace switcher, and new tabs per workspace. Open it with Alt+Shift+W or from the popup.
- Switch workspaces from the sidebar, the Tabs view or a workspace's settings. The current workspace follows the tab you use, and new tabs can join it.
- Firefox: hide the tabs of other workspaces, so the tab bar only shows the current workspace. Optionally show the workspace in the window title.
- Firefox: a step-by-step guide in Settings to hide Firefox's own tab bar with userChrome.css, naming the preference to change and providing the stylesheet to copy or download.

## [0.3.0] - 2026-10-27

### New
- Workspaces: group tabs into named workspaces with a color and an icon. They are shared by all sessions, and the Tabs view lists tabs by workspace.
- Click a workspace's header to open its settings: name, icon, color, rules, and actions. Drag tabs onto a header to move them there.
- Workspace rules add tabs automatically when they open or change: by site (domain, host, URL prefix, glob or regex), by group (including the browser's own tab groups), by tag, or by any search. Tabs you placed by hand stay where you put them.
- Search in one workspace or across all of them: a workspace filter in the search options, and `ws:name` in the search box.
- Hibernate tabs to free memory: all tabs, this session's, a workspace's, the tabs matching a search, or tabs not used for a while. "Force hibernate" includes pinned tabs and tabs playing media. Hibernated tabs stay in the tab strip and are marked in the list.
- Media limit: let videos play only in the active tab, or in at most N background tabs. Paused media resumes when you switch back to its tab. Audio and picture-in-picture can be included or exempt.
- New search filters: `is:hibernated`, `is:playing` and `idle:30m` / `idle:2h` / `idle:1d`.

### Improved
- Customize the tab list from the View menu: group by workspace, domain, host, group, tag or nothing; compact one-line rows; show or hide tag and group chips. The choice is remembered.
- The quick switcher shows each tab's workspace and whether it is hibernated, and can hibernate a tab.

## [0.2.0] - 2026-10-26

### New
- Quick switcher in the toolbar popup: type to search the session, use ↑/↓ and Enter to jump to a tab, Esc to close. Open it with Alt+Shift+S.
- Snapshots: save a session's tab list as a named revision, see what changed since, and restore it (replace, add the missing tabs, or open as a new session). Optional automatic snapshots.
- Save sessions to disk as .json (optionally with snapshots), or the URL list as .txt.
- Import saved sessions, or comma separated URL lists from a file, the clipboard or a paste. Files can also be dropped onto the manager.
- Duplicate tabs: find and remove tabs showing the same page, with adjustable matching, an `is:duplicate` search filter, and an optional "prevent duplicates" mode.
- "What's new" page with these release notes, and a NEW badge on the toolbar icon after an update.
- Clear cookies & site data from the toolbar popup: for the current tab (🧹 menu, cookies only or everything, optionally reloading the tab), or for any open tab in the list.
- Remove duplicate tabs automatically when the browser restarts and restores its tabs, and/or when a session's tabs are reopened. Tabs restored after a restart go back to the session they were saved in.

### Improved
- Modern look with dark and light themes (follows the system, or pick one).
- The full manager has a sidebar with all sessions and views.
- Tab rows show the site, open/unloaded state, group and tags. Actions appear on hover.
- Search options and bulk actions stay out of the way until needed.
- Notifications appear as small toasts.

### Fixed
- Clicking anywhere on a tab row now switches to the tab (previously only the title text was clickable).
- Switching to a tab whose browser tab had gone away reopens it instead of failing.

## [0.1.0] - 2026-10-26

### New
- Sessions: open tabs are added to the active session automatically, and closing a tab removes it. Tabs of a closed window are kept unloaded.
- Switch the active session without loading its tabs. Load a session's tabs unloaded, in a new window, or fully. Find the last used tab of a session.
- Search by keyword, title, URL, host, domain, tag or group, with exact, prefix, suffix, glob and regex matching, negation and state filters. Results can be limited to certain groups.
- Tag, group, move or remove every tab that matches a search.
- Re-organize browser tabs by domain, host, group or tag, optionally as native tab groups and automatically. Rules tag and group tabs by URL pattern.
- Clean cookies, cache and site storage per host, domain, URL prefix, glob or regex, for all open tabs, or for all domains, with sites to keep. Rules can run on an interval or remove cookies as soon as a site sets them.
- Firefox and Chrome builds from one Rust + egui + WebAssembly code base.
