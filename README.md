# Loom

Native Linux GUI for organizing **Claude Code**, **OpenCode**, and **Antigravity (`agy`)** agent sessions around **Linear** and **self-hosted Huly** tickets, with first-class **SSH** and **Rex** support.

## Features
- **Graph**: Interactive pan/zoom DAG canvas of `HEAD`, `THREAD`, and `WAITING` sessions with live statuses (`Working`, `Needs you`, `Ready`, `Waiting on sibling`, `Finished`, `Failed`), solid/dashed Bezier dependency curves, `Waiting X/Y`, `unblocks N`, right-click actions, and optional isolated `git worktree` creation.
- **Next**: Prioritized action queue for `Needs you` and `Ready` sessions.
- **Chats**: Structured chat & permission approval UI (`agy acp`, `opencode acp`, `claude --output-format stream-json` over local stdio or `ssh -T`), plus live `RexPty` terminal output (`rex -S ssh://...` + OSC 7501 status) and summary writeback to Linear/Huly.
- **Tracker**: Linear GraphQL & self-hosted Huly issue sync (`~/.config/loom/trackers.json`) + local tickets.
- **Hosts**: Automatic `~/.ssh/config` host discovery, `rex` availability checks, and one-click `rex server install ssh://...`.

## Run
```bash
cargo run -p loom-ui
```

## Test
```bash
cargo test --workspace
```
