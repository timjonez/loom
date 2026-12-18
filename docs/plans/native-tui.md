# Plan: Native Harness TUIs

Status: implemented

## Problem

Loom used to drive harnesses in two ways, and neither one showed the real
harness:

- **Structured** (the default) ran `claude --print --output-format
  stream-json`, `opencode acp`, or `agy acp` and drew its own transcript,
  composer and Allow/Deny banner. Every harness feature (slash commands, plan
  mode, diffs, model picker, rich permission prompts) had to be rebuilt in
  Loom, and the JSON parsing dropped tool results and thinking.
- **Rex PTY** ran `rex attach`, a command the `rex` CLI doesn't have, over
  pipes, then stripped ANSI codes and showed plain text.

## Goal

Every session runs the harness's **own interactive TUI**, shown in a terminal
emulator inside the session pane. Loom stays the organizer (workstreams, board,
inbox, graph, trackers, worktrees). It is no longer a chat client.

## Decisions

| Question | Decision |
|---|---|
| Structured transport | Removed: `claude.rs`, `acp.rs`, the transcript, composer, permission banner, `messages` table and `TransportKind` |
| Persistence | Every session runs in a **Rex session**, local or remote, so it survives Loom closing. Loom reattaches on startup. |
| Hosts without Rex | Plain PTY: the harness locally, or `ssh -t` for SSH hosts. It ends when Loom closes, and relaunch resumes through the harness. |
| Status | OSC 7501 (the [Program Status Protocol](https://www.superlogical.com/rex/docs/build/program-status)), which claude, opencode and agy all report on their own. No hooks or screen scraping are needed. |
| Idle in Inbox | Yes. Idle means the turn is done and the agent is waiting for the next prompt. |
| Migration | None. There was no existing data, so the schema was replaced and the v0 migration removed. |

### What changed from the first draft

- **No hooks.** Probing all three harnesses inside Rex showed each one already
  emits OSC 7501, including `blocked` with `kind=permission` for their trust
  and permission prompts (claude 2.1, opencode 2.5, agy 1.5). Per-harness hooks
  and screen-rule detection were dropped.
- **No `rex attach`.** The `rex` CLI only creates, lists, captures and types
  into sessions; `rex block stream` is not implemented. Loom speaks the Rex
  server API directly, the way Rex's own apps do (see below).

## Architecture

```
┌──────────── loom-ui ─────────────┐
│ session pane                     │
│  └─ TerminalView (loom-term)     │◄── keys, mouse, resize
└──────────────▲───────────────────┘
               │ grid                    status / exit ──► SessionManager
┌──────────────┴── loom-harness ───┐                      (store, notifications)
│ LiveTerminal                     │
│  ├─ Rex: control + data WebSocket│── Unix socket ──► rex server (local)
│  │                               │── ssh -L socket ─► rex server (remote)
│  └─ PTY: portable-pty            │── harness, or ssh -t host harness
└──────────────────────────────────┘
```

### `loom-term`

A vendored copy of `egui_term` 0.1.0 (MIT), an alacritty_terminal emulator
drawn with egui. It was changed in these ways:

- The PTY was replaced by a `TermIo` trait (`write`, `resize`), plus a
  `TermFeeder` that pushes output into the emulator from any thread. The same
  widget can then show a local process or a Rex stream.
- Replies to terminal queries can be turned off for Rex, whose own terminal
  already answers them.
- Keyboard input needs focus only, not the pointer over the widget. A focus
  lock keeps Tab, the arrows and Esc for the program.
- `text_tail` reads the screen and scrollback as text, for summaries.
- `spawn_pty` (portable-pty) runs a process for the non-Rex fallback.

### Rex client (`loom-harness::rex`)

The protocol is the one the server documents at `/llms.txt` (API revision 31).
The data handshake follows [rexa](https://github.com/Clete2/rexattach) (MIT).

- **Reach the server** (`link`):
  - Locally, `rex server start --json` gives the socket path.
  - For SSH hosts, the same command runs over Loom's shared ssh master.
    Then `ssh -O forward -L` forwards the remote socket to
    `$XDG_RUNTIME_DIR/loom/rex-<host>.sock`.
- **Create** a session with `session.create`:
  - one terminal running the harness `command`
  - its `cwd`, and `LOOM_SESSION_ID` in its env
  - `exit.on_completion: false`, so the last screen stays readable after the
    harness exits
- **Attach**:
  1. `session.attach`, then `session.own_block` (take), so Loom's size wins.
  2. `program_status` gives the current status.
  3. `data.connect` gives a ticket for the `rex.data.terminal.v1` stream.
- **Stream**:
  - It starts with a Ghostty snapshot, which Loom can't draw. Its end is found
    by looking for the first `ESC _ rex1;<nonce>;{"type":"resize",…} ESC \`
    after the snapshot.
  - Loom then resizes its emulator to that size, resets it, and repaints from
    the terminal's `format` (vt) output.
  - Raw output follows.
- **Status and exit** come from the control connection's `block_event`s:
  `program_status_changed` for the root record, and `child_exited`.
- **Input** goes through the terminal's `write`, one call at a time, so keys
  stay in order. Resizing calls `resize`.
- **Stop** calls `session.destroy`.

### Status

| OSC 7501 `state` | Session status |
|---|---|
| `working` | Working |
| `blocked`, `error` | Needs you |
| `idle`, `done` | Idle |
| harness exits 0 / non-zero | Finished / Failed |

Reports for child records (those with an `id`) are ignored. A status that
arrives after the harness exits is ignored too. Desktop notifications fire on
entering Needs you or Idle.

### Command lines

| Harness | New | Resume | Initial prompt | Model | Permissions |
|---|---|---|---|---|---|
| claude | `--session-id <uuid>` (Loom picks it) | `--resume <uuid>` | positional | `--model` | `--permission-mode` |
| opencode | (none) | `--continue` | `--prompt` | its own config | `--auto` |
| agy | (none) | `--continue` | `--prompt-interactive` | `--model` | `--mode` |

opencode and agy continue the newest conversation in the session's directory.
That directory is the session's own worktree when it has one.

### Post Summary

- For claude sessions on this machine, the summary is the last assistant reply
  in `~/.claude/projects/*/<session-id>.jsonl`.
- Otherwise it is the end of the terminal's text.

## Schema (`loom-core`)

- `sessions` drops `transport` and adds `rex_session_id` next to
  `rex_block_id`.
- The `messages` table and the v0 → v1 migration are gone.
- `SessionStatus` gains `Idle`.

## Tests

- **Unit tests** cover:
  - command lines and shell quoting
  - OSC parsing
  - the snapshot splitter, handshake and block-event mapping
  - status transitions
  - the PTY
  - headless widget rendering, typing and resize
- **`cargo test -p loom-harness -- --ignored --test-threads=1`** runs against
  the local Rex server:
  - A scripted terminal is created, attached, typed into, watched for status
    and exit, and destroyed.
  - claude, opencode and agy are each launched, show their status and screen,
    are reattached from a second manager (as after a Loom restart), and are
    stopped.

## Follow-ups

- Loom only uses the `resize` message right after the snapshot. If another
  Rex client takes ownership of the block, Loom doesn't follow the new size
  until it takes the block back.
- Loom drops any output that arrives while it repaints from `format`, the way
  rexa does. That output is already in the repaint.
- Reattaching runs only at startup and from the **Reattach** button. It does
  not happen automatically when a connection drops.
