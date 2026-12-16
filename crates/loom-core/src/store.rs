use crate::models::{
    ChatMessage, HarnessKind, Host, HostKind, MessageRole, Session, SessionStatus, Ticket,
    TicketProvider, TransportKind, Unit, UnitLink, UnitLinkKind, UnitStatus,
};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;
use std::sync::{Arc, Mutex};

pub const SCHEMA_VERSION: i64 = 1;

const HOSTS_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS hosts (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    ssh_uri TEXT,
    rex_enabled INTEGER NOT NULL DEFAULT 0,
    default_repo_root TEXT
);
"#;

const TICKETS_V1_SQL: &str = r#"
CREATE TABLE tickets (
    id TEXT PRIMARY KEY,
    provider TEXT NOT NULL,
    external_id TEXT,
    external_key TEXT NOT NULL,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL,
    url TEXT,
    updated_at INTEGER NOT NULL
);
"#;

const UNITS_V1_SQL: &str = r#"
CREATE TABLE units (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    ticket_id TEXT UNIQUE REFERENCES tickets(id) ON DELETE SET NULL,
    default_host_id TEXT NOT NULL REFERENCES hosts(id),
    default_cwd TEXT NOT NULL,
    status TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE unit_links (
    from_unit_id TEXT NOT NULL REFERENCES units(id) ON DELETE CASCADE,
    to_unit_id TEXT NOT NULL REFERENCES units(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    PRIMARY KEY (from_unit_id, to_unit_id),
    CHECK (from_unit_id != to_unit_id)
);
"#;

fn sessions_v1_sql(table: &str) -> String {
    format!(
        r#"
CREATE TABLE {table} (
    id TEXT PRIMARY KEY,
    unit_id TEXT NOT NULL REFERENCES units(id) ON DELETE CASCADE,
    host_id TEXT NOT NULL REFERENCES hosts(id),
    title TEXT NOT NULL,
    harness TEXT NOT NULL,
    transport TEXT NOT NULL,
    model TEXT NOT NULL,
    mode TEXT NOT NULL,
    status TEXT NOT NULL,
    harness_session_id TEXT,
    rex_block_id TEXT,
    cwd TEXT NOT NULL,
    worktree_path TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
"#
    )
}

const MESSAGES_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS messages (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    content_json TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
"#;

const INDEXES_SQL: &str = r#"
CREATE INDEX IF NOT EXISTS idx_sessions_unit ON sessions(unit_id);
CREATE INDEX IF NOT EXISTS idx_messages_session ON messages(session_id, created_at);
"#;

const SESSION_COLS: &str = "id, unit_id, host_id, title, harness, transport, model, mode, status, harness_session_id, rex_block_id, cwd, worktree_path, created_at, updated_at";
const UNIT_COLS: &str =
    "id, title, ticket_id, default_host_id, default_cwd, status, created_at, updated_at";
const TICKET_COLS: &str =
    "id, provider, external_id, external_key, title, description, status, url, updated_at";

#[derive(Clone)]
pub struct SqliteStore {
    conn: Arc<Mutex<Connection>>,
}

impl SqliteStore {
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().context("open in-memory sqlite")?;
        Self::from_connection(conn)
    }

    pub fn open_path(path: impl AsRef<Path>) -> Result<Self> {
        if let Some(parent) = path.as_ref().parent() {
            std::fs::create_dir_all(parent).context("create sqlite parent directory")?;
        }
        let conn = Connection::open(path).context("open sqlite db")?;
        Self::from_connection(conn)
    }

    fn from_connection(mut conn: Connection) -> Result<Self> {
        migrate(&mut conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    // ---- hosts ----

    pub fn upsert_host(&self, host: &Host) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            r#"
            INSERT INTO hosts (id, name, kind, ssh_uri, rex_enabled, default_repo_root)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                kind = excluded.kind,
                ssh_uri = excluded.ssh_uri,
                rex_enabled = excluded.rex_enabled,
                default_repo_root = excluded.default_repo_root
            "#,
            params![
                host.id,
                host.name,
                host.kind.as_str(),
                host.ssh_uri,
                host.rex_enabled as i32,
                host.default_repo_root
            ],
        )?;
        Ok(())
    }

    pub fn list_hosts(&self) -> Result<Vec<Host>> {
        let conn = self.conn.lock().expect("sqlite lock");
        let mut stmt = conn.prepare(
            "SELECT id, name, kind, ssh_uri, rex_enabled, default_repo_root FROM hosts ORDER BY kind ASC, name ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Host {
                id: r.get(0)?,
                name: r.get(1)?,
                kind: HostKind::from_str(&r.get::<_, String>(2)?),
                ssh_uri: r.get(3)?,
                rex_enabled: r.get::<_, i32>(4)? != 0,
                default_repo_root: r.get(5)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
    }

    pub fn delete_host(&self, id: &str) -> Result<()> {
        if id == "local" {
            return Ok(());
        }
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            "UPDATE sessions SET host_id = 'local' WHERE host_id = ?1",
            params![id],
        )?;
        conn.execute("DELETE FROM hosts WHERE id = ?1", params![id])?;
        Ok(())
    }

    // ---- tickets ----

    pub fn upsert_ticket(&self, ticket: &Ticket) -> Result<()> {
        self.upsert_tickets(std::slice::from_ref(ticket))
    }

    /// Upserts a batch of tickets in a single transaction so background sync
    /// holds the connection lock only briefly.
    pub fn upsert_tickets(&self, tickets: &[Ticket]) -> Result<()> {
        let mut conn = self.conn.lock().expect("sqlite lock");
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                r#"
                INSERT INTO tickets (id, provider, external_id, external_key, title, description, status, url, updated_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                ON CONFLICT(id) DO UPDATE SET
                    provider = excluded.provider,
                    external_id = excluded.external_id,
                    external_key = excluded.external_key,
                    title = excluded.title,
                    description = excluded.description,
                    status = excluded.status,
                    url = excluded.url,
                    updated_at = excluded.updated_at
                "#,
            )?;
            for t in tickets {
                stmt.execute(params![
                    t.id,
                    t.provider.as_str(),
                    t.external_id,
                    t.external_key,
                    t.title,
                    t.description,
                    t.status,
                    t.url,
                    t.updated_at,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list_tickets(&self) -> Result<Vec<Ticket>> {
        let conn = self.conn.lock().expect("sqlite lock");
        let mut stmt = conn.prepare(&format!(
            "SELECT {TICKET_COLS} FROM tickets ORDER BY updated_at DESC, external_key ASC"
        ))?;
        let rows = stmt.query_map([], map_ticket)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
    }

    pub fn get_ticket(&self, id: &str) -> Result<Option<Ticket>> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.query_row(
            &format!("SELECT {TICKET_COLS} FROM tickets WHERE id = ?1"),
            params![id],
            map_ticket,
        )
        .optional()
        .map_err(Into::into)
    }

    // ---- units ----

    pub fn upsert_unit(&self, u: &Unit) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            r#"
            INSERT INTO units (id, title, ticket_id, default_host_id, default_cwd, status, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            ON CONFLICT(id) DO UPDATE SET
                title = excluded.title,
                ticket_id = excluded.ticket_id,
                default_host_id = excluded.default_host_id,
                default_cwd = excluded.default_cwd,
                status = excluded.status,
                updated_at = excluded.updated_at
            "#,
            params![
                u.id,
                u.title,
                u.ticket_id,
                u.default_host_id,
                u.default_cwd,
                u.status.as_str(),
                u.created_at,
                u.updated_at,
            ],
        )
        .map_err(|e| unique_ticket_err(e, u.ticket_id.as_deref()))?;
        Ok(())
    }

    pub fn get_unit(&self, id: &str) -> Result<Option<Unit>> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.query_row(
            &format!("SELECT {UNIT_COLS} FROM units WHERE id = ?1"),
            params![id],
            map_unit,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn unit_for_ticket(&self, ticket_id: &str) -> Result<Option<Unit>> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.query_row(
            &format!("SELECT {UNIT_COLS} FROM units WHERE ticket_id = ?1"),
            params![ticket_id],
            map_unit,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn list_units(&self, include_archived: bool) -> Result<Vec<Unit>> {
        let conn = self.conn.lock().expect("sqlite lock");
        let sql = if include_archived {
            format!("SELECT {UNIT_COLS} FROM units ORDER BY updated_at DESC")
        } else {
            format!("SELECT {UNIT_COLS} FROM units WHERE status = 'active' ORDER BY updated_at DESC")
        };
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], map_unit)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
    }

    /// Attaches (`Some`) or detaches (`None`) a ticket. Fails if the ticket
    /// already belongs to another unit.
    pub fn set_unit_ticket(&self, unit_id: &str, ticket_id: Option<&str>, now: i64) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            "UPDATE units SET ticket_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![ticket_id, now, unit_id],
        )
        .map_err(|e| unique_ticket_err(e, ticket_id))?;
        Ok(())
    }

    pub fn set_unit_status(&self, unit_id: &str, status: UnitStatus, now: i64) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            "UPDATE units SET status = ?1, updated_at = ?2 WHERE id = ?3",
            params![status.as_str(), now, unit_id],
        )?;
        Ok(())
    }

    // ---- unit links ----

    /// Adds or updates the link between two units. Any existing link in the
    /// opposite direction is replaced so a pair has at most one link.
    pub fn upsert_unit_link(&self, link: &UnitLink) -> Result<()> {
        if link.from_unit_id == link.to_unit_id {
            bail!("a unit cannot be linked to itself");
        }
        let mut conn = self.conn.lock().expect("sqlite lock");
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM unit_links WHERE from_unit_id = ?1 AND to_unit_id = ?2",
            params![link.to_unit_id, link.from_unit_id],
        )?;
        tx.execute(
            r#"
            INSERT INTO unit_links (from_unit_id, to_unit_id, kind)
            VALUES (?1, ?2, ?3)
            ON CONFLICT(from_unit_id, to_unit_id) DO UPDATE SET kind = excluded.kind
            "#,
            params![link.from_unit_id, link.to_unit_id, link.kind.as_str()],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn remove_unit_link(&self, from_unit_id: &str, to_unit_id: &str) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            "DELETE FROM unit_links WHERE from_unit_id = ?1 AND to_unit_id = ?2",
            params![from_unit_id, to_unit_id],
        )?;
        Ok(())
    }

    pub fn list_unit_links(&self) -> Result<Vec<UnitLink>> {
        let conn = self.conn.lock().expect("sqlite lock");
        let mut stmt = conn.prepare("SELECT from_unit_id, to_unit_id, kind FROM unit_links")?;
        let rows = stmt.query_map([], |r| {
            Ok(UnitLink {
                from_unit_id: r.get(0)?,
                to_unit_id: r.get(1)?,
                kind: UnitLinkKind::from_str(&r.get::<_, String>(2)?),
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
    }

    // ---- sessions ----

    pub fn upsert_session(&self, s: &Session) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            &format!(
                r#"
            INSERT INTO sessions ({SESSION_COLS})
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
            ON CONFLICT(id) DO UPDATE SET
                unit_id = excluded.unit_id,
                host_id = excluded.host_id,
                title = excluded.title,
                harness = excluded.harness,
                transport = excluded.transport,
                model = excluded.model,
                mode = excluded.mode,
                status = excluded.status,
                harness_session_id = excluded.harness_session_id,
                rex_block_id = excluded.rex_block_id,
                cwd = excluded.cwd,
                worktree_path = excluded.worktree_path,
                updated_at = excluded.updated_at
            "#
            ),
            params![
                s.id,
                s.unit_id,
                s.host_id,
                s.title,
                s.harness.as_str(),
                s.transport.as_str(),
                s.model,
                s.mode,
                s.status.as_str(),
                s.harness_session_id,
                s.rex_block_id,
                s.cwd,
                s.worktree_path,
                s.created_at,
                s.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn get_session(&self, id: &str) -> Result<Option<Session>> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.query_row(
            &format!("SELECT {SESSION_COLS} FROM sessions WHERE id = ?1"),
            params![id],
            map_session,
        )
        .optional()
        .map_err(Into::into)
    }

    /// Lists sessions in one unit (oldest first), or all sessions (most
    /// recently updated first).
    pub fn list_sessions(&self, unit_id: Option<&str>) -> Result<Vec<Session>> {
        let conn = self.conn.lock().expect("sqlite lock");
        if let Some(uid) = unit_id {
            let mut stmt = conn.prepare(&format!(
                "SELECT {SESSION_COLS} FROM sessions WHERE unit_id = ?1 ORDER BY created_at ASC"
            ))?;
            let rows = stmt.query_map(params![uid], map_session)?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
        } else {
            let mut stmt = conn.prepare(&format!(
                "SELECT {SESSION_COLS} FROM sessions ORDER BY updated_at DESC"
            ))?;
            let rows = stmt.query_map([], map_session)?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
        }
    }

    pub fn update_session_status(&self, session_id: &str, status: SessionStatus, now: i64) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            "UPDATE sessions SET status = ?1, updated_at = ?2 WHERE id = ?3",
            params![status.as_str(), now, session_id],
        )?;
        Ok(())
    }

    pub fn delete_session(&self, session_id: &str) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute("DELETE FROM sessions WHERE id = ?1", params![session_id])?;
        Ok(())
    }

    // ---- messages ----

    pub fn append_message(&self, msg: &ChatMessage) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            "INSERT INTO messages (id, session_id, role, content_json, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![msg.id, msg.session_id, msg.role.as_str(), msg.content_json, msg.created_at],
        )?;
        Ok(())
    }

    pub fn list_messages(&self, session_id: &str) -> Result<Vec<ChatMessage>> {
        let conn = self.conn.lock().expect("sqlite lock");
        let mut stmt = conn.prepare(
            "SELECT id, session_id, role, content_json, created_at FROM messages WHERE session_id = ?1 ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(params![session_id], |r| {
            Ok(ChatMessage {
                id: r.get(0)?,
                session_id: r.get(1)?,
                role: MessageRole::from_str(&r.get::<_, String>(2)?),
                content_json: r.get(3)?,
                created_at: r.get(4)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
    }
}

fn map_ticket(r: &rusqlite::Row<'_>) -> rusqlite::Result<Ticket> {
    Ok(Ticket {
        id: r.get(0)?,
        provider: TicketProvider::from_str(&r.get::<_, String>(1)?),
        external_id: r.get(2)?,
        external_key: r.get(3)?,
        title: r.get(4)?,
        description: r.get(5)?,
        status: r.get(6)?,
        url: r.get(7)?,
        updated_at: r.get(8)?,
    })
}

fn map_unit(r: &rusqlite::Row<'_>) -> rusqlite::Result<Unit> {
    Ok(Unit {
        id: r.get(0)?,
        title: r.get(1)?,
        ticket_id: r.get(2)?,
        default_host_id: r.get(3)?,
        default_cwd: r.get(4)?,
        status: UnitStatus::from_str(&r.get::<_, String>(5)?),
        created_at: r.get(6)?,
        updated_at: r.get(7)?,
    })
}

fn map_session(r: &rusqlite::Row<'_>) -> rusqlite::Result<Session> {
    Ok(Session {
        id: r.get(0)?,
        unit_id: r.get(1)?,
        host_id: r.get(2)?,
        title: r.get(3)?,
        harness: HarnessKind::from_str(&r.get::<_, String>(4)?),
        transport: TransportKind::from_str(&r.get::<_, String>(5)?),
        model: r.get(6)?,
        mode: r.get(7)?,
        status: SessionStatus::from_str(&r.get::<_, String>(8)?),
        harness_session_id: r.get(9)?,
        rex_block_id: r.get(10)?,
        cwd: r.get(11)?,
        worktree_path: r.get(12)?,
        created_at: r.get(13)?,
        updated_at: r.get(14)?,
    })
}

fn unique_ticket_err(e: rusqlite::Error, ticket_id: Option<&str>) -> anyhow::Error {
    match (&e, ticket_id) {
        (rusqlite::Error::SqliteFailure(f, _), Some(tid))
            if f.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            anyhow::anyhow!("ticket {tid} already belongs to another unit")
        }
        _ => e.into(),
    }
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        params![name],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

fn migrate(conn: &mut Connection) -> Result<()> {
    conn.execute_batch("PRAGMA journal_mode = WAL;")?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > SCHEMA_VERSION {
        bail!("database schema v{version} is newer than this build supports (v{SCHEMA_VERSION})");
    }

    if version < 1 {
        if table_exists(conn, "sessions")? {
            // FKs must be off while rebuilding tables: `messages.session_id`
            // cascades, so dropping `sessions` with FKs on would delete all
            // chat history. This pragma is a no-op inside a transaction.
            conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
            let result = migrate_v0_to_v1(conn);
            conn.execute_batch("PRAGMA foreign_keys = ON;")?;
            result.context("migrate database v0 -> v1")?;
        } else {
            let tx = conn.transaction()?;
            tx.execute_batch(HOSTS_SQL)?;
            tx.execute_batch(TICKETS_V1_SQL)?;
            tx.execute_batch(UNITS_V1_SQL)?;
            tx.execute_batch(&sessions_v1_sql("sessions"))?;
            tx.execute_batch(MESSAGES_SQL)?;
            tx.execute_batch(INDEXES_SQL)?;
            tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
            tx.commit()?;
        }
    }

    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    Ok(())
}

/// Rebuilds a v0 database (ticket-owned sessions + session DAG) into v1
/// (units). Must run with `foreign_keys = OFF`.
fn migrate_v0_to_v1(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(UNITS_V1_SQL)?;
    tx.execute_batch(
        "CREATE TEMP TABLE ticket_unit_map (ticket_id TEXT PRIMARY KEY, unit_id TEXT NOT NULL);",
    )?;

    struct Group {
        ticket_id: String,
        provider: Option<String>,
        title: Option<String>,
        ticket_host: Option<String>,
        ticket_cwd: Option<String>,
        first_host: String,
        first_cwd: String,
        created_at: i64,
        updated_at: i64,
    }

    let groups: Vec<Group> = {
        let mut stmt = tx.prepare(
            r#"
            SELECT g.ticket_id, t.provider, t.title,
                   (SELECT h.id FROM hosts h WHERE h.id = t.default_host_id),
                   NULLIF(TRIM(t.workspace_path), ''),
                   (SELECT s.host_id FROM sessions s WHERE s.ticket_id = g.ticket_id ORDER BY s.created_at ASC, s.rowid ASC LIMIT 1),
                   (SELECT s.cwd FROM sessions s WHERE s.ticket_id = g.ticket_id ORDER BY s.created_at ASC, s.rowid ASC LIMIT 1),
                   g.min_created, g.max_updated
            FROM (SELECT ticket_id, MIN(created_at) AS min_created, MAX(updated_at) AS max_updated
                  FROM sessions GROUP BY ticket_id) g
            LEFT JOIN tickets t ON t.id = g.ticket_id
            ORDER BY g.min_created ASC
            "#,
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Group {
                ticket_id: r.get(0)?,
                provider: r.get(1)?,
                title: r.get(2)?,
                ticket_host: r.get(3)?,
                ticket_cwd: r.get(4)?,
                first_host: r.get(5)?,
                first_cwd: r.get(6)?,
                created_at: r.get(7)?,
                updated_at: r.get(8)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    for (i, g) in groups.iter().enumerate() {
        // Hash first so `worktree::short_id` stays distinct per unit.
        let unit_id = format!("u-{}-m{i}", short_hash(&g.ticket_id));
        // Local tickets become one-off units; tracker tickets stay attached.
        let keep_ticket = matches!(g.provider.as_deref(), Some("linear" | "huly"));
        tx.execute(
            &format!("INSERT INTO units ({UNIT_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, 'active', ?6, ?7)"),
            params![
                unit_id,
                g.title.clone().unwrap_or_else(|| "Recovered sessions".into()),
                keep_ticket.then(|| g.ticket_id.clone()),
                g.ticket_host.clone().unwrap_or_else(|| g.first_host.clone()),
                g.ticket_cwd.clone().unwrap_or_else(|| g.first_cwd.clone()),
                g.created_at,
                g.updated_at,
            ],
        )?;
        tx.execute(
            "INSERT INTO temp.ticket_unit_map (ticket_id, unit_id) VALUES (?1, ?2)",
            params![g.ticket_id, unit_id],
        )?;
    }

    tx.execute(
        "UPDATE sessions SET status = 'ready' WHERE status = 'waiting_on_sibling'",
        [],
    )?;

    tx.execute_batch(&sessions_v1_sql("sessions_new"))?;
    tx.execute(
        r#"
        INSERT INTO sessions_new (id, unit_id, host_id, title, harness, transport, model, mode, status,
                                  harness_session_id, rex_block_id, cwd, worktree_path, created_at, updated_at)
        SELECT s.id, m.unit_id, s.host_id, s.title, s.harness, s.transport, s.model, s.mode, s.status,
               s.harness_session_id, s.rex_block_id, s.cwd, s.worktree_path, s.created_at, s.updated_at
        FROM sessions s
        JOIN temp.ticket_unit_map m ON m.ticket_id = s.ticket_id
        "#,
        [],
    )?;
    tx.execute_batch(
        r#"
        DROP TABLE IF EXISTS session_edges;
        DROP TABLE sessions;
        ALTER TABLE sessions_new RENAME TO sessions;
        DELETE FROM tickets WHERE provider NOT IN ('linear', 'huly');
        "#,
    )?;

    tx.execute_batch(&TICKETS_V1_SQL.replace("CREATE TABLE tickets", "CREATE TABLE tickets_new"))?;
    tx.execute_batch(&format!(
        r#"
        INSERT INTO tickets_new ({TICKET_COLS}) SELECT {TICKET_COLS} FROM tickets;
        DROP TABLE tickets;
        ALTER TABLE tickets_new RENAME TO tickets;
        DROP TABLE temp.ticket_unit_map;
        "#
    ))?;
    tx.execute_batch(MESSAGES_SQL)?;
    tx.execute_batch(INDEXES_SQL)?;

    let violations: i64 = {
        let mut stmt = tx.prepare("PRAGMA foreign_key_check")?;
        let mut rows = stmt.query([])?;
        let mut n = 0;
        while rows.next()?.is_some() {
            n += 1;
        }
        n
    };
    if violations > 0 {
        // Dropping `tx` without committing rolls the whole rebuild back.
        bail!("foreign key check failed with {violations} violation(s); migration rolled back");
    }

    tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
    tx.commit()?;
    Ok(())
}

fn short_hash(s: &str) -> String {
    // FNV-1a: stable across runs, unlike std's RandomState hasher.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{:08x}", h as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local() -> Host {
        Host {
            id: "local".into(),
            name: "Local".into(),
            kind: HostKind::Local,
            ssh_uri: None,
            rex_enabled: true,
            default_repo_root: None,
        }
    }

    fn ticket(id: &str) -> Ticket {
        Ticket {
            id: id.into(),
            provider: TicketProvider::Linear,
            external_id: Some(format!("ext-{id}")),
            external_key: format!("ENG-{id}"),
            title: format!("Ticket {id}"),
            description: String::new(),
            status: "Todo".into(),
            url: None,
            updated_at: 100,
        }
    }

    fn unit(id: &str, ticket_id: Option<&str>) -> Unit {
        Unit {
            id: id.into(),
            title: id.into(),
            ticket_id: ticket_id.map(Into::into),
            default_host_id: "local".into(),
            default_cwd: "/tmp".into(),
            status: UnitStatus::Active,
            created_at: 1,
            updated_at: 1,
        }
    }

    fn session(id: &str, unit_id: &str) -> Session {
        Session {
            id: id.into(),
            unit_id: unit_id.into(),
            host_id: "local".into(),
            title: id.into(),
            harness: HarnessKind::Claude,
            transport: TransportKind::Structured,
            model: "sonnet".into(),
            mode: "auto".into(),
            status: SessionStatus::Ready,
            harness_session_id: None,
            rex_block_id: None,
            cwd: "/tmp".into(),
            worktree_path: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    fn store_with_host() -> SqliteStore {
        let store = SqliteStore::open_in_memory().unwrap();
        store.upsert_host(&local()).unwrap();
        store
    }

    #[test]
    fn fresh_db_is_at_current_version() {
        let store = SqliteStore::open_in_memory().unwrap();
        let conn = store.conn.lock().unwrap();
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
    }

    #[test]
    fn one_unit_per_ticket() {
        let store = store_with_host();
        store.upsert_ticket(&ticket("1")).unwrap();
        store.upsert_unit(&unit("u1", Some("1"))).unwrap();
        let err = store.upsert_unit(&unit("u2", Some("1"))).unwrap_err();
        assert!(err.to_string().contains("already belongs"), "{err}");

        store.upsert_unit(&unit("u2", None)).unwrap();
        assert!(store.set_unit_ticket("u2", Some("1"), 2).is_err());
        store.set_unit_ticket("u1", None, 2).unwrap();
        store.set_unit_ticket("u2", Some("1"), 3).unwrap();
        assert_eq!(store.unit_for_ticket("1").unwrap().unwrap().id, "u2");
    }

    #[test]
    fn unit_links_reject_self_and_replace_reverse() {
        let store = store_with_host();
        store.upsert_unit(&unit("a", None)).unwrap();
        store.upsert_unit(&unit("b", None)).unwrap();
        assert!(
            store
                .upsert_unit_link(&UnitLink {
                    from_unit_id: "a".into(),
                    to_unit_id: "a".into(),
                    kind: UnitLinkKind::Related,
                })
                .is_err()
        );
        store
            .upsert_unit_link(&UnitLink {
                from_unit_id: "a".into(),
                to_unit_id: "b".into(),
                kind: UnitLinkKind::Related,
            })
            .unwrap();
        store
            .upsert_unit_link(&UnitLink {
                from_unit_id: "b".into(),
                to_unit_id: "a".into(),
                kind: UnitLinkKind::Blocks,
            })
            .unwrap();
        let links = store.list_unit_links().unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].from_unit_id, "b");
        assert_eq!(links[0].kind, UnitLinkKind::Blocks);
    }

    #[test]
    fn deleting_unit_cascades_sessions_messages_and_links() {
        let store = store_with_host();
        store.upsert_unit(&unit("a", None)).unwrap();
        store.upsert_unit(&unit("b", None)).unwrap();
        store.upsert_session(&session("s1", "a")).unwrap();
        store
            .append_message(&ChatMessage {
                id: "m1".into(),
                session_id: "s1".into(),
                role: MessageRole::User,
                content_json: "{}".into(),
                created_at: 1,
            })
            .unwrap();
        store
            .upsert_unit_link(&UnitLink {
                from_unit_id: "a".into(),
                to_unit_id: "b".into(),
                kind: UnitLinkKind::Blocks,
            })
            .unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute("DELETE FROM units WHERE id = 'a'", [])
            .unwrap();
        assert!(store.get_session("s1").unwrap().is_none());
        assert!(store.list_messages("s1").unwrap().is_empty());
        assert!(store.list_unit_links().unwrap().is_empty());
    }

    #[test]
    fn deleting_ticket_detaches_unit() {
        let store = store_with_host();
        store.upsert_ticket(&ticket("1")).unwrap();
        store.upsert_unit(&unit("u1", Some("1"))).unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute("DELETE FROM tickets WHERE id = '1'", [])
            .unwrap();
        assert_eq!(store.get_unit("u1").unwrap().unwrap().ticket_id, None);
    }

    #[test]
    fn batch_upsert_tickets_updates_in_place() {
        let store = store_with_host();
        let mut t = ticket("1");
        store.upsert_tickets(&[t.clone(), ticket("2")]).unwrap();
        t.title = "Renamed".into();
        store.upsert_tickets(&[t]).unwrap();
        let all = store.list_tickets().unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(store.get_ticket("1").unwrap().unwrap().title, "Renamed");
    }

    const V0_SCHEMA: &str = r#"
        PRAGMA foreign_keys = ON;
        CREATE TABLE hosts (id TEXT PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL, ssh_uri TEXT,
            rex_enabled INTEGER NOT NULL DEFAULT 0, default_repo_root TEXT);
        CREATE TABLE tickets (id TEXT PRIMARY KEY, provider TEXT NOT NULL, external_id TEXT,
            external_key TEXT NOT NULL, title TEXT NOT NULL, description TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL, url TEXT, default_host_id TEXT, workspace_path TEXT,
            updated_at INTEGER NOT NULL);
        CREATE TABLE sessions (id TEXT PRIMARY KEY,
            ticket_id TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
            host_id TEXT NOT NULL REFERENCES hosts(id), node_role TEXT NOT NULL, title TEXT NOT NULL,
            harness TEXT NOT NULL, transport TEXT NOT NULL, model TEXT NOT NULL, mode TEXT NOT NULL,
            status TEXT NOT NULL, harness_session_id TEXT, rex_block_id TEXT, cwd TEXT NOT NULL,
            worktree_path TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
        CREATE TABLE session_edges (
            parent_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            child_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            edge_type TEXT NOT NULL, PRIMARY KEY (parent_id, child_id));
        CREATE TABLE messages (id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            role TEXT NOT NULL, content_json TEXT NOT NULL, created_at INTEGER NOT NULL);

        INSERT INTO hosts VALUES ('local', 'local', 'local', NULL, 1, NULL);
        INSERT INTO hosts VALUES ('ssh:devbox', 'devbox', 'ssh', 'ssh://devbox', 1, NULL);

        INSERT INTO tickets VALUES ('lin-1', 'linear', 'x1', 'ENG-1', 'Linear work', '', 'Todo', NULL,
            'ssh:devbox', '/srv/repo', 10);
        INSERT INTO tickets VALUES ('local-1', 'local', NULL, 'LOCAL-1', 'Local scratch', '', 'Todo', NULL,
            'gone-host', NULL, 10);
        INSERT INTO tickets VALUES ('lin-idle', 'linear', 'x2', 'ENG-2', 'No sessions', '', 'Todo', NULL,
            NULL, NULL, 10);

        INSERT INTO sessions VALUES ('s1', 'lin-1', 'local', 'HEAD', 'Head', 'claude', 'structured',
            'sonnet', 'auto', 'working', NULL, NULL, '/home/a', NULL, 1, 5);
        INSERT INTO sessions VALUES ('s2', 'lin-1', 'local', 'WAITING', 'Waiter', 'agy', 'structured',
            'gemini', 'auto', 'waiting_on_sibling', NULL, NULL, '/home/a', '/home/a/.loom-worktrees/s2', 2, 6);
        INSERT INTO sessions VALUES ('s3', 'local-1', 'ssh:devbox', 'THREAD', 'Scratch', 'opencode',
            'rex_pty', 'gpt', 'auto', 'finished', NULL, NULL, '/srv/scratch', NULL, 3, 7);
        INSERT INTO session_edges VALUES ('s1', 's2', 'dependency');

        INSERT INTO messages VALUES ('m1', 's1', 'user', '{"text":"hi"}', 1);
        INSERT INTO messages VALUES ('m2', 's1', 'assistant', '{"text":"hello"}', 2);
        INSERT INTO messages VALUES ('m3', 's3', 'assistant', '{"text":"done"}', 3);
    "#;

    #[test]
    fn migrates_v0_database_without_losing_messages() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(V0_SCHEMA).unwrap();
        let store = SqliteStore::from_connection(conn).unwrap();

        {
            let conn = store.conn.lock().unwrap();
            let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
            assert_eq!(v, 1);
            let fk: i64 = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0)).unwrap();
            assert_eq!(fk, 1);
            assert!(!table_exists(&conn, "session_edges").unwrap());
        }

        assert_eq!(store.list_messages("s1").unwrap().len(), 2);
        assert_eq!(store.list_messages("s3").unwrap().len(), 1);

        let units = store.list_units(true).unwrap();
        assert_eq!(units.len(), 2, "only tickets with sessions get units");

        let linear_unit = store.unit_for_ticket("lin-1").unwrap().unwrap();
        assert_eq!(linear_unit.title, "Linear work");
        assert_eq!(linear_unit.default_host_id, "ssh:devbox");
        assert_eq!(linear_unit.default_cwd, "/srv/repo");

        let one_off = units.iter().find(|u| u.ticket_id.is_none()).unwrap();
        assert_eq!(one_off.title, "Local scratch");
        // Ticket host doesn't exist, so fall back to the first session's host/cwd.
        assert_eq!(one_off.default_host_id, "ssh:devbox");
        assert_eq!(one_off.default_cwd, "/srv/scratch");

        let s2 = store.get_session("s2").unwrap().unwrap();
        assert_eq!(s2.unit_id, linear_unit.id);
        assert_eq!(s2.status, SessionStatus::Ready);
        assert_eq!(s2.worktree_path.as_deref(), Some("/home/a/.loom-worktrees/s2"));
        assert_eq!(store.get_session("s3").unwrap().unwrap().unit_id, one_off.id);

        let tickets = store.list_tickets().unwrap();
        assert_eq!(tickets.len(), 2, "local tickets are removed");
        assert!(tickets.iter().all(|t| t.id != "local-1"));

        // Migration is idempotent on reopen.
        drop(units);
        let conn = Arc::try_unwrap(store.conn).ok().unwrap().into_inner().unwrap();
        let store = SqliteStore::from_connection(conn).unwrap();
        assert_eq!(store.list_units(true).unwrap().len(), 2);
    }

    #[test]
    fn failed_migration_rolls_back() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(V0_SCHEMA).unwrap();
        // An orphaned message would violate the v1 FK check.
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF; INSERT INTO messages VALUES ('orphan', 'nope', 'user', '{}', 9);",
        )
        .unwrap();
        let mut conn = conn;
        assert!(migrate(&mut conn).is_err());
        assert!(table_exists(&conn, "session_edges").unwrap());
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, 0);
        assert!(!table_exists(&conn, "units").unwrap());
    }

    #[test]
    fn delete_host_reassigns_sessions_and_preserves_local() {
        let store = SqliteStore::open_in_memory().unwrap();
        store
            .upsert_host(&Host {
                id: "local".into(),
                name: "local".into(),
                kind: HostKind::Local,
                ssh_uri: None,
                rex_enabled: true,
                default_repo_root: None,
            })
            .unwrap();
        store
            .upsert_host(&Host {
                id: "ssh:devbox".into(),
                name: "devbox".into(),
                kind: HostKind::Ssh,
                ssh_uri: Some("ssh://tim@devbox".into()),
                rex_enabled: true,
                default_repo_root: None,
            })
            .unwrap();
        let unit = Unit {
            id: "u1".into(),
            ticket_id: None,
            title: "Test Unit".into(),
            status: UnitStatus::Active,
            default_host_id: "local".into(),
            default_cwd: "/tmp".into(),
            created_at: 1,
            updated_at: 1,
        };
        store.upsert_unit(&unit).unwrap();
        store
            .upsert_session(&Session {
                id: "s1".into(),
                unit_id: "u1".into(),
                host_id: "ssh:devbox".into(),
                title: "Remote".into(),
                harness: HarnessKind::Claude,
                transport: TransportKind::Structured,
                model: "sonnet-4".into(),
                mode: "auto".into(),
                status: SessionStatus::Ready,
                harness_session_id: None,
                rex_block_id: None,
                cwd: "/tmp".into(),
                worktree_path: None,
                created_at: 1,
                updated_at: 1,
            })
            .unwrap();

        store.delete_host("ssh:devbox").unwrap();
        let hosts = store.list_hosts().unwrap();
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].id, "local");
        assert_eq!(store.get_session("s1").unwrap().unwrap().host_id, "local");

        store.delete_host("local").unwrap();
        assert_eq!(store.list_hosts().unwrap().len(), 1);
    }
}
