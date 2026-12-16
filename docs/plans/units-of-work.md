# Plan: Units of Work

Status: implemented

## Problem

Today the **ticket is the container**: `Session.ticket_id` is required, and the
ticket carries `workspace_path` / `default_host_id`. That means:

- One-off work requires faking a local ticket.
- There's no way to group sessions around an effort independent of a ticket.
- The session-level DAG (HEAD / THREAD / WAITING, blocking edges) adds
  structure that doesn't match how sessions are actually used.

## Goal

Introduce a **Unit** of work: a container that owns context (optional ticket,
default host + cwd) and holds multiple sessions. Tickets become a read-only,
background-synced source you pick from, not the container itself.

## Concepts

| Concept | What it is | Rules |
|---|---|---|
| **Ticket** | Background-synced from Linear / Huly | Read-only; no local state |
| **Unit** | Container for one effort | At most **one unit per ticket**, or ticketless (one-off). Holds default host + cwd. Can be linked to other units. |
| **Session** | One agent run inside a unit | Picks its **own host** and cwd (defaulted from the unit). Gets its **own worktree**. |
| **Unit link** | Edge between units | `related` or `blocks` (both informational) |

## Schema (`loom-core`)

### Target tables

```sql
CREATE TABLE units (
    id              TEXT PRIMARY KEY,
    title           TEXT NOT NULL,
    ticket_id       TEXT UNIQUE REFERENCES tickets(id) ON DELETE SET NULL,
    default_host_id TEXT NOT NULL REFERENCES hosts(id),
    default_cwd     TEXT NOT NULL,
    status          TEXT NOT NULL,          -- active | archived
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

CREATE TABLE unit_links (
    from_unit_id TEXT NOT NULL REFERENCES units(id) ON DELETE CASCADE,
    to_unit_id   TEXT NOT NULL REFERENCES units(id) ON DELETE CASCADE,
    kind         TEXT NOT NULL,             -- related | blocks
    PRIMARY KEY (from_unit_id, to_unit_id),
    CHECK (from_unit_id != to_unit_id)
);

-- sessions: ticket_id -> unit_id, node_role dropped
CREATE TABLE sessions (
    id                 TEXT PRIMARY KEY,
    unit_id            TEXT NOT NULL REFERENCES units(id) ON DELETE CASCADE,
    host_id            TEXT NOT NULL REFERENCES hosts(id),
    title              TEXT NOT NULL,
    harness            TEXT NOT NULL,
    transport          TEXT NOT NULL,
    model              TEXT NOT NULL,
    mode               TEXT NOT NULL,
    status             TEXT NOT NULL,
    harness_session_id TEXT,
    rex_block_id       TEXT,
    cwd                TEXT NOT NULL,
    worktree_path      TEXT,
    created_at         INTEGER NOT NULL,
    updated_at         INTEGER NOT NULL
);
```

- `tickets`: drop `default_host_id` and `workspace_path`. Units now own those,
  so `upsert_ticket` never overwrites local state.
- `session_edges`: dropped.
- `TicketProvider::Local` removed. One-off units replace local tickets.
- `NodeRole`, `EdgeType`, `SessionEdge` and `SessionStatus::WaitingOnSibling`
  removed from `models.rs`.

### Versioned migration

`SqliteStore::migrate` currently only runs `CREATE TABLE IF NOT EXISTS`, with
no version tracking. Introduce `PRAGMA user_version`:

- `user_version = 0` with no tables means a fresh DB: create the v1 schema
  directly and set `user_version = 1`.
- `user_version = 0` with an existing `sessions` table means a legacy DB: run
  the v0 → v1 rebuild below.
- After that, numbered steps (`if version < N { ... }`).

**v0 → v1 rebuild.** SQLite can't drop the `NOT NULL` / FK columns in place,
so rebuild the tables:

1. `PRAGMA foreign_keys = OFF`. This must run outside a transaction.
   **Required:** `messages.session_id` is `ON DELETE CASCADE`, so dropping
   `sessions` with FKs enabled would delete all chat history.
2. `BEGIN`.
3. Create `units` and `unit_links`.
4. Create a unit for every ticket that has sessions:
   - `title` comes from the ticket title.
   - `default_host_id` and `default_cwd` come from `tickets.default_host_id`
     and `tickets.workspace_path`. If those are missing, use the earliest
     session's `host_id` and `cwd`.
   - **Local tickets** become one-off units (`ticket_id = NULL`). The local
     ticket rows are then deleted.
   - Linear and Huly tickets keep `ticket_id`.
5. Convert `status = 'waiting_on_sibling'` to `'ready'`.
6. `CREATE TABLE sessions_new ...`, then
   `INSERT INTO sessions_new SELECT ... JOIN units ON units.<source ticket> = sessions.ticket_id`.
   Keep the ticket → unit mapping in a temp table so one-off units can be
   re-parented too.
7. `DROP TABLE session_edges`, then `DROP TABLE sessions`, then
   `ALTER TABLE sessions_new RENAME TO sessions`.
8. Rebuild `tickets` without `default_host_id` and `workspace_path`, using the
   same copy, drop and rename steps.
9. Run `PRAGMA foreign_key_check`. If it reports anything, roll back.
10. `PRAGMA user_version = 1`, then `COMMIT`, then `PRAGMA foreign_keys = ON`.

Tests: build a v0 DB fixture that includes local, Linear and waiting sessions,
messages and edges. Then assert that messages survive, every session gets a
unit, there are no waiting statuses left, and `user_version = 1`.

## Worktrees (`crates/loom-core/src/worktree.rs`)

- **Branch naming:** `loom/<unit-slug>-<unit-short-id>/<session-short-id>`.
  The short ID prevents collisions between one-off units with the same title,
  such as two units called "Fix tests". The slug is fixed when the worktree is
  created, so renaming the unit later doesn't change the branch.
- **Path:** `<cwd>/.loom-worktrees/<unit-short-id>-<session-short-id>`.
- **`remove_session_worktree(host, repo_cwd, worktree_path, branch)`:**
  - Supports both `HostKind::Local` and `HostKind::Ssh`, the same way
    `create_session_worktree` does.
  - First runs `git -C <wt> status --porcelain` and checks for unpushed
    commits (`git log @{u}..` or a comparison against the base branch).
  - If the worktree is clean, runs `git worktree remove` and then
    `git branch -d`.
  - If it's dirty or has unmerged work, the result says so, and the UI asks
    before running `git worktree remove --force` and `git branch -D`. Nothing
    is wiped silently.

## Background sync (`crates/loom-tracker/src/sync.rs`)

- A tokio task syncs on startup and every N minutes (configurable in
  `trackers.json`). A manual refresh stays available.
- `sync_all` currently calls `store.upsert_ticket` once per ticket, taking the
  `Mutex<Connection>` each time. Add `SqliteStore::upsert_tickets(&[Ticket])`,
  which writes all tickets in a single transaction. Fetching over the network
  happens before the lock is taken, so UI reads are never starved.
- Sync results reach the UI through the existing `status_tx` channel, which
  triggers a reload.

## Workflow

1. **New Unit (Ctrl+N).** Ticket picker with search (shows "Open existing
   unit" if the ticket already has one) or "One-off" with a title. Set
   default host and cwd. The cwd is prefilled from `Host.default_repo_root`
   when set.
2. **Add Session (inside a unit).** Harness, transport, model; host and cwd
   prefilled from the unit. If the host is changed away from the unit's
   `default_host_id`, cwd is re-prefilled from that host's
   `default_repo_root` when set. Otherwise it stays free-typed. The worktree
   checkbox defaults on when cwd is a git repo. If the unit has a ticket,
   offer to prefill the first prompt with key, title and description.
3. **Work.** Same chat and permission UX as today, plus a cross-unit
   **Needs you** badge/filter.
4. **Link units.** "Link to unit…" action on a unit card, or drag in the graph.
5. **Attach / detach ticket.** A one-off unit can be attached to a ticket later,
   and a unit's ticket can be detached. The UNIQUE constraint on
   `units.ticket_id` enforces one unit per ticket. The picker hides tickets
   that already have a unit.
6. **Archive unit.** Optionally post a summary to the ticket, then run the
   safe worktree cleanup above. Archived units leave the board and graph.

## Screens (`loom-ui`)

- **Board (main screen).** One card per active unit: ticket key/title (or
  "one-off"), default host/cwd, session status chips, needs-you count, and a
  **"Blocked by <unit>"** badge while any upstream `blocks` unit is still
  active. Filters: provider, host, needs-you. Clicking a card opens **Unit
  detail**: session list on the left, selected session chat on the right
  (reuse `chats.rs`).
- **Graph.** All active units as hub nodes with their sessions as satellite
  nodes. Unit links are drawn between hubs: `related` links are dashed and
  `blocks` links are solid with an arrow. The pan/zoom canvas is reused, but
  the layered `DagLayoutEngine` is replaced with a hub-and-satellite
  (radial/force) layout.
- **Tracker.** Synced ticket browser with "Start unit" / "Open unit" per row.
  Local ticket creation is removed in favor of one-off units.
- **Next / Inbox.** Becomes a board filter or a slim cross-unit view.
- **Removed.** HEAD / THREAD / WAITING roles, the `WaitingOnSibling` status,
  and the blocker-promotion logic in `update_session_status`.

## Link semantics

Both link kinds are **informational only**: there is no automatic session
gating. `blocks` adds visual feedback (graph edge style and the board badge).

## Implementation order

1. Versioned migration, new schema/models, `upsert_tickets` batch, and
   migration tests (`loom-core`).
2. Background ticket sync (`loom-tracker` plus an app task).
3. Worktree naming and `remove_session_worktree` (local and SSH).
4. New Unit and Add Session modals, plus attach/detach ticket.
5. Board and Unit detail views.
6. Graph rewrite (hub-and-satellite + unit links).
7. Archive flow (writeback + safe worktree cleanup).

## Resolved decisions

- **Cwd across hosts:** free-typed per session. When a session's host differs
  from the unit default, cwd is prefilled from `Host.default_repo_root`. There
  is no per-host cwd map on the unit.
- **Link semantics:** informational. `blocks` adds a distinct edge style and a
  "Blocked by" badge.
- **One-off → ticket:** allowed (attach and detach), guarded by
  `UNIQUE(units.ticket_id)`.
