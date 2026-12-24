<p align="left">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/loom-wordmark-dark.svg" />
    <source media="(prefers-color-scheme: light)" srcset="assets/logo/loom-wordmark-light.svg" />
    <img alt="Loom" src="assets/logo/loom-wordmark-dark.svg" height="56" />
  </picture>
</p>

Client-server Linux workspace for organizing **Claude Code**, **OpenCode**, and **Antigravity (`agy`)** agent sessions around **Linear** and **self-hosted Huly** tickets, with a headless daemon (`loomd`), native desktop client (`loom-desktop`), Android client, and first-class **Rex** support.

## Concepts
- **Workstream**: a container for one effort. It has an optional ticket (at most one workstream per ticket, or a one-off workstream with none), a default host and directory, and any number of sessions. Workstreams can be linked as `related` or `blocks`. Links are informational only and never gate sessions.
- **Session**: one terminal inside a workstream, on its own host and directory, optionally isolated in its own git worktree (`loom/<workstream-slug>-<workstream-id>/<session-id>`). A session starts your login shell; you run `claude`, `opencode`, `agy` or anything else in it yourself.
- **Ticket**: read-only, synced in the background from Linear and Huly.

See [`docs/plans/workstreams.md`](docs/plans/workstreams.md) and [`docs/plans/native-tui.md`](docs/plans/native-tui.md) for the design. Sessions have since moved from launching a harness directly to plain shells, so the harness command lines and Claude-transcript summaries in `native-tui.md` no longer apply.

## Features
- **Board**: Cards for active workstreams with session status counts, "needs you" and "Blocked by" badges, and filters by provider, host, needs-you and archived. Opening a workstream shows its sessions next to the selected session's terminal. Each running session's card shows what its terminal is running, without arguments: the harness (`claude`, `opencode`, `agy`) from its OSC 7501 `app`, or otherwise the foreground command Rex reports (`cargo`, `htop`, or the shell at a prompt).
- **Editing**: **Edit…** in a workstream's header (or right-click its card) renames it, changes the default host and directory new sessions start from, mutes it, or deletes it. Deleting stops its sessions and removes the workstream, its sessions and links; worktrees stay on disk, so archive instead to clean them up. Rename a session by double-clicking its title or right-clicking it in the session list.
- **Inbox**: One queue across all active workstreams for structured agent questions (with multiple-choice options, context/details, custom replies, and one-click jump to the requesting session) and sessions that need your input. A session's questions also appear above its terminal when you have it open, so you can answer them in place, and its card in the session list gets a **Question** badge. Agents queue questions via `loom ask` or the stdio MCP server (`loom mcp`, exposing `ask_user`).
- **Graph**: Pan/zoom canvas with each active workstream as a hub and its sessions stacked underneath it. Drag a workstream to move it with its sessions, or drag a session anywhere. A session dragged into line with its siblings (or back under its workstream) snaps into the column, and contiguous columns are drawn as a stack. Hold Alt to place without snapping. `related` links are dashed and `blocks` links are solid arrows. Drag one workstream onto another to link them.
- **Terminals**: Each session opens your login shell in an embedded terminal, in the session's worktree or directory, with `LOOM_SESSION_ID`, `LOOM_WORKSTREAM_ID` and `LOOM_CONTROL_SOCK` set (reverse-forwarded over Loom's shared SSH connection for SSH hosts). Start whatever agent you want in it; Loom doesn't launch harnesses for you. It does remember which agent session ran there, when that's known for certain: Claude Code's own per-process record, an Antigravity presence lock, or a `--resume`/`--session` id on the agent's command line (Linux hosts; OpenCode started without `--session` can't be identified). Restoring an archived session resumes that agent session (`claude --resume`, `opencode --session`, `agy --resume`), or opens a blank terminal when none is known. Sessions run inside [Rex](https://www.superlogical.com/rex/) sessions, locally or on SSH hosts, so they keep running when Loom closes and Loom reattaches on startup. Status (working, idle, needs you) comes from the Program Status Protocol (OSC 7501), which `claude`, `opencode` and `agy` report themselves. Hosts without Rex fall back to a plain PTY (`ssh -t` for remote hosts) that ends when Loom closes. **Post Summary** sends the last screen of a stopped session's terminal to Linear/Huly as a code block. Drag to highlight text and copy it with **Ctrl+Shift+C**. When the program captures the mouse (Claude Code, opencode), plain clicks and drags go to it, and **Shift+drag** (or Shift+double/triple-click) highlights text, as in other terminals. Press **Fullscreen** in a session's header to make its terminal fill the whole window; press it again to go back.
- **Keyboard**: Keys go to whatever has focus, and Loom itself has no other shortcuts: Esc, F11, Ctrl+X and Alt combinations (sent as Esc plus the key) all reach the session. To reach Loom, press the leader (**Ctrl+Space** by default, changeable in Settings or `~/.config/loom/keys.json`), then **q** to close whatever is on top (a dialog, the workstream, a ticket), **f** for fullscreen, **n** for a new workstream or **h** for session history. Press the leader twice to send it to the session. Search boxes in dialogs still use Up/Down, Tab and Enter to pick from their list.
- **Notifications**: Desktop notifications (`notify-send`) when a session needs you, is ready for its next prompt, or its terminal exits on its own. Click one to bring Loom forward with that session open. Turn each kind on or off in **Settings → Notifications** (saved in `~/.config/loom/notifications.json`); by default Loom skips the session you're already looking at. **Mute** a single session from its header, or a whole workstream from its card menu or **Edit…**. A session that finishes working while you aren't looking at it gets a bubble in the idle color in the session list and on the Graph, and its workstream shows a count of them in the sidebar and on its Board card. The bubble clears when you open the session or start it working again.
- **Multi-Machine Client-Server (`loomd`)**: Run the headless `loomd` server daemon on each Linux machine (workstation, laptop, or headless server via `systemctl --user enable --now loomd`). Connect `loom-desktop` to your local `loomd` (auto-started if needed) and pair remote `loomd` machines under **Settings → Loom Servers** using `loom remote pair` (`loom://pair?...`). Remote workstreams, sessions, Inbox questions, tickets, and full-fidelity `loom-term` terminals merge into one unified Board, Inbox, and Graph. See [`docs/plans/client-server.md`](docs/plans/client-server.md).
- **Remote Control (Android)**: Drive any `loomd` from your phone over Tailscale or your LAN, with no cloud relay. Turn it on in **Settings → Remote Control** (or `loom remote on`), press **Pair a phone** (or `loom remote pair`), and scan the QR code with the **Loom Remote** Android app (`mobile/android`). Pair it with as many computers as you like and switch between them from the Board's title. The connection is TLS with the server's self-signed certificate pinned from the QR code. See [`docs/remote-protocol.md`](docs/remote-protocol.md).
- **Archive**: Stops running sessions, optionally posts a workstream summary to the ticket, and removes session worktrees. Worktrees with uncommitted or unpushed work are kept unless you explicitly force removal.
- **Tracker**: Issue sync through tracker plugins. Linear (GraphQL) and self-hosted Huly are built in. One plugin is active at a time, and its settings live under `plugins.<id>` in `~/.config/loom/trackers.json`. Older flat settings files are migrated when loaded. Sync runs in the background every `sync_interval_minutes` (default 10; `0` disables it). Each ticket row has Start/Open workstream. See [Tracker plugins](#tracker-plugins).
- **Hosts**: Automatic `~/.ssh/config` host discovery, `rex` availability checks, and one-click `rex server install ssh://...`.
- **Themes**: Built-in **Dark** and **Light** themes plus first-class **Omarchy** theme support (automatically detects and live-reloads the active Omarchy desktop theme across both the UI and embedded terminals, or lets you pin any installed Omarchy theme in **Settings → Appearance**; persisted in `~/.config/loom/theme.json`).
- **Orchestration (`loom` CLI & MCP)**: Loom listens on a local Unix control socket (`$XDG_RUNTIME_DIR/loom/control.sock`, exported as `$LOOM_CONTROL_SOCK` alongside `$LOOM_SESSION_ID` and `$LOOM_WORKSTREAM_ID`, and reverse-forwarded onto SSH hosts). Any session or script can use the `loom` CLI (`cargo build -p loom-cli`) to create, edit, link, mute, archive and delete workstreams; create, rename, mute, launch (optionally with a command, e.g. `loom session create -- claude`), stop and delete sessions; send prompts or keys; read terminal output; block on status transitions (`loom session wait`); queue Inbox questions (`loom ask` / `loom question`); or run `loom mcp` as a stdio MCP server exposing `ask_user`. Run `loom --help` for the full list.

## Requirements
- [Rex](https://www.superlogical.com/rex/docs/linux/installation) on this machine and on any SSH host that should keep sessions running. Loom starts the Rex server if it isn't running, and reaches remote servers over Loom's shared ssh connection.
- The harness CLIs you use, on each host's `PATH`.

## Install
Prebuilt `x86_64`/`amd64` packages for **Arch Linux** and **Debian / Ubuntu** are published to GitHub Releases on `v*` tags by [`.github/workflows/packages.yml`](.github/workflows/packages.yml):
- **`loom`**: headless server daemon (`/usr/bin/loomd`), `systemd --user` service (`/usr/lib/systemd/user/loomd.service`), and CLI (`/usr/bin/loom`)
- **`loom-desktop`**: the Loom desktop GUI client (`/usr/bin/loom-desktop`, app icons, and desktop launcher entry)

### Headless server setup (any Linux machine)
```bash
# Install the headless `loom` package, then enable loomd and Remote Control:
systemctl --user enable --now loomd
loom remote on
loom remote pair   # paste the printed loom://pair?... URI into loom-desktop or scan on Android
```

### Arch Linux
```bash
# Install both CLI and desktop GUI from a release
sudo pacman -U loom-<version>-1-x86_64.pkg.tar.zst loom-desktop-<version>-1-x86_64.pkg.tar.zst

# Or build from source using the attached PKGBUILD
makepkg -si
```

### Debian / Ubuntu
Built against Debian 12 (Bookworm, glibc 2.36) for Debian 12+ and Ubuntu 24.04+.

```bash
# Install both CLI and desktop GUI from a release
sudo apt install ./loom_<version>_amd64.deb ./loom-desktop_<version>_amd64.deb

# Or build locally on Debian / Ubuntu
packaging/debian/build.sh
```

## Run
```bash
# Headless server daemon:
cargo run -p loom-server --bin loomd
# Desktop GUI client:
cargo run -p loom-ui
```

## Android app
The Loom Remote app lives in `mobile/android` (Kotlin and Jetpack Compose, Android 10+). Signed APKs are attached to `v*` releases by [`.github/workflows/android.yml`](.github/workflows/android.yml). To build it yourself, install the Android SDK and JDK 17 or newer:

```bash
cd mobile/android
./gradlew :app:testDebugUnitTest :app:assembleDebug
adb install app/build/outputs/apk/debug/app-debug.apk
```

To work on the app without the desktop GUI, run a gateway with seeded workstreams and live shells. In the app, choose **Enter manually** and use `10.0.2.2:7520` from the emulator, plus the printed code:

```bash
cargo run -p loom-remote --example dev_server
# A second "computer", for trying the switcher:
cargo run -p loom-remote --example dev_server -- 127.0.0.1:7521 laptop
```

## Tracker plugins
`loom-tracker` defines the plugin API, and each tracker lives in its own crate (`loom-tracker-linear`, `loom-tracker-huly`). To add one:
1. Create a crate that implements `TrackerPlugin`: a stable `id`, a display `name`, the `config_fields` that Settings renders, and `connect`, which builds a `TrackerClient` from the saved config. Optionally implement `legacy_config` to migrate old settings.
2. Implement `TrackerClient` (`fetch_tickets`, `post_comment`, and optionally `fetch_ticket_details`). Set `Ticket::provider` to the plugin's id.
3. Register the plugin in `crates/loom-ui/src/trackers.rs`.

## Test
```bash
cargo test --workspace
# Against the local Rex server and the installed harnesses:
cargo test -p loom-harness -- --ignored --test-threads=1
```
