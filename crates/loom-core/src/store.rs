use crate::layout::GraphPositions;
use crate::models::{
    Host, HostKind, Session, SessionStatus, Ticket, TicketProvider, Unit, UnitLink, UnitLinkKind,
    UnitStatus,
};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;
use std::sync::{Arc, Mutex};

pub const SCHEMA_VERSION: i64 = 5;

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

const TICKETS_SQL: &str = r#"
CREATE TABLE tickets (
    id TEXT PRIMARY KEY,
    provider TEXT NOT NULL,
    external_id TEXT,
    external_key TEXT NOT NULL,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL,
    project TEXT,
    priority TEXT,
    assignee TEXT,
    labels TEXT NOT NULL DEFAULT '[]',
    url TEXT,
    updated_at INTEGER NOT NULL
);
"#;

const UNITS_SQL: &str = r#"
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

const SESSIONS_SQL: &str = r#"
CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    unit_id TEXT NOT NULL REFERENCES units(id) ON DELETE CASCADE,
    host_id TEXT NOT NULL REFERENCES hosts(id),
    title TEXT NOT NULL,
    status TEXT NOT NULL,
    rex_session_id TEXT,
    rex_block_id TEXT,
    cwd TEXT NOT NULL,
    worktree_path TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX idx_sessions_unit ON sessions(unit_id);
"#;

const GRAPH_POSITIONS_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS graph_positions (
    kind TEXT NOT NULL,
    node_id TEXT NOT NULL,
    x REAL NOT NULL,
    y REAL NOT NULL,
    PRIMARY KEY (kind, node_id)
);
"#;

const SESSION_COLS: &str = "id, unit_id, host_id, title, status, rex_session_id, rex_block_id, cwd, worktree_path, created_at, updated_at";
const UNIT_COLS: &str =
    "id, title, ticket_id, default_host_id, default_cwd, status, created_at, updated_at";
const TICKET_COLS: &str =
    "id, provider, external_id, external_key, title, description, status, project, priority, assignee, labels, url, updated_at";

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
                INSERT INTO tickets (id, provider, external_id, external_key, title, description, status, project, priority, assignee, labels, url, updated_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                ON CONFLICT(id) DO UPDATE SET
                    provider = excluded.provider,
                    external_id = excluded.external_id,
                    external_key = excluded.external_key,
                    title = excluded.title,
                    description = CASE WHEN excluded.description != '' THEN excluded.description ELSE tickets.description END,
                    status = excluded.status,
                    project = excluded.project,
                    priority = excluded.priority,
                    assignee = excluded.assignee,
                    labels = excluded.labels,
                    url = excluded.url,
                    updated_at = excluded.updated_at
                "#,
            )?;
            for t in tickets {
                let labels_json = serde_json::to_string(&t.labels).unwrap_or_else(|_| "[]".into());
                stmt.execute(params![
                    t.id,
                    t.provider.as_str(),
                    t.external_id,
                    t.external_key,
                    t.title,
                    t.description,
                    t.status,
                    t.project,
                    t.priority,
                    t.assignee,
                    labels_json,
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
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
            ON CONFLICT(id) DO UPDATE SET
                unit_id = excluded.unit_id,
                host_id = excluded.host_id,
                title = excluded.title,
                status = excluded.status,
                rex_session_id = excluded.rex_session_id,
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
                s.status.as_str(),
                s.rex_session_id,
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
        conn.execute(
            "DELETE FROM graph_positions WHERE kind = 'session' AND node_id = ?1",
            params![session_id],
        )?;
        Ok(())
    }

    // ---- graph positions ----

    pub fn load_graph_positions(&self) -> Result<GraphPositions> {
        let conn = self.conn.lock().expect("sqlite lock");
        let mut stmt = conn.prepare("SELECT kind, node_id, x, y FROM graph_positions")?;
        let mut out = GraphPositions::default();
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, f64>(2)? as f32,
                r.get::<_, f64>(3)? as f32,
            ))
        })?;
        for row in rows {
            let (kind, node_id, x, y) = row?;
            match kind.as_str() {
                "unit" => {
                    out.hubs.insert(node_id, [x, y]);
                }
                "session" => {
                    out.satellites.insert(node_id, [x, y]);
                }
                _ => {}
            }
        }
        Ok(out)
    }

    pub fn set_hub_position(&self, unit_id: &str, pos: [f32; 2]) -> Result<()> {
        self.upsert_graph_position("unit", unit_id, pos)
    }

    pub fn set_satellite_offset(&self, session_id: &str, offset: [f32; 2]) -> Result<()> {
        self.upsert_graph_position("session", session_id, offset)
    }

    fn upsert_graph_position(&self, kind: &str, node_id: &str, pos: [f32; 2]) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            r#"
            INSERT INTO graph_positions (kind, node_id, x, y)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(kind, node_id) DO UPDATE SET
                x = excluded.x,
                y = excluded.y
            "#,
            params![kind, node_id, pos[0] as f64, pos[1] as f64],
        )?;
        Ok(())
    }

    pub fn clear_graph_positions(&self) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute("DELETE FROM graph_positions", [])?;
        Ok(())
    }
}

fn map_ticket(r: &rusqlite::Row<'_>) -> rusqlite::Result<Ticket> {
    let labels_raw: String = r.get(10)?;
    let labels: Vec<String> = serde_json::from_str(&labels_raw).unwrap_or_default();
    Ok(Ticket {
        id: r.get(0)?,
        provider: TicketProvider::from_str(&r.get::<_, String>(1)?),
        external_id: r.get(2)?,
        external_key: r.get(3)?,
        title: r.get(4)?,
        description: r.get(5)?,
        status: r.get(6)?,
        project: r.get(7)?,
        priority: r.get(8)?,
        assignee: r.get(9)?,
        labels,
        url: r.get(11)?,
        updated_at: r.get(12)?,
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
        status: SessionStatus::from_str(&r.get::<_, String>(4)?),
        rex_session_id: r.get(5)?,
        rex_block_id: r.get(6)?,
        cwd: r.get(7)?,
        worktree_path: r.get(8)?,
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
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

fn table_has_column(conn: &Connection, table: &str, col: &str) -> Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let cols = stmt.query_map([], |r| r.get::<_, String>(1))?;
    for c in cols {
        if c? == col {
            return Ok(true);
        }
    }
    Ok(false)
}

fn migrate(conn: &mut Connection) -> Result<()> {
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > SCHEMA_VERSION {
        bail!("database schema v{version} is newer than this build supports (v{SCHEMA_VERSION})");
    }
    if version == 0 {
        let tx = conn.transaction()?;
        tx.execute_batch(HOSTS_SQL)?;
        tx.execute_batch(TICKETS_SQL)?;
        tx.execute_batch(UNITS_SQL)?;
        tx.execute_batch(SESSIONS_SQL)?;
        tx.execute_batch(GRAPH_POSITIONS_SQL)?;
        tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
        tx.commit()?;
    } else if version == 1 {
        let has_rex_sid = table_has_column(conn, "sessions", "rex_session_id")?;
        let rex_sid_expr = if has_rex_sid { "rex_session_id" } else { "NULL" };
        let tx = conn.transaction()?;
        tx.execute_batch("DROP TABLE IF EXISTS messages;")?;
        tx.execute_batch(
            r#"
            CREATE TABLE sessions_v2 (
                id TEXT PRIMARY KEY,
                unit_id TEXT NOT NULL REFERENCES units(id) ON DELETE CASCADE,
                host_id TEXT NOT NULL REFERENCES hosts(id),
                title TEXT NOT NULL,
                status TEXT NOT NULL,
                rex_session_id TEXT,
                rex_block_id TEXT,
                cwd TEXT NOT NULL,
                worktree_path TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            "#,
        )?;
        tx.execute_batch(&format!(
            "INSERT INTO sessions_v2 ({SESSION_COLS})
             SELECT id, unit_id, host_id, title, status, {rex_sid_expr}, rex_block_id, cwd, worktree_path, created_at, updated_at
             FROM sessions;"
        ))?;
        tx.execute_batch(
            r#"
            DROP TABLE sessions;
            ALTER TABLE sessions_v2 RENAME TO sessions;
            CREATE INDEX idx_sessions_unit ON sessions(unit_id);
            "#,
        )?;
        tx.execute_batch("PRAGMA user_version = 2;")?;
        tx.commit()?;
    }

    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == 2 {
        let has_project = table_has_column(conn, "tickets", "project")?;
        let has_priority = table_has_column(conn, "tickets", "priority")?;
        let has_assignee = table_has_column(conn, "tickets", "assignee")?;
        let tx = conn.transaction()?;
        if !has_project {
            tx.execute_batch("ALTER TABLE tickets ADD COLUMN project TEXT;")?;
        }
        if !has_priority {
            tx.execute_batch("ALTER TABLE tickets ADD COLUMN priority TEXT;")?;
        }
        if !has_assignee {
            tx.execute_batch("ALTER TABLE tickets ADD COLUMN assignee TEXT;")?;
        }
        tx.execute_batch("PRAGMA user_version = 3;")?;
        tx.commit()?;
    }

    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == 3 {
        let has_labels = table_has_column(conn, "tickets", "labels")?;
        let tx = conn.transaction()?;
        if !has_labels {
            tx.execute_batch("ALTER TABLE tickets ADD COLUMN labels TEXT NOT NULL DEFAULT '[]';")?;
        }
        tx.execute_batch("PRAGMA user_version = 4;")?;
        tx.commit()?;
    }

    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == 4 {
        let tx = conn.transaction()?;
        tx.execute_batch(GRAPH_POSITIONS_SQL)?;
        tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
        tx.commit()?;
    }
    Ok(())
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
            project: None,
            priority: None,
            assignee: None,
            labels: Vec::new(),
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
            status: SessionStatus::Ready,
            rex_session_id: None,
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
    fn deleting_unit_cascades_sessions_and_links() {
        let store = store_with_host();
        store.upsert_unit(&unit("a", None)).unwrap();
        store.upsert_unit(&unit("b", None)).unwrap();
        store.upsert_session(&session("s1", "a")).unwrap();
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
                status: SessionStatus::Ready,
                rex_session_id: None,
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

    #[test]
    fn migrates_legacy_v1_without_rex_session_id() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(HOSTS_SQL).unwrap();
        conn.execute_batch(TICKETS_SQL).unwrap();
        conn.execute_batch(UNITS_SQL).unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE sessions (
                id TEXT PRIMARY KEY,
                unit_id TEXT NOT NULL REFERENCES units(id) ON DELETE CASCADE,
                host_id TEXT NOT NULL REFERENCES hosts(id),
                title TEXT NOT NULL,
                harness TEXT NOT NULL,
                model TEXT NOT NULL,
                mode TEXT NOT NULL,
                transport TEXT NOT NULL,
                status TEXT NOT NULL,
                harness_session_id TEXT,
                rex_block_id TEXT,
                cwd TEXT NOT NULL,
                worktree_path TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE TABLE messages (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                body TEXT NOT NULL
            );
            INSERT INTO hosts VALUES ('local', 'Local', 'local', NULL, 1, '/tmp');
            INSERT INTO units VALUES ('u1', 'Unit', NULL, 'local', '/tmp', 'active', 1, 1);
            INSERT INTO sessions VALUES ('s1', 'u1', 'local', 'Old', 'claude', 'sonnet', 'default', 'structured', 'ready', NULL, NULL, '/tmp', NULL, 1, 2);
            INSERT INTO messages VALUES ('m1', 's1', 'hello');
            PRAGMA user_version = 1;
            "#,
        )
        .unwrap();

        let store = SqliteStore::from_connection(conn).unwrap();
        let s = store.get_session("s1").unwrap().unwrap();
        assert_eq!(s.title, "Old");
        assert_eq!(s.rex_session_id, None);
        // Inserting a new session with rex_session_id now succeeds.
        store
            .upsert_session(&Session {
                rex_session_id: Some("rex-1".into()),
                ..session("s2", "u1")
            })
            .unwrap();
        assert_eq!(
            store.get_session("s2").unwrap().unwrap().rex_session_id.as_deref(),
            Some("rex-1")
        );
    }

    #[test]
    fn migrates_v1_with_rex_session_id_preserving_it() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(HOSTS_SQL).unwrap();
        conn.execute_batch(TICKETS_SQL).unwrap();
        conn.execute_batch(UNITS_SQL).unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE sessions (
                id TEXT PRIMARY KEY,
                unit_id TEXT NOT NULL REFERENCES units(id) ON DELETE CASCADE,
                host_id TEXT NOT NULL REFERENCES hosts(id),
                title TEXT NOT NULL,
                harness TEXT NOT NULL,
                model TEXT NOT NULL,
                mode TEXT NOT NULL,
                status TEXT NOT NULL,
                harness_session_id TEXT,
                rex_session_id TEXT,
                rex_block_id TEXT,
                cwd TEXT NOT NULL,
                worktree_path TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            INSERT INTO hosts VALUES ('local', 'Local', 'local', NULL, 1, '/tmp');
            INSERT INTO units VALUES ('u1', 'Unit', NULL, 'local', '/tmp', 'active', 1, 1);
            INSERT INTO sessions VALUES ('s1', 'u1', 'local', 'Existing', 'claude', 'sonnet', 'default', 'working', 'h1', 'rex-s1', 'rex-b1', '/tmp', NULL, 1, 2);
            PRAGMA user_version = 1;
            "#,
        )
        .unwrap();

        let store = SqliteStore::from_connection(conn).unwrap();
        let s = store.get_session("s1").unwrap().unwrap();
        assert_eq!(s.rex_session_id.as_deref(), Some("rex-s1"));
        assert_eq!(s.rex_block_id.as_deref(), Some("rex-b1"));
    }

    #[test]
    fn graph_positions_round_trip_and_clear() {
        let store = store_with_host();
        store.upsert_unit(&unit("u1", None)).unwrap();
        store.upsert_session(&session("s1", "u1")).unwrap();

        assert!(store.load_graph_positions().unwrap().is_empty());

        store.set_hub_position("u1", [123.5, -45.25]).unwrap();
        store.set_satellite_offset("s1", [80.0, 90.0]).unwrap();
        let loaded = store.load_graph_positions().unwrap();
        assert_eq!(loaded.hubs.get("u1"), Some(&[123.5, -45.25]));
        assert_eq!(loaded.satellites.get("s1"), Some(&[80.0, 90.0]));

        // Updating overwrites cleanly.
        store.set_hub_position("u1", [200.0, 300.0]).unwrap();
        assert_eq!(
            store.load_graph_positions().unwrap().hubs.get("u1"),
            Some(&[200.0, 300.0])
        );

        // Deleting a session cleans up its saved satellite offset.
        store.delete_session("s1").unwrap();
        let after_del = store.load_graph_positions().unwrap();
        assert!(after_del.satellites.is_empty());
        assert_eq!(after_del.hubs.get("u1"), Some(&[200.0, 300.0]));

        store.clear_graph_positions().unwrap();
        assert!(store.load_graph_positions().unwrap().is_empty());
    }

    #[test]
    fn migrates_v4_to_v5_adds_graph_positions() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(HOSTS_SQL).unwrap();
        conn.execute_batch(TICKETS_SQL).unwrap();
        conn.execute_batch(UNITS_SQL).unwrap();
        conn.execute_batch(SESSIONS_SQL).unwrap();
        conn.execute_batch("PRAGMA user_version = 4;").unwrap();

        let store = SqliteStore::from_connection(conn).unwrap();
        store.set_hub_position("u1", [10.0, 20.0]).unwrap();
        assert_eq!(
            store.load_graph_positions().unwrap().hubs.get("u1"),
            Some(&[10.0, 20.0])
        );
    }
}
