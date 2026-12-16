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
- Status (Working / Idle / Needs you / Finished) comes from **harness hooks**,
  backed up by **screen detection** of the live terminal grid.
- Every session runs inside a **rex block**, local included, so it survives
  closing Loom and Loom reattaches on startup.

## Decisions

| Question | Decision |
|---|---|
| Structured transport | Removed entirely: `claude.rs`, `acp.rs`, the transcript, composer, permission banner and `messages` table |
| Status detection | Hooks emit OSC 7501 to the session's tty, and screen rules over the terminal grid catch blocked prompts that hooks can't report (see [Status](#status-hooks--screen-detection)) |
| Persistence | **rex everywhere**: local sessions use the local rex server, remote ones use `rex -S ssh://…` |
| Remote without rex | `ssh -t` fallback. The session doesn't persist, and relaunch resumes it through the harness. The UI offers the existing one-click `rex server install`. |
| Idle in Inbox | Yes. Idle sessions (turn finished, waiting for the next prompt) show up in the Inbox. |
| Migration | Not needed. There is no existing data, so the schema is edited in place. |

## Architecture

```
┌──────────── loom-ui ────────────┐
│ session pane                    │
│  └─ TerminalView (egui_term)    │◄── keystrokes / resize
└──────────────▲──────────────────┘
               │ bytes + grid           OSC 7501 / screen rules
┌──────────────┴── loom-harness ──┐         ──► SessionManager
│ PtySession                      │             (status, sid, notifications)
│  child = attach command         │
└──────────────▲──────────────────┘
               │
   local:  rex attach -b <block>
   remote: rex -S ssh://host attach -b <block>
   no rex: ssh -t host 'cd <dir> && <harness …>'
               │
          harness TUI (claude / opencode / agy)
           └─ hooks ──printf OSC 7501──► /dev/tty
```

### Terminal widget (`loom-ui`)

- Add **`egui_term` 0.1** (alacritty_terminal 0.25, egui 0.31, which matches our
  eframe). It provides grid rendering, colors, cursor, selection, scrollback,
  mouse reporting and keyboard → escape-sequence encoding.
- We need two things from it beyond rendering: the **raw byte stream** (to parse
  OSC 7501) and **read access to the grid** (for screen detection). The spike
  checks whether its PTY backend exposes both. If it doesn't, we vendor the
  crate (it's small) and feed it from our own `PtySession`.
- There's one `TerminalView` per running session. It stays alive while hidden,
  so switching sessions is instant and keeps scrollback. Screen detection also
  needs the grid of sessions that aren't open.
- Focus: when the terminal has focus, it takes **all** keys, including Tab, Esc
  and Ctrl-*. Loom's global shortcuts move to `Ctrl+Shift+…`, and clicking
  outside the terminal releases focus.
- Colors come from the Loom `Palette`, mapped onto alacritty's 16-color table.
  Font size and scrollback length are set in Settings.

### PTY + transport (`loom-harness`)

Replace `RexBackend`, `ClaudeStreamAdapter` and `AcpAdapter` with a single
`PtyAdapter`:

```rust
pub enum PtyCommand { Write(Vec<u8>), Resize { cols: u16, rows: u16 }, Detach, Kill }

pub enum HarnessEvent {
    StatusChanged(SessionStatus),
    SessionIdAssigned(String),
    RexBlockAssigned(String),
    Output(Vec<u8>),          // raw bytes for the terminal
    Detached,                 // attach exited, block still alive
    Finished { exit_code: i32 },
}
```

- `Message`, `PermissionRequested`, `SendUserMessage` and `RespondPermission`
  are removed, along with the stripped-text `pty_buffers`.
- **Detach ≠ stop.** Closing Loom or the pane only detaches. The `Stop` button
  kills the rex block.
- Launch: `rex [-S uri] new --json --cwd <dir> --env LOOM_SESSION_ID=<sid> -- <harness cmdline>`,
  then attach in a PTY. (The spike confirms how rex passes env, and falls back
  to `env LOOM_SESSION_ID=… <harness>` if needed.)
- Reattach on startup: for every session that is Working, Idle or NeedsYou,
  `rex ls --json` on its host. If the block is alive, attach in the background.
  If it's gone, mark the session `Finished`. Relaunch then resumes it.
- Local rex: `RexBackend::check_available` already exists. Loom shows a "rex not
  installed" banner with install instructions when the local server is
  missing. (It isn't installed on this machine yet.)

### Command lines (fixes current bugs)

`build_harness_cmdline` currently passes the prompt positionally to all three
harnesses. That's wrong for opencode (the positional argument is the project
dir) and for agy (a positional prompt is not interactive). Corrected:

| Harness | New | Resume | Initial prompt | Model | Mode |
|---|---|---|---|---|---|
| claude | `--session-id <uuid>` (Loom chooses it) | `--resume <id>` | positional | `--model` | `--permission-mode` |
| opencode | `--session <id>` (creates it if missing) | `--session <id>` | `--prompt <p>` | `--model` | n/a |
| agy | id from `SessionStart` hook | `--conversation <id>` | `-i <p>` | `--model` | `--mode` |

### Status: hooks + screen detection

This follows the approach [herdr](https://herdr.dev/tui/docs/agents/) uses.
Herdr reads each pane's live bottom rows against a per-agent rule manifest, and
uses integration hooks where an agent provides them. A visible blocker on
screen always overrides a hook-reported state, because a hook can be stale but
a permission dialog on screen can't.

**1. Hooks → OSC 7501.** Hooks write
`ESC ] 7501 ; state=<s>:app=<h>[:sid=<id>] BEL` to `/dev/tty`. That sequence
flows through PTY → rex/ssh → Loom without a side channel, and the existing
`Osc7501StreamParser` handles it. All hooks no-op unless `LOOM_SESSION_ID` is
set, so they never fire outside Loom.

| Harness | Injection | Hook → state |
|---|---|---|
| claude | `--settings '<json>'` per launch, so nothing is written to user config | `SessionStart` → idle; `UserPromptSubmit`/`PreToolUse` → working; `Notification` (permission / idle prompt) → blocked; `Stop` → idle |
| opencode | Plugin `loom-status.js` loaded through `OPENCODE_CONFIG_CONTENT` (herdr installs the equivalent at `~/.config/opencode/plugins/herdr-agent-state.js`) | busy → working, `permission.asked` → blocked, `session.idle` → idle |
| agy | Global `~/.gemini/config/hooks.json` entry named `loom`, installed once (the same file herdr's integration writes; we haven't found a per-launch way to inject it) | `SessionStart` → idle + `sid` (`conversationId`); `PreInvocation` → working; `Stop` → idle |

agy's hooks, from the docs embedded in agy 1.5.31: `SessionStart`,
`PreToolUse`, `PostToolUse`, `PreInvocation`, `PostInvocation` and `Stop`. Each
receives camelCase JSON on stdin (`conversationId`, `transcriptPath`, `cwd`,
`hookEventName`, …) and **must print a JSON object to stdout** (`{}`). There is
**no permission/notification event**, so agy's blocked state has to come from
the screen. Herdr does the same thing: its agy integration is session-id only,
with the comment "Lifecycle state comes from Herdr's screen detection".

For remote hosts, the hook script and the opencode plugin get copied over on
first launch (`rex`/`ssh` + `cat >`).

**2. Screen detection.** Every ~500 ms, and only when output has changed, Loom
reads the bottom rows of each running session's alacritty grid. It matches
them against per-harness rules kept as data in
`crates/loom-harness/rules/<harness>.toml`: `region` (bottom N non-empty
lines), `contains` / `regex`, and `state`. The first rules are written from
observation, using herdr's manifests as a reference for what to look at:

- agy blocked: the bottom 2 lines contain `navigate` + `tab amend` (permission)
  or `navigate` + `esc skip` (question), or the trust dialog appears.
- claude blocked: `do you want to proceed?` with `esc to cancel` below the last
  horizontal rule.
- opencode: covered by its plugin. Screen rules are only a fallback.

**Arbitration:**
- A screen blocker sets NeedsYou, whatever the hook last reported.
- When the blocker disappears, the status falls back to the last hook state.
- Process exit sets Finished (exit 0) or Failed (anything else).
- Working → Idle waits about 700 ms to confirm before publishing, to avoid
  flicker. Herdr uses the same debounce.

**Status semantics:** add `SessionStatus::Idle`, meaning the turn is done and
the agent is waiting for you. `Finished` now means the process exited. The
Inbox shows NeedsYou and Idle. Desktop notifications fire on transitions into
NeedsYou and Idle.

## UI changes

- **Session pane:** the header (title, pills, Stop/Launch/Delete/Post Summary)
  plus the terminal filling the rest. The transcript, composer, PTY quick keys
  and permission banner are removed.
- **New session modal:** the Transport selector is removed. Initial prompt and
  Mode stay.
- **Inbox:** adds Idle.
- **Settings:** terminal font size, scrollback lines, and local rex status with
  install instructions.
- **Post Summary:** the transcript no longer exists, so summaries come from the
  harness's own log:
  - claude: `~/.claude/projects/**/<sid>.jsonl`
  - agy: `transcriptPath` from the hook payload
  - opencode: `opencode export <sid>`

  Recent scrollback is the fallback.

## Schema (`loom-core`)

Edit in place, since there is no data to migrate:

- `sessions`: drop `transport`. Add `transcript_path TEXT NULL`, which the agy
  hook fills in.
- Drop the `messages` table along with `ChatMessage` and `MessageRole`.
- `TransportKind` is removed. Sessions on hosts without rex get no persistence
  automatically, so there's nothing to store.

## Milestones

0. **Spike** (throwaway branch): `egui_term` in a bare eframe window running
   `claude` and `agy` through local `rex attach`. Confirm:
   - raw bytes and grid access
   - resize
   - `printf OSC > /dev/tty` from claude and agy hooks reaches the stream
     through rex
   - how rex passes env
1. `PtyAdapter` + `TerminalView` for local rex sessions. Remove the structured
   transport, `messages` and the chat UI. Fix the command lines.
2. Status: claude `--settings` hooks, opencode plugin, agy `hooks.json`
   install, screen-rule engine + initial rules, arbitration, the `Idle` status,
   and the Inbox change.
3. Persistence: detach on exit, reattach on startup, Stop = kill the block.
4. Remote: `rex -S`, the `ssh -t` fallback, and copying hook scripts to remote
   hosts.
5. Post Summary from the harness logs, settings, and README.

## Open questions

1. agy runs hooks with `sh -c`. Does the hook process still have the session's
   controlling tty, so it can write to `/dev/tty`? If it doesn't, agy hooks
   would need to write to a status file that Loom polls through rex. The spike
   answers this.
2. Is there a per-launch way to load an agy hook (a plugin dir flag or
   `ANTIGRAVITY_CLI_CONFIG_DIR`) without replacing the user's auth/config? If
   there isn't, the global `loom` entry gated by `LOOM_SESSION_ID` is fine.
