# Plan: Client-Server Architecture (`loomd` + Multi-Server Clients)

Status: proposed

## Problem

Today `loom-ui` (`loom-desktop`) is a monolith that owns every part of Loom in one GUI process:

- `SqliteStore` (workstreams, sessions, tickets, questions, hosts, graph positions, remote devices)
- `SessionManager` (`loom-harness`) — local Rex/PTY sessions **and** SSH/Rex sessions to remote machines
- `TrackerSyncService` (`loom-tracker`, Linear and Huly)
- `ControlServer` (local Unix socket `$XDG_RUNTIME_DIR/loom/control.sock` for `loom` CLI and `loom mcp`)
- `RemoteController` / `RemoteServer` (`loom-remote`, WSS on port 7520 for the Android app)
- `loom-term` embedded terminals (in-process `egui` widget directly attached to `LiveTerminal`)
- Desktop notifications (`notify-send`)

This coupling causes several pain points:

1. **Closing the desktop GUI stops everything**: Remote Control (Android), the `loom` CLI / MCP control socket, tracker sync, and notification watching all die when `loom-desktop` closes.
2. **Fragile multi-machine SSH proxying**: Managing remote machines requires SSH `ControlMaster` multiplexing, remote Rex socket forwarding, reverse-forwarding `$LOOM_CONTROL_SOCK` (`ssh_control.rs`), and shelling out over SSH for directory listing, git worktrees, agent probing, and session history.
3. **Single-server mobile experience**: Android pairs with multiple computers but can only connect to one at a time via a switcher, instead of showing one unified Board and Inbox across all machines.
4. **Headless machines can't run Loom natively**: A build box or remote Linux server cannot run Loom without a desktop session.

## Goal

Move Loom to a proper **client-server model**:

- **`loomd` (server daemon)**: Runs on every machine you want to manage (desktop, laptop, headless Linux server) as a standalone `systemd --user` service, and is auto-started locally by `loom-desktop` if not already running. Each `loomd` manages **only its own local machine** (local Rex/PTY, local git worktrees, local dirs & history, local SQLite DB, optional tracker sync, local Unix control socket, and WSS remote gateway).
- **`loom-desktop` and `mobile/android` (unified multi-server clients)**: Connect simultaneously to 1..N `loomd` servers (local over Unix socket, remote over WSS with TLS pinning & pairing tokens) and merge them into a single unified **Board**, **Inbox**, **Graph**, **Tracker**, and **Session History** view.
- **`loom` CLI & `loom mcp`**: Continue talking to the local `loomd` over `$LOOM_CONTROL_SOCK` with no breaking changes for agent orchestration.
- **Full-fidelity desktop terminals**: `loomd` streams raw PTY/Rex terminal bytes (+ initial attach replay) so `loom-desktop` keeps native `loom-term` (local scrollback, smooth selection, mouse, local theme, low latency), while Android continues receiving diffed `terminal.frame` snapshots.

## High-Level Architecture

```
┌─────────────────────────────────┐      ┌─────────────────────────────────┐
│ Machine A (local workstation)   │      │ Machine B (laptop / build box)  │
│                                 │      │                                 │
│  ┌───────────────────────────┐  │      │  ┌───────────────────────────┐  │
│  │          loomd            │  │      │  │          loomd            │  │
│  │  • SqliteStore (local)    │  │      │  │  • SqliteStore (local)    │  │
│  │  • SessionManager (Rex)   │  │      │  │  • SessionManager (Rex)   │  │
│  │  • TrackerSync (optional) │  │      │  │  • TrackerSync (optional) │  │
│  │  • Unix sock + WSS :7520  │  │      │  │  • Unix sock + WSS :7520  │  │
│  └─────▲───────────────▲─────┘  │      │  └─────▲───────────────▲─────┘  │
│        │ Unix sock     │ WSS    │      │        │ Unix sock     │ WSS    │
│  ┌─────┴─────┐         │        │      │  ┌─────┴─────┐         │        │
│  │ loom CLI  │         │        │      │  │ loom CLI  │         │        │
│  │ loom mcp  │         │        │      │  │ loom mcp  │         │        │
│  └───────────┘         │        │      │  └───────────┘         │        │
└────────────────────────┼────────┘      └────────────────────────┼────────┘
         ▲ Unix sock     │                                        │
         │               └───────────────┐  ┌─────────────────────┘
  ┌──────┴───────────────────┐           │  │           WSS (TLS + pinned cert)
  │      loom-desktop        │◄──────────┴──┴──────────►┌─────────────────────┐
  │  (egui + loom-term +     │   WSS to Machine B       │   mobile/android    │
  │   loom-client pool)      │   (and any other loomd)  │  (multi-server pool)│
  └──────────────────────────┘                          └─────────────────────┘
```

## State & Feature Ownership

| Concern | Owner | Notes |
|---|---|---|
| **Workstreams & Sessions** | Each `loomd` (server-scoped) | A workstream and its sessions live on one `loomd`. Clients key records by `(server_id, id)` and merge all connected servers into one Board, Inbox, and Graph. |
| **SSH Hosts / Remote Rex** | **Retired** | Drop `HostKind::Ssh`, `ssh_control.rs`, SSH `ControlMaster`, and remote SSH worktree/dir/history helpers. Install `loomd` on each managed machine instead. |
| **Terminals & Rex/PTY** | Each `loomd` | `loomd` owns the PTY/Rex link, OSC 7501 parsing, agent probing, and a headless `alacritty_terminal` (for `session.read`, `session.screen`, `terminal.frame`, and Post Summary), plus a raw byte broadcast + replay buffer for desktop clients. |
| **Terminal Rendering** | Clients | `loom-desktop` runs `loom-term` locally fed by `loomd`'s raw byte stream. Android renders `terminal.frame` diffs as today. |
| **Trackers (Linear / Huly)** | `loomd` (optional per server) | Any `loomd` can enable a tracker plugin in `~/.config/loom/trackers.json` (typically just your primary machine). Clients aggregate and deduplicate tickets across connected servers so mobile gets tickets without storing API keys. Creating a workstream from a ticket lets you pick which connected `loomd` hosts it. |
| **Inbox Questions** | Each `loomd` | Agents inside sessions call `loom ask` / `loom mcp` against their local `loomd`. Clients merge pending questions from all connected servers into one Inbox. |
| **Notifications** | Client + local `loomd` fallback | `loom-desktop` sends `notify-send` for all connected servers (skipping the focused session, with click-to-focus). Local `loomd` can send `notify-send` as a fallback when no desktop client is currently connected. Android's `RemoteService` notifies across all connected servers. |
| **Graph Layout & UI Prefs** | Each client | Stored client-side (`~/.config/loom/graph.json`, `ui.json`, `theme.json`, `keys.json`, `notifications.json`, `servers.json`) so each client can arrange nodes across multiple servers and keep its own theme/keybindings. |
| **Paired Devices & TLS Cert** | Each `loomd` | Kept in `~/.config/loom/remote/{cert,key}.der` and `remote_device` table in that server's SQLite DB, just as today. |

## Workspace & Crate Architecture

Today, `loom-harness` depends on `egui` (solely for `ctx.request_repaint()` and via `loom-term::TerminalBackend`), which prevents building a headless server without pulling in GUI crates.

### Target Crate Graph

| Crate | Binary / Role | Key Changes |
|---|---|---|
| **`loom-core`** | Shared lib | Domain models, `SqliteStore`, local `dirs`, `history`, `worktree`, `agent`, `qr`, and wire protocol types (`control.rs` + unified event/stream message types). Drops SSH helpers (`ssh_master_opts`, `ssh_target`, `~/.ssh/config` discovery). |
| **`loom-term`** | Terminal lib | Gate `egui` widget (`view.rs`, `font.rs`, `theme.rs`, `bindings.rs`, `paste.rs`) behind a Cargo feature `ui`. Default headless build exposes `TerminalEngine` (`alacritty_terminal::Term` + `ScreenSnapshot`) with **no `egui` dependency** for `loomd`. |
| **`loom-harness`** | Session engine lib | Drops `egui` dependency (replaces `egui::Context` with a `broadcast` channel / `Notify`). Drops `ssh_control.rs` and SSH branches in `rex::link` and `manager.rs`. Adds raw PTY/Rex output byte ring buffer + broadcast channel on `LiveTerminal`. |
| **`loom-remote`** | WSS gateway lib | Evolves into the WSS transport & Protocol v2 layer (or folds into `loom-server`). Keeps Protocol v1 compatibility for existing Android builds. |
| **`loom-server`** *(new)* | **`loomd`** binary | Headless server daemon. Composes `SqliteStore`, `SessionManager`, `TrackerSyncService` (with `loom-tracker-linear`, `loom-tracker-huly`), `ControlApi`, Unix socket server, and `loom-remote` WSS gateway. Zero `egui`/`eframe`/`rfd` dependencies. |
| **`loom-client`** *(new)* | Client SDK lib | Shared async Rust client used by `loom-ui` (and optionally `loom-cli`). Provides `ServerConnection` (Unix socket or WSS with pinned TLS fingerprint) and `MultiServerPool` (concurrent connections, auto-reconnect, merged state cache, RPC routing by `server_id`, raw terminal byte streams). |
| **`loom-ui`** | **`loom-desktop`** binary | Pure `egui` client. Drops direct dependencies on `loom-harness`, `loom-remote`, `loom-tracker-*`, and `rusqlite`. Talks to local and remote `loomd` exclusively through `loom-client`. Auto-starts local `loomd` on launch if needed. |
| **`loom-cli`** | **`loom`** binary | Keeps existing CLI and `loom mcp` over `$LOOM_CONTROL_SOCK`. Adds `loom server status` and updates `loom remote` to work directly against `loomd`. |

## Wire Protocol (v2)

Protocol v2 extends the existing JSON-RPC + server-push event protocol (`docs/remote-protocol.md` and `crates/loom-core/src/control.rs`) while remaining **backward compatible with Protocol v1** (`mobile/android` v0.3.x and one-shot `loom` CLI calls).

### Transport Parity

1. **Local Unix socket (`$XDG_RUNTIME_DIR/loom/control.sock`, mode `0600`)**:
   - One-shot `loom` CLI / `loom mcp` clients continue sending newline-delimited JSON `ControlRequest`s with no handshake.
   - Persistent clients (`loom-desktop`) send `hello { protocol: 2, client_kind: "desktop", client_name: "...", subscribe_events: true }` to opt into server-pushed `{"event": ..., "data": ...}` lines on the same socket. No TLS or pairing token is needed over the local `0600` socket.
2. **Remote WSS (`wss://<host>:<port>/`, default port `7520`)**:
   - Same self-signed TLS + SHA-256 leaf cert pinning and `pair` / `hello` token auth as Protocol v1.
   - `hello` negotiates `protocol: 2` (or falls back to `1` for older Android clients).
   - `Welcome` adds `server_id: String` (stable UUID persisted by `loomd`).

### New RPC Methods

To remove all direct `SqliteStore` / `loom-core` calls from `loom-ui`, add these methods to `ControlApi`:

| Area | New Methods | Purpose |
|---|---|---|
| **Server** | `server.info` | Returns `server_id`, `name`, `hostname`, `loom_version`, `protocol`, `rex_available`, `tracker_enabled`. |
| **Workstreams** | `workstream.links`, `workstream.inspect_archive` | List workstream links; inspect dirty/unpushed session worktrees before archiving. Extend `workstream.archive` with `force_worktrees: bool`. |
| **Sessions** | `session.restore`, `session.post_summary` | Unarchive/restore a session (resuming its recorded agent session); post terminal excerpt to linked ticket. |
| **Filesystem & History** | `dir.list`, `history.list` | Local directory completion (for the dir browser on any `loomd`) and local agent session history (Claude Code, OpenCode, Antigravity). |
| **Tickets & Trackers** | `ticket.list`, `ticket.get_details`, `ticket.post_comment`, `tracker.plugins`, `tracker.config.get`, `tracker.config.set`, `tracker.sync` | Full Tracker tab and Settings → Tracker over RPC, so both desktop and mobile can browse tickets and trigger sync. |
| **Remote Control** | `remote.status`, `remote.set_enabled`, `remote.update_settings`, `remote.pair`, `remote.devices`, `remote.revoke` | Built into `loomd`; allowed over the local Unix socket (and optionally to trusted admin desktop clients), still blocked for paired mobile clients. |

### Raw Terminal Byte Streaming (Protocol v2)

For full-fidelity desktop rendering, `loomd` exposes a raw byte stream alongside the existing v1 `terminal.subscribe` (`terminal.frame`):

- **Subscribe**: `terminal.stream.subscribe { session_id }` → `{ cols, rows, sized_by, seq }`
- **Initial state (`terminal.stream.init` event)**:
  - Sent immediately after subscribe (and on resync if a slow client lags behind the broadcast buffer).
  - Contains `{ session_id, cols, rows, sized_by, seq, reset: true, data_b64 }` where `data_b64` is either:
    - The bounded raw output ring buffer since session start/last full reset (e.g. up to 512 KiB), **or**
    - A serialized ANSI snapshot of scrollback + visible screen from `loomd`'s headless `alacritty_terminal` (with leading `\x1bc`) when the session has produced more output than the ring buffer holds.
- **Live chunks (`terminal.bytes` event)**:
  - `{ session_id, seq, data_b64 }` pushed immediately as bytes arrive from Rex/PTY (batched over a short coalescing window like 4–8 ms to avoid tiny frame storms without adding perceptible latency).
  - Over WSS, an optional binary frame framing (`[u8 tag][u16 sid_len][sid][u64 seq][raw bytes]`) can be enabled when `binary_terminal: true` is negotiated in `hello` to avoid base64 overhead.
- **Input**: Existing `session.input { session_id, data }` (plus optional `data_b64` for non-UTF-8 byte sequences) writes directly to the PTY/Rex stream.
- **Unsubscribe**: `terminal.stream.unsubscribe { session_id }`.

### Generalized Terminal Sizing

Today `terminal.resize` assumes "desktop always owns the size; phone temporarily borrows it" (`remote_sized: bool`). With multiple desktops and phones connected to `loomd`, generalize this to an **active-sizer lease**:

- Each live terminal tracks `sized_by: Option<{ client_id, client_name, client_kind }>` (where `client_kind` is `"desktop"` or `"mobile"`).
- Any client calling `terminal.resize { session_id, cols, rows }` becomes the active sizer.
- The lease releases when that client calls `terminal.release { session_id }`, unsubscribes, disconnects, or another client claims it (e.g. clicking/typing in a desktop window).
- When a mobile client releases, `loomd` restores the last desktop client's recorded size (if a desktop is subscribed).
- For Protocol v1 compatibility, `TerminalFrame.remote_sized` maps to `sized_by.is_some_and(|s| s.client_kind == "mobile")`.

## Daemon Lifecycle, Auto-Start & Pairing

### Running `loomd`

- **Binary**: `loomd` (installed to `/usr/bin/loomd` alongside `/usr/bin/loom` in the headless `loom` package).
- **Systemd user service**: Ship `/usr/lib/systemd/user/loomd.service` so headless machines and desktops can run `systemctl --user enable --now loomd`.
- **Auto-start from `loom-desktop`**:
  1. On startup, `loom-desktop` tries to connect to `$XDG_RUNTIME_DIR/loom/control.sock`.
  2. If the socket doesn't exist or refuses connection, `loom-desktop` spawns `loomd` detached (using `setsid` / double-fork or `systemctl --user start loomd` if systemd is active and the unit is installed) and polls for the socket for up to ~3 s.
  3. Closing `loom-desktop` **does not** stop `loomd`; sessions, Remote Control, and fallback notifications keep running.
- **Headless setup on another machine**:
  ```bash
  sudo pacman -U loom-<ver>.pkg.tar.zst   # or apt install ./loom_<ver>.deb
  systemctl --user enable --now loomd
  loom remote on
  loom remote pair                        # prints QR code + pairing code + fingerprint
  ```

### Pairing Remote `loomd` Servers in `loom-desktop`

- Client config lives in `~/.config/loom/servers.json` (mode `0600`):
  - Local `loomd` (implicit Unix socket entry, toggleable if someone wants a pure-remote desktop).
  - List of paired remote servers: `{ server_id, name, address, fingerprint, token, enabled }`.
- In **Settings → Servers** (replacing **Settings → Hosts**):
  - Shows each configured server with live status (`connected`, `reconnecting`, `offline`, `auth error`), version, Rex status, and active session count.
  - **Add Server…**: Paste a `loom://pair?...` URI (from `loom remote pair`) or enter `host:port` + 8-char pairing code and confirm the SHA-256 fingerprint — reusing the exact same pairing flow as Android.
  - **Local Server / Remote Control** section configures the local `loomd`'s WSS gateway and paired phones/desktops.

## Database & Config Migration

- **Zero-loss local takeover**: `loomd` opens the existing `~/.local/share/loom/loom.db` and `~/.config/loom/{remote.json,trackers.json,remote/*}` directly. Existing workstreams, sessions, tickets, questions, TLS cert, and paired phones carry over seamlessly.
- **Schema v12 → v13**:
  - Add `server_meta` table (single row storing stable `server_id` UUID generated on migration).
  - Mark any legacy `hosts` rows with `kind = 'ssh'` as `legacy_ssh` (read-only) rather than deleting their historical/archived workstreams and sessions; new workstreams/sessions on `loomd` always use the local host (and the `host_id` column can be simplified/defaulted to `local` in RPCs).
- **Graph positions**: On first launch of client-only `loom-desktop`, import existing `graph_positions` from the local `loomd` (via a one-time `graph.positions` read or local file migration) into `~/.config/loom/graph.json`, keyed by `(server_id, kind, node_id)`.

## Phased Migration Plan

Each phase is scoped to be a self-contained PR (or small set of PRs) that compiles cleanly, passes `cargo test --workspace`, and keeps Loom usable throughout the transition.

### Phase 1: Headless `loom-term` & `loom-harness`
- Gate `egui` in `crates/loom-term` behind a `ui` Cargo feature; keep `TerminalEngine` (`alacritty_terminal` + `ScreenSnapshot`) available headless.
- Remove `egui` from `crates/loom-harness`: replace `egui::Context` in `EventBus` with a generic `on_repaint` callback / `broadcast` notifier.
- Add raw output byte ring buffer + `broadcast::Sender<Bytes>` on `LiveTerminal` in `crates/loom-harness/src/manager.rs`.
- **Verification**: `cargo test --workspace` and `cargo check -p loom-harness --no-default-features` (confirming zero `egui` in dependency tree).

### Phase 2: Extract `loomd` (`crates/loom-server`)
- Create `crates/loom-server` with binary `loomd`.
- Move startup of `SqliteStore`, `SessionManager`, `TrackerSyncService`, `ControlServer`, and `RemoteController` into `loomd`.
- Add `server_meta` (`server_id`) schema migration (v13) and `server.info` RPC.
- Add `loomd.service` systemd user unit and local fallback `notify-send` when no desktop client is attached.
- **Verification**: Start `loomd` standalone, run `loom ping`, `loom ws list`, `loom remote status`, and connect Android app to standalone `loomd` with `loom-desktop` closed.

### Phase 3: Protocol v2 & `crates/loom-client`
- Add remaining RPC methods to `ControlApi`: `workstream.links`, `workstream.inspect_archive`, `session.restore`, `session.post_summary`, `dir.list`, `history.list`, `ticket.*`, `tracker.*`.
- Support `hello` + server-pushed events over the Unix socket (keeping one-shot `loom` CLI requests unchanged).
- Implement Protocol v2 raw byte streaming (`terminal.stream.subscribe`, `terminal.stream.init`, `terminal.bytes`, `terminal.stream.unsubscribe`) and generalized active-sizer lease (`sized_by`) in `loom-remote` / `loom-server`, preserving v1 `terminal.frame` compatibility.
- Create `crates/loom-client` with `ServerConnection` (Unix + WSS with TLS pinning & pairing) and `MultiServerPool` (concurrent connections, auto-reconnect, merged snapshot/event stream).
- **Verification**: Integration tests spinning up two `loomd` instances on loopback + `loom-client` verifying merged lists, raw byte streaming, sizing handoff, and reconnect resync.

### Phase 4: Convert `loom-desktop` (`crates/loom-ui`) to Pure Multi-Server Client
- Remove `SqliteStore`, `SessionManager`, `TrackerSyncService`, and `RemoteController` from `crates/loom-ui`.
- Wire `LoomApp` to `loom-client::MultiServerPool` + local `loomd` auto-start.
- Feed `loom-term` widgets from `loom-client` raw byte streams instead of `Arc<LiveTerminal>`.
- Key all UI state (Board, Inbox, Graph, Tracker, Session History, open modals) by `(server_id, id)` and display server badges/filters (replacing host badges/filters).
- Add **Settings → Servers** with `loom://pair` / manual pairing and per-server connection status.
- Move Graph positions to `~/.config/loom/graph.json` and drive `notify-send` from `MultiServerPool` events.
- **Verification**: Run `loom-desktop` against local `loomd` + a second `loomd` instance; verify Board, Inbox, Graph, live terminals, dir browser, session history, tracker sync, and closing/reopening `loom-desktop` without interrupting sessions or Android.

### Phase 5: Retire SSH-Host Proxying
- Remove `crates/loom-harness/src/ssh_control.rs`, SSH `ControlMaster` / remote Rex tunneling in `crates/loom-harness/src/rex/link.rs`, SSH branches in `crates/loom-core/src/{hosts,dirs,history,worktree,agent}.rs`, and SSH host UI in `loom-ui`.
- Keep read-only handling for any legacy SSH rows in existing SQLite DBs.
- **Verification**: `cargo test --workspace`; confirm `loom-harness` and `loom-core` no longer shell out to `ssh`.

### Phase 6: Android Unified Multi-Server Client
- Update `mobile/android` (`LoomRepository.kt`, `RemoteService.kt`, `BoardScreen.kt`, `InboxScreen.kt`) to maintain concurrent `LoomClient` connections to all paired `loomd` servers.
- Merge workstreams, sessions, and Inbox questions across all connected servers; replace the single-server `ComputerSwitcher` with a server filter chip + per-server connection status indicator.
- Optionally add a read-only/start-workstream Tracker view backed by the new `ticket.list` RPC.
- **Verification**: `./gradlew :app:testDebugUnitTest :app:assembleDebug` against two `loomd` instances.

### Phase 7: Packaging & Documentation
- Update `packaging/arch/PKGBUILD`, `packaging/debian/build.sh`, and `.github/workflows/packages.yml` to package `loomd` + `loomd.service` inside the headless `loom` package and keep `loom-desktop` lightweight.
- Update `docs/remote-protocol.md` for Protocol v2 and `README.md` for the client-server setup.

## Risks & Mitigations

| Risk | Mitigation |
|---|---|
| **Raw byte stream desync on slow network or reconnect** | Include monotonic `seq` numbers; if a client's channel lags or reconnects, `loomd` sends a fresh `terminal.stream.init` with `\x1bc` + full serialized screen/scrollback instead of dropping bytes silently. |
| **One offline server blocking the UI** | `MultiServerPool` isolates each `ServerConnection` in its own Tokio task with exponential backoff. Offline servers show a subtle disconnected badge while all other servers remain responsive. |
| **Terminal resize ping-pong between desktop & mobile** | Only claim sizing on explicit user interaction (typing, clicking, or viewport change on the active sizer), never on passive frame receipt. |
| **Breaking existing Android app mid-migration** | Keep Protocol v1 (`terminal.subscribe` / `terminal.frame` / `remote_sized`) fully supported in `loomd` throughout Phases 1–6. |
| **Large `app.rs` (~5.3k lines) refactor churn** | Phase 4 can introduce a thin `ClientState` facade in `loom-ui` that mirrors the current queries (`workstreams()`, `sessions()`, `questions()`, `tickets()`), minimizing churn in `views/*.rs`. |
