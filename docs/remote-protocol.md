# Remote Control & Client-Server protocol

Loom uses a unified JSON-RPC + server-push event protocol for both desktop (`loom-desktop`) and mobile (`mobile/android`) clients talking to `loomd` servers over Tailscale, LAN (WSS), or a local Unix socket. Nothing goes through a cloud relay: clients connect straight to each machine's `loomd`.

This document describes the wire protocol, version **2** (backward compatible with version **1**). The server is `crates/loom-server` + `crates/loom-remote` + `crates/loom-harness`. The reference clients are `crates/loom-client` (used by `loom-desktop`) and the Android app in `mobile/android` (`data/LoomClient.kt`).

## Transport

- **WebSocket over TLS** (`wss://<host>:<port>/`), default port **7520**. Text frames only, each one JSON object, 1 MiB at most.
- The desktop binds the address set under **Settings → Remote Control**. With no address set it picks the Tailscale address first (`100.64.0.0/10`, `fd7a:115c:a1e0::/48`), then a private LAN address. It never binds a public address unless you type one in.
- The certificate is **self-signed** and made once, then kept in `~/.config/loom/remote/{cert,key}.der`. Clients don't check a CA or the host name. They **pin the SHA-256 of the leaf certificate's DER encoding** (64 lowercase hex digits), which they get from the pairing QR code. Turning Remote Control off and on keeps the certificate. Deleting those files makes a new one, so every phone has to pair again.
- The server pings every 20 s. The TLS handshake must finish within 10 s.

## Messages

Requests and responses use the same shape as the local control socket (`crates/loom-core/src/control.rs`):

```json
{"id": 7, "method": "session.list", "params": {}}
{"id": 7, "ok": true, "result": [ ... ]}
{"id": 7, "ok": false, "error": "session 0193… has no live terminal"}
```

`id` is chosen by the client and echoed back. Responses can arrive out of order. Events the server pushes have no `id`:

```json
{"event": "session.updated", "data": { ... }}
```

## Signing in

The **first** message on every connection must be `hello` or `pair`. Anything else gets `sign in with \`hello\` or \`pair\` first`. A client that doesn't sign in within 15 s is disconnected.

### `pair`: redeem a pairing code

Pairing codes come from **Settings → Remote Control → Pair a phone**, or from `loom remote pair`. A code is 8 characters from `ABCDEFGHJKMNPQRSTUVWXYZ23456789`, shown as `ABCD-2345`. The server ignores case, dashes and spaces. A code works once, lasts 5 minutes, and is burned after 5 wrong tries.

```json
{"id": 1, "method": "pair", "params": {"code": "ABCD2345", "device_name": "Pixel 9"}}
{"id": 1, "ok": true, "result": {"protocol": 2, "device_id": "0193…", "server_id": "8c1f…", "server_name": "laptop", "loom_version": "0.3.1", "token": "…"}}
```

`token` appears only in the reply to `pair`. Store it securely (the Android app keeps it encrypted with an Android Keystore key). The desktop keeps only its SHA-256, in the `remote_device` table. `device_name` is cut to 60 characters.

### `hello`: sign in with a saved token

```json
{"id": 1, "method": "hello", "params": {"token": "…", "protocol": 2}}
{"id": 1, "ok": true, "result": {"protocol": 2, "device_id": "0193…", "server_id": "8c1f…", "server_name": "laptop", "loom_version": "0.3.1"}}
```

Clients requesting `protocol: 1` receive `protocol: 1` and continue using v1 `terminal.frame` streaming unchanged.

If the device was removed in Loom, the reply is the error `unknown device; it may have been removed in Loom. Pair again.`, and clients should stop retrying.

### Rate limiting

Each IP address gets 5 failed `hello` or `pair` attempts per 60 s. After that the server turns it away without checking.

### Pairing link

The QR code encodes:

```
loom://pair?h=<host>&p=<port>&fp=<sha256 hex>&c=<code>&n=<server name>
```

Values are percent-encoded, and IPv6 hosts appear without brackets. When a phone pairs by typing the address and code instead, it has no fingerprint to pin. It connects once, shows the fingerprint it saw, and asks the user to compare it with the one in Settings (shown as `ab12cd34…9f8e7d6c`) before redeeming the code.

## Methods

Once signed in, a client can call every method on the local control socket. Params and results are the same; see `crates/loom-harness/src/control.rs` and `loom --help`:

| Area | Methods |
| --- | --- |
| Server | `ping`, `server.info`, `whoami`, `host.list` |
| Workstreams | `workstream.list`, `workstream.get`, `workstream.create`, `workstream.update`, `workstream.archive`, `workstream.inspect_archive`, `workstream.unarchive`, `workstream.delete`, `workstream.links`, `workstream.link`, `workstream.unlink`, `workstream.set_ticket` |
| Sessions | `session.list`, `session.get`, `session.create`, `session.update`, `session.launch`, `session.stop`, `session.archive`, `session.restore`, `session.delete`, `session.wait`, `session.read`, `session.screen`, `session.send`, `session.input`, `session.post_summary` |
| Inbox | `question.list`, `question.get`, `question.answer`, `question.dismiss` |
| Filesystem & History | `dir.list`, `file.upload`, `history.list` |
| Tickets & Trackers | `ticket.list`, `ticket.get_details`, `ticket.post_comment`, `tracker.plugins`, `tracker.config.get`, `tracker.config.set`, `tracker.sync` |

Notes on some of these:

- `session.input {session_id, data}` writes `data` to the terminal as-is, without pressing Enter. Use it for keys such as Esc (`\u001b`), arrows (`\u001b[A`) and Ctrl+C (`\u0003`). `session.send {session_id, data, enter}` types text and, by default, presses Enter.
- `session.archive {session_id}` stops a session if it's running and hides it from its workstream. `session.restore {session_id, launch}` brings it back and, when `launch` is true, starts it again, resuming its recorded agent session.
- `file.upload {upload_id, name, offset, data_b64}` stores one chunk of a file in a private temporary directory and returns `{upload_id, path, size}`. Leave `upload_id` out of the first chunk, then repeat the returned one with the same `name`. Keep each message under 1 MiB; files can be up to 100 MB.
- `session.screen {session_id}` returns the current screen in the same form as a full `terminal.frame`, without `session_id` and `full`. Its `lines` hold every row in order, as `{spans}` without a `row` field.

A phone can **not** call `remote.*` (only the desktop manages Remote Control), `question.ask` (only agents inside sessions ask questions), or `hello`/`pair` again. These fail with `<method> isn't available over Remote Control`.

### Raw Terminal Byte Streaming (Protocol v2)

Desktop clients (`loom-desktop` / `loom-client`) subscribe to raw PTY/Rex output bytes to drive a full-fidelity local terminal emulator (`loom-term`):

```json
{"id": 11, "method": "terminal.stream.subscribe", "params": {"session_id": "0193…"}}
{"id": 11, "ok": true, "result": {"subscribed": true}}
```

Immediately after subscribing (and on resync if a client lags behind the broadcast buffer), the server pushes `terminal.stream.init`:

```json
{"event": "terminal.stream.init", "data": {"session_id": "0193…", "cols": 120, "rows": 40, "remote_sized": false, "seq": 42, "truncated": false, "data_b64": "…"}}
```

Subsequent live output arrives as `terminal.bytes`:

```json
{"event": "terminal.bytes", "data": {"session_id": "0193…", "seq": 43, "reset": false, "data_b64": "…"}}
```

Call `terminal.stream.unsubscribe {session_id}` to stop the stream. The same methods (plus `events.subscribe`, `terminal.resize`, and `terminal.release`) are also available over the local Unix socket (`$XDG_RUNTIME_DIR/loom/control.sock`) while preserving one-shot `loom` CLI requests.

### Terminal streaming (v1 frames)

```json
{"id": 9, "method": "terminal.subscribe", "params": {"session_id": "0193…"}}
{"id": 9, "ok": true, "result": {"subscribed": true}}
```

This fails with `session <id> has no live terminal` when the session isn't running. Start it with `session.launch`, then subscribe again. While subscribed, the server sends `terminal.frame` at most every 80 ms, and only when the screen changed. `terminal.unsubscribe {session_id}` stops the stream. A client can subscribe to several sessions at once.

### Scrolling and scrollback

- `terminal.scrollback {session_id, offset?, limit?}` returns up to `limit` (default 200, max 500) styled scrollback lines starting `offset` lines above the visible screen (`offset: 0` ends at the line immediately above row 0), ordered oldest first: `{"total": 412, "offset": 0, "lines": [{"spans": [...]}]}`. Returns an empty list in alternate screen mode.
- `terminal.scroll {session_id, lines}` forwards a vertical scroll gesture (`lines > 0` scrolls up, `lines < 0` scrolls down, clamped to ±50) to a program that accepts mouse wheel or alternate-scroll input (indicated by `mouse_scroll: true` on `terminal.frame`). It does not disturb the desktop's normal-screen scroll position.

### Sizing the terminal for a phone

A session has one terminal, sized by the desktop. A phone can borrow it:

```json
{"id": 10, "method": "terminal.resize", "params": {"session_id": "0193…", "cols": 52, "rows": 30}}
{"id": 10, "ok": true, "result": {"cols": 52, "rows": 30}}
```

- The terminal, and the program in it, take that size. Columns are clamped to 20–500 and rows to 5–300, and the reply carries the size actually used. A phone sends this again whenever its viewport changes, such as when the keyboard opens.
- The desktop shows the narrower terminal, with a **sized for phone** badge, until the size is given back.
- The size goes back to the desktop's when:
  - the phone calls `terminal.release {session_id}`
  - the phone unsubscribes or disconnects
  - someone opens, types, or clicks in that terminal on the desktop, which always wins
- When several phones resize the same terminal, the latest one wins. The size restored afterwards is always the desktop's.
- Frames carry `remote_sized`: true while a phone holds the size. A phone that sized the terminal and then sees `remote_sized: false` knows the desktop took it back. Changing `remote_sized` always sends a full frame.

Without resizing, the phone renders the desktop's columns and scales or scrolls them to fit.

## Events

Every signed-in connection receives these events:

### `session.updated`

A session's status or fields changed.

```json
{"session": { SessionView }, "previous_status": "working", "workstream_title": "Billing", "workstream_muted": false}
```

`previous_status` is `null` when the session is new to the server. Statuses are `ready`, `working`, `idle`, `needs_you`, `finished` and `failed`. The phone notifies on the same transitions as the desktop:
- anything → `needs_you`
- `working` → `idle`
- a running status → `finished` or `failed`

It skips muted sessions and workstreams.

### `question.created`

An agent asked something in the Inbox.

```json
{"question": { Question }, "session_title": "api", "workstream_title": "Billing"}
```

### `state.changed`

Something else in Loom's store changed, such as workstreams, links or answered questions. The event has no data. Re-read whatever you show. It's sent at most once a second.

### `terminal.frame`

Only for subscribed sessions.

```json
{
  "session_id": "0193…", "full": true, "cols": 120, "rows": 40,
  "fg": 14211288, "bg": 1579032,
  "cursor": {"row": 39, "col": 2, "visible": true}, "remote_sized": false,
  "history_lines": 128, "mouse_scroll": false,
  "lines": [{"row": 0, "spans": [{"text": "$ ", "fg": 5294200}, {"text": "cargo test", "style": 1}]}]
}
```

- The first frame after each subscribe, and every frame after a resize, has `full: true` and carries every row. Later frames carry only the rows that changed, and those replace the whole row.
- `remote_sized` is true while a phone holds the terminal's size (see above).
- `history_lines` is the number of scrollback lines available above row 0 (0 in alternate screen).
- `mouse_scroll` is true when the running program handles scroll gestures itself (mouse reporting or alternate-scroll in alternate screen).
- Colours are `0xRRGGBB` integers. A span without `fg` or `bg` uses the frame's default.
- `style` is a bit set: 1 bold, 2 italic, 4 underline, 8 inverse, 16 dim, 32 strikethrough. A span with no style omits it.

### `terminal.closed`

`{"session_id": "…"}`: the subscribed session's terminal ended, and its stream stops.

## Desktop side

- **Settings → Remote Control**: turn it on, choose the address and port, pair a phone (QR code plus typed address and code, with a 5-minute countdown), and see or remove paired phones. The sidebar shows which phone is connected, or how many.
- Settings are saved in `~/.config/loom/remote.json` (`enabled`, `bind_address`, `port`).
- `loom remote status|on|off|pair|devices|revoke <id>` does the same from a terminal. `loom remote pair` prints the QR code as text.
- Removing a phone deletes its token, so the next `hello` from that phone fails.
