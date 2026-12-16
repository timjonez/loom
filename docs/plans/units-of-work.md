# Plan: Units of Work

Status: proposed

## Problem

Today the **ticket is the container**: `Session.ticket_id` is required, and the
ticket carries `workspace_path` / `default_host_id`. That means:

- One-off work requires faking a local ticket.
- There's no way to group sessions around an effort independent of a ticket.
- The session-level DAG (HEAD / THREAD / WAITING, blocking edges) adds
  structure that doesn't match how sessions are actually used.

## Goal

Introduce a **Unit** of work: a container that owns context (optional ticket,
default host + cwd) and holds multiple sessions. Tickets become a
background-synced source you pick from, not the container itself.

## Concepts

| Concept | What it is | Rules |
|---|---|---|
| **Ticket** | Background-synced from Linear / Huly | Read-only source |
| **Unit** | Container for one effort | At most **one unit per ticket**, or ticketless (one-off). Holds default host + cwd. Can be linked to other units. |
| **Session** | One agent run inside a unit | Picks its **own host** (defaults from unit). Gets its **own worktree** (`loom/<unit>/<session>`). |
| **Unit link** | Edge between units | "Related" or "blocks" |

## Schema (`loom-core`)

- New `units` table: `id, title, ticket_id NULL UNIQUE, default_host_id,
  default_cwd, status (active|archived), created_at, updated_at`.
- New `unit_links` table: `from_unit_id, to_unit_id, kind (related|blocks)`.
  Replaces session-to-session edges.
- `sessions`: replace `ticket_id` with `unit_id`; drop `node_role`. Keep
  per-session `host_id`, `cwd`, `worktree_path`.
- Drop `session_edges`.
- Migration: for each ticket that has sessions, create a unit and re-parent
  its sessions.
- `worktree.rs`: branch naming `loom/<unit-slug>/<session-short-id>`; add
  `remove_session_worktree`.

## Workflow

1. **Background sync.** A tokio task syncs Linear and Huly on startup and every
   N minutes. Manual refresh stays available.
2. **New Unit (Ctrl+N).** Ticket picker with search (shows "open existing unit"
   if the ticket already has one) or "One-off" with a title. Set default host
   and cwd.
3. **Add Session (inside a unit).** Harness, transport, model; host and cwd
   prefilled from the unit and editable. Worktree checkbox defaults on when cwd
   is a git repo. If the unit has a ticket, offer to prefill the first prompt
   with key, title and description.
4. **Work.** Same chat and permission UX as today, plus a cross-unit
   **Needs you** badge/filter.
5. **Link units.** "Link to unit…" action on a unit card, or drag in the graph.
6. **Archive unit.** Optionally post a summary to the ticket and offer to clean
   up session worktrees. Archived units leave the board and graph.

## Screens (`loom-ui`)

- **Board (main screen).** One card per active unit: ticket key/title (or
  "one-off"), host/cwd, session status chips, needs-you count. Filters:
  provider, host, needs-you. Clicking a card opens **Unit detail**: session
  list on the left, selected session chat on the right (reuse `chats.rs`).
- **Graph.** All active units as hub nodes with their sessions as satellite
  nodes; unit links drawn between hubs. Reuse the pan/zoom canvas; replace the
  layered `DagLayoutEngine` with a hub-and-satellite (radial/force) layout.
- **Tracker.** Synced ticket browser with "Start unit" / "Open unit" per row.
- **Next / Inbox.** Becomes a board filter or a slim cross-unit view.
- **Removed.** HEAD / THREAD / WAITING roles, the `WaitingOnSibling` status,
  and blocker promotion logic in `update_session_status`.

## Implementation order

1. Schema, models, migration and store tests (`loom-core`).
2. Background ticket sync (`loom-tracker` plus an app task).
3. New Unit and Add Session modals, with per-session worktrees.
4. Board and Unit detail views.
5. Graph rewrite (hub-and-satellite + unit links).
6. Archive flow (writeback + worktree cleanup).

## Open questions

- **Cwd across hosts:** when a session runs on a different host than the unit
  default, is cwd free-typed, or should a unit store a cwd per host?
- **Link semantics:** should "blocks" links have behavior (e.g. a badge), or are
  links purely informational?
- **One-off → ticket:** can a one-off unit be attached to a ticket later
  (allowed if that ticket has no unit yet)?
