# Plan: Native Harness TUIs

Status: proposed

## Problem

Loom currently drives harnesses in two ways, and neither one shows the real harness:

- **Structured** (default) runs `claude --print --output-format stream-json`,
  `opencode acp`, or `agy acp` and renders its own chat transcript, composer and
  Allow/Deny banner. Every harness feature (slash commands, plan mode, diffs,
  model picker, todo lists, rich permission prompts) has to be reimplemented
  in Loom, or the user doesn't get it. The JSON parsing is also lossy (tool
  results, thinking and streaming deltas are dropped).
- **Rex PTY** runs `rex attach` over **pipes**, not a PTY. It strips ANSI codes
  and dumps plain text into a label. TUIs can't render, and input is
  line-buffered (`msg + "\n"`), so arrow keys, Esc and Ctrl sequences don't
  work properly.

## Goal

Every session runs the harness's **own interactive TUI** in a real PTY, shown
in an embedded terminal emulator inside the session pane. Loom stays the
organizer (units, board, inbox, graph, trackers, worktrees). It is no longer a
chat client.

- One transport. The structured chat path is removed.
- Status (Working / Needs you / Finished) comes from **harness hooks** and
  travels back in-band as OSC 7501 sequences.
- Sessions **survive closing Loom** on every host, local included, and Loom
  reattaches on startup.

## Decisions

| Question | Decision |
|---|---|
| Structured transport | Removed entirely (`claude.rs`, `acp.rs`, transcript, composer, permission banner) |
| Status detection | Harness hooks emit OSC 7501 to the session's tty. Loom parses the PTY stream (existing `Osc7501StreamParser`). |
| Remote | Plain SSH hosts: `ssh -t` inside a persistent multiplexer on the remote. Rex hosts: `rex attach`. |
| Persistence | Sessions survive Loom exit, local ones included, through a session multiplexer (see [Persistence backend](#persistence-backend)) |

## Architecture

```
┌──────────── loom-ui ────────────┐
│ session pane                    │
│  └─ TerminalView (egui_term)    │◄── keystrokes / resize
└──────────────▲──────────────────┘
               │ bytes                     OSC 7501 ──► SessionManager
┌──────────────┴── loom-harness ──┐                     (status, sid,
│ PtySession (portable-pty)       │                      notifications)
│  child = attach command         │
└──────────────▲──────────────────┘
               │
   local:  <mux> attach loom-<sid>
   ssh:    ssh -t host <mux> attach loom-<sid>
   rex:    rex [-S uri] attach -b <block>
               │
          harness TUI (claude / opencode / agy)
           └─ hooks ──printf OSC 7501──► /dev/tty
```

### Terminal widget (`loom-ui`)

- Add **`egui_term` 0.1** (alacritty_terminal 0.25, egui 0.31, which matches our
  eframe). It provides grid rendering, colors, cursor, selection, scrollback,
  mouse reporting and keyboard → escape-sequence encoding.
- `egui_term` owns its own PTY backend. We have two options:
  1. Use its backend directly, giving it the attach command (`program` + `args`),
     and tap its event channel for output bytes so we can parse OSC.
  2. Fork or vendor it and feed bytes from our own `PtySession`.

  **Spike first** (milestone 0). If the built-in backend can't expose raw bytes,
  we vendor it, since it's a small crate.
- One `TerminalView` per **open** session. Hidden sessions keep their PTY and
  alacritty `Term` alive, so switching tabs is instant and keeps scrollback.
- Focus: when the terminal has focus, it takes **all** keys, including Tab, Esc
  and Ctrl-*. Loom's global shortcuts need a modifier that harnesses don't use
  (proposed: `Ctrl+Shift+…`), and clicking outside releases focus.
- Font: the bundled monospace font, size set in Settings. Colors come from the
  Loom `Palette` and are mapped onto alacritty's 16-color table so the terminal
  matches the theme.

### PTY + transport (`loom-harness`)

Replace `RexBackend`, `ClaudeStreamAdapter` and `AcpAdapter` with a single
`PtyAdapter`:

```rust
pub struct PtySession {
    pub cmd_tx: mpsc::Sender<PtyCommand>, // Write(Vec<u8>), Resize{cols,rows}, Detach, Kill
}

pub enum HarnessEvent {
    StatusChanged(SessionStatus),
    SessionIdAssigned(String),
    RexBlockAssigned(String),
    Output(Vec<u8>),          // raw, un-stripped, goes to the terminal widget
    Detached,                 // attach process exited but harness still alive
    Finished { exit_code: i32 },
}
```

- Remove `Message`, `PermissionRequested`, `SendUserMessage` and
  `RespondPermission`.
- `SessionManager` keeps a raw byte ring buffer (instead of stripped text) so
  that a view opened later can replay recent output. The multiplexer also
  redraws on attach.
- **Detach ≠ stop.** Closing Loom or the pane **detaches**. The `Stop` button
  sends the multiplexer `kill` for that session.

### Persistence backend

Neither `tmux` nor `rex` is installed on this machine right now, so this
decision is still open:

| Option | Local | SSH | Notes |
|---|---|---|---|
| **rex everywhere** | `rex new` / `rex attach` (local server) | `rex -S ssh://…` | One code path, and we already speak rex + OSC 7501. Needs rex on every host. |
| **tmux** | `tmux -L loom new -d -s loom-<sid>` | same over `ssh -t` | Ubiquitous on servers. Its own status line and prefix key need to be disabled (`-f` with a Loom tmux.conf: `set -g status off`, `prefix None`, `set -g allow-passthrough on` so OSC 7501 reaches us). |
| **dtach/abduco** | `dtach -A sock cmd` | same over `ssh -t` | Minimal and transparent (no rendering layer, OSC passes through untouched), but rarely preinstalled. |

**Recommendation:** treat it as a host capability, the way rex is detected today.
Use rex if it's available, else tmux, else fail the launch with an install
hint. `Host` gets a `mux: MuxKind` field, filled in by the existing
availability check.

### Command lines (fixes current bugs)

`build_harness_cmdline` currently passes the prompt positionally to all three
harnesses. That's wrong for opencode (the positional argument is the project
dir) and for agy (a positional prompt is not interactive). Corrected:

| Harness | New | Resume | Initial prompt | Model |
|---|---|---|---|---|
| claude | `--session-id <uuid>` (Loom chooses it, so no discovery is needed) | `--resume <id>` | positional | `--model` |
| opencode | `--session <id>` (creates it if missing) | `--session <id>` | `--prompt <p>` | `--model` |
| agy | from hook (see below) | `--conversation <id>` | `-i <p>` | `--model` |

Also map `mode` to `claude --permission-mode` and `agy --mode`.

### Status via hooks → OSC 7501

Hooks write `ESC ] 7501 ; state=<s>:app=<h>[:sid=<id>][:kind=…] BEL` to
`/dev/tty`. The harness and its hook children share the session's controlling
tty, so the sequence flows through the PTY → multiplexer → ssh/rex → Loom
without needing a side channel. That works the same way for local, SSH and
rex. The terminal widget ignores unknown OSC.

- **claude**: inject with `--settings '<json>'` (per session, nothing written
  to the user's config):
  - `SessionStart` → `state=idle` (+`sid`)
  - `UserPromptSubmit` / `PreToolUse` → `state=working`
  - `Notification` (permission prompt / idle input) → `state=blocked:kind=permission`
  - `Stop` → `state=done`
  - `SessionEnd` → handled by process exit
- **opencode**: a small plugin (`loom-status.js`) loaded through
  `OPENCODE_CONFIG_CONTENT={"plugin":[…]}`. It maps `session.status`/busy →
  working, `permission.asked` → blocked, and `session.idle` → done. The plugin
  file is copied to the host on first launch (over ssh `cat >` / `rex`).
- **agy**: `--settings` accepts inline JSON. **Verify** whether it supports
  hooks. If not, fall back to process lifecycle (Working while attached and
  alive, Finished/Failed on exit) and get the conversation id from its log/state
  dir.

Status semantics update: `done`/`idle` after a turn now means **"waiting for
your next prompt"**, not "process exited". Show it as `Idle` (new
`SessionStatus` variant). `Finished` becomes "process exited 0". `Inbox`
counts `NeedsYou` and optionally `Idle`.

Desktop notifications stay as they are (triggered from `StatusChanged`).

### Reattach on startup

When Loom starts, for every session with status Working/NeedsYou/Idle, it asks
the host's multiplexer whether `loom-<sid>` (or the rex block) is still alive:

- If alive, it reattaches in the background (with no view until the user
  opens it).
- If gone, the session is marked `Finished` and can be relaunched with resume.

## UI changes

- **Session pane:** the header (title, pills, Stop/Launch/Delete/Post Summary)
  plus the terminal filling the rest. The transcript, composer, PTY quick keys
  and permission banner are removed.
- **New session modal:** the Transport selector is removed, and Initial prompt
  is kept.
- **Inbox / Board / Graph:** no structural change. "Needs you" now comes from
  hooks.
- **Settings:** terminal font size, scrollback lines, and preferred multiplexer
  per host (override).
- **Post Summary:** it used the stored transcript. Options are:
  (a) summarize from the scrollback buffer,
  (b) for claude, read `~/.claude/projects/**/<sid>.jsonl`,
  (c) have the user write it.
  Proposed: (b) for claude, with (a) as the fallback.

## Schema (`loom-core`)

Bump `SCHEMA_VERSION`:

- `sessions.transport` → drop it (or keep it as legacy and ignore it). Existing
  `structured` sessions become TUI sessions that resume with their stored
  `harness_session_id`. ACP session ids for opencode are the same ids the TUI
  accepts with `--session`. This needs verification for agy.
- `sessions.mux TEXT` (`rex` | `tmux` | `dtach`) plus a `mux_name`, recorded at
  launch so reattach uses the same backend.
- `hosts.mux TEXT NULL` (detected capability).
- `messages` table: keep it read-only for history. The UI can show old
  transcripts behind a "Previous chat history" disclosure, and we drop it
  later.

## Milestones

0. **Spike** (throwaway branch): `egui_term` in a bare eframe window running
   `claude` locally and over `ssh -t`. Confirm that the version is compatible,
   that raw bytes can be tapped for OSC, that resize works, and that `printf
   OSC > /dev/tty` from a claude hook arrives in the stream (directly, through
   tmux with passthrough, and through rex).
1. `PtyAdapter` + `TerminalView` for **local** sessions, no persistence. Remove
   the structured transport and its UI.
2. Hooks: claude `--settings`, opencode plugin, agy verification. Add the
   `Idle` status.
3. Persistence: multiplexer detection, launch inside the mux, detach on exit,
   reattach on startup.
4. SSH and rex hosts, including installing the plugin/hook script on the
   remote.
5. Schema migration, Post Summary rework, settings, and README.

## Open questions

1. **Persistence backend** for local sessions: install rex locally, or tmux?
   (Neither is present right now.)
2. Should a session that's `Idle` after a turn show up in the Inbox, or only
   `NeedsYou`?
3. Should old structured transcripts be kept visible, or dropped in the
   migration?
4. Does agy support hooks through `--settings`? If not, is lifecycle-only status
   acceptable for agy?
