# Loom

Native Linux GUI for organizing **Claude Code**, **OpenCode**, and **Antigravity (`agy`)** agent sessions around **Linear** and **self-hosted Huly** tickets, with first-class **SSH** and **Rex** support.

## Concepts
- **Unit**: a container for one effort. It has an optional ticket (at most one unit per ticket, or a one-off unit with none), a default host and directory, and any number of sessions. Units can be linked as `related` or `blocks`. Links are informational only and never gate sessions.
- **Session**: one agent run inside a unit, on its own host and directory, optionally isolated in its own git worktree (`loom/<unit-slug>-<unit-id>/<session-id>`).
- **Ticket**: read-only, synced in the background from Linear and Huly.

See [`docs/plans/units-of-work.md`](docs/plans/units-of-work.md) for the design.

## Features
- **Board**: Cards for active units with session status counts, "needs you" and "Blocked by" badges, and filters by provider, host, needs-you and archived. Opening a unit shows its sessions next to the chat.
- **Inbox**: One queue across all active units for sessions that need you, have failed, or are ready to launch.
- **Graph**: Pan/zoom canvas with each active unit as a hub and its sessions arranged around it. `related` links are dashed and `blocks` links are solid arrows. Drag one unit onto another to link them.
- **Chats**: Structured chat & permission approval UI (`agy acp`, `opencode acp`, `claude --output-format stream-json` over local stdio or `ssh -T`), plus live `RexPty` terminal output (`rex -S ssh://...` + OSC 7501 status) and summary writeback to Linear/Huly.
- **Archive**: Stops running sessions, optionally posts a unit summary to the ticket, and removes session worktrees. Worktrees with uncommitted or unpushed work are kept unless you explicitly force removal.
- **Tracker**: Linear GraphQL & self-hosted Huly issue sync (`~/.config/loom/trackers.json`). Sync runs in the background every `sync_interval_minutes` (default 10; `0` disables it). Each ticket row has Start/Open unit.
- **Hosts**: Automatic `~/.ssh/config` host discovery, `rex` availability checks, and one-click `rex server install ssh://...`.

Upgrading from an earlier build migrates `~/.local/share/loom/loom.db` automatically: each ticket that has sessions becomes a unit (local tickets become one-off units) and chat history is preserved.

## Run
```bash
cargo run -p loom-ui
```

## Test
```bash
cargo test --workspace
```
