use crate::agent::AgentSession;
use crate::history::HistoryAgent;
use crate::layout::GraphPositions;
use crate::models::{
    DEFAULT_PROFILE_ID, Host, HostKind, Profile, Question, QuestionAnswer, QuestionOption,
    QuestionStatus, RemoteDevice, Session, SessionStatus, Ticket, Workstream, WorkstreamLink,
    WorkstreamLinkKind, WorkstreamStatus,
};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;
use std::sync::{Arc, Mutex};

pub const SCHEMA_VERSION: i64 = 14;

const PROFILES_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS profiles (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
"#;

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
    updated_at INTEGER NOT NULL,
    profile_id TEXT NOT NULL DEFAULT 'default'
);
CREATE INDEX IF NOT EXISTS idx_tickets_profile ON tickets(profile_id);
"#;

const WORKSTREAMS_SQL: &str = r#"
CREATE TABLE workstreams (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    ticket_id TEXT UNIQUE REFERENCES tickets(id) ON DELETE SET NULL,
    default_host_id TEXT NOT NULL REFERENCES hosts(id),
    default_cwd TEXT NOT NULL,
    status TEXT NOT NULL,
    muted INTEGER NOT NULL DEFAULT 0,
    details TEXT NOT NULL DEFAULT '',
    profile_id TEXT NOT NULL DEFAULT 'default',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_workstreams_profile ON workstreams(profile_id);

CREATE TABLE workstream_links (
    from_workstream_id TEXT NOT NULL REFERENCES workstreams(id) ON DELETE CASCADE,
    to_workstream_id TEXT NOT NULL REFERENCES workstreams(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    PRIMARY KEY (from_workstream_id, to_workstream_id),
    CHECK (from_workstream_id != to_workstream_id)
);
"#;

const SESSIONS_SQL: &str = r#"
CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    workstream_id TEXT NOT NULL REFERENCES workstreams(id) ON DELETE CASCADE,
    host_id TEXT NOT NULL REFERENCES hosts(id),
    title TEXT NOT NULL,
    status TEXT NOT NULL,
    rex_session_id TEXT,
    rex_block_id TEXT,
    cwd TEXT NOT NULL,
    worktree_path TEXT,
    archived_at INTEGER,
    muted INTEGER NOT NULL DEFAULT 0,
    agent TEXT,
    agent_session_id TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX idx_sessions_workstream ON sessions(workstream_id);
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

const QUESTIONS_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS questions (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    workstream_id TEXT NOT NULL REFERENCES workstreams(id) ON DELETE CASCADE,
    prompt TEXT NOT NULL,
    context TEXT NOT NULL DEFAULT '',
    options TEXT NOT NULL DEFAULT '[]',
    multi_select INTEGER NOT NULL DEFAULT 0,
    allow_custom INTEGER NOT NULL DEFAULT 1,
    status TEXT NOT NULL,
    answer TEXT,
    created_at INTEGER NOT NULL,
    answered_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_questions_status ON questions(status, created_at);
CREATE INDEX IF NOT EXISTS idx_questions_session ON questions(session_id);
"#;

const REMOTE_DEVICE_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS remote_device (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    last_seen_at INTEGER,
    last_ip TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
"#;

const SERVER_META_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS server_meta (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    server_id TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
"#;

const REMOTE_DEVICE_COLS: &str = "id, name, token_hash, last_seen_at, last_ip, created_at, updated_at";

const QUESTION_COLS: &str = "id, session_id, workstream_id, prompt, context, options, multi_select, allow_custom, status, answer, created_at, answered_at";

const SESSION_COLS: &str = "id, workstream_id, host_id, title, status, rex_session_id, rex_block_id, cwd, worktree_path, created_at, updated_at, archived_at";
/// What `get`/`list` read: the upserted columns plus `muted` and the agent
/// session, which only their own setters write.
const SESSION_READ_COLS: &str = "id, workstream_id, host_id, title, status, rex_session_id, rex_block_id, cwd, worktree_path, created_at, updated_at, archived_at, muted, agent, agent_session_id";
const WORKSTREAM_COLS: &str =
    "id, title, ticket_id, default_host_id, default_cwd, status, created_at, updated_at, muted, details, profile_id";
const TICKET_COLS: &str =
    "id, provider, external_id, external_key, title, description, status, project, priority, assignee, labels, url, updated_at, profile_id";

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

    /// Returns this Loom server's stable, persisted UUID.
    pub fn server_id(&self) -> Result<String> {
        let conn = self.conn.lock().expect("sqlite lock");
        if let Some(id) = conn
            .query_row("SELECT server_id FROM server_meta WHERE id = 1", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
        {
            return Ok(id);
        }
        let id = uuid::Uuid::new_v4().to_string();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        conn.execute(
            "INSERT OR IGNORE INTO server_meta (id, server_id, created_at) VALUES (1, ?1, ?2)",
            params![id, now],
        )?;
        let stored: String = conn.query_row(
            "SELECT server_id FROM server_meta WHERE id = 1",
            [],
            |r| r.get(0),
        )?;
        Ok(stored)
    }

    // ---- profiles ----

    pub fn list_profiles(&self) -> Result<Vec<Profile>> {
        let conn = self.conn.lock().expect("sqlite lock");
        let mut stmt = conn.prepare(
            "SELECT id, name, created_at, updated_at FROM profiles ORDER BY CASE WHEN id = 'default' THEN 0 ELSE 1 END, created_at ASC, name ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Profile {
                id: r.get(0)?,
                name: r.get(1)?,
                created_at: r.get(2)?,
                updated_at: r.get(3)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
    }

    pub fn get_profile(&self, id: &str) -> Result<Option<Profile>> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.query_row(
            "SELECT id, name, created_at, updated_at FROM profiles WHERE id = ?1",
            params![id],
            |r| {
                Ok(Profile {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    created_at: r.get(2)?,
                    updated_at: r.get(3)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn upsert_profile(&self, profile: &Profile) -> Result<()> {
        let name = profile.name.trim();
        if name.is_empty() {
            bail!("profile name cannot be empty");
        }
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            r#"
            INSERT INTO profiles (id, name, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                updated_at = excluded.updated_at
            "#,
            params![profile.id, name, profile.created_at, profile.updated_at],
        )?;
        Ok(())
    }

    pub fn rename_profile(&self, id: &str, name: &str, updated_at: i64) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            bail!("profile name cannot be empty");
        }
        let conn = self.conn.lock().expect("sqlite lock");
        let changed = conn.execute(
            "UPDATE profiles SET name = ?1, updated_at = ?2 WHERE id = ?3",
            params![name, updated_at, id],
        )?;
        if changed == 0 {
            bail!("profile not found: {id}");
        }
        Ok(())
    }

    /// Deletes a non-default profile, moving its workstreams and tickets to
    /// the default profile so no work is lost.
    pub fn delete_profile(&self, id: &str) -> Result<()> {
        if id == DEFAULT_PROFILE_ID {
            bail!("the default profile cannot be deleted");
        }
        let mut conn = self.conn.lock().expect("sqlite lock");
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE workstreams SET profile_id = ?1 WHERE profile_id = ?2",
            params![DEFAULT_PROFILE_ID, id],
        )?;
        tx.execute(
            "UPDATE tickets SET profile_id = ?1 WHERE profile_id = ?2",
            params![DEFAULT_PROFILE_ID, id],
        )?;
        let deleted = tx.execute("DELETE FROM profiles WHERE id = ?1", params![id])?;
        if deleted == 0 {
            bail!("profile not found: {id}");
        }
        tx.commit()?;
        Ok(())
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
                INSERT INTO tickets (id, provider, external_id, external_key, title, description, status, project, priority, assignee, labels, url, updated_at, profile_id)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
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
                    updated_at = excluded.updated_at,
                    profile_id = excluded.profile_id
                "#,
            )?;
            for t in tickets {
                let labels_json = serde_json::to_string(&t.labels).unwrap_or_else(|_| "[]".into());
                let profile_id = if t.profile_id.is_empty() {
                    DEFAULT_PROFILE_ID
                } else {
                    t.profile_id.as_str()
                };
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
                    profile_id,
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

    // ---- workstreams ----

    pub fn upsert_workstream(&self, u: &Workstream) -> Result<()> {
        let profile_id = if u.profile_id.is_empty() {
            DEFAULT_PROFILE_ID
        } else {
            u.profile_id.as_str()
        };
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            r#"
            INSERT INTO workstreams (id, title, ticket_id, default_host_id, default_cwd, status, created_at, updated_at, details, profile_id)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
            ON CONFLICT(id) DO UPDATE SET
                title = excluded.title,
                details = excluded.details,
                ticket_id = excluded.ticket_id,
                default_host_id = excluded.default_host_id,
                default_cwd = excluded.default_cwd,
                status = excluded.status,
                updated_at = excluded.updated_at,
                profile_id = excluded.profile_id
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
                u.details,
                profile_id,
            ],
        )
        .map_err(|e| unique_ticket_err(e, u.ticket_id.as_deref()))?;
        Ok(())
    }

    pub fn get_workstream(&self, id: &str) -> Result<Option<Workstream>> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.query_row(
            &format!("SELECT {WORKSTREAM_COLS} FROM workstreams WHERE id = ?1"),
            params![id],
            map_workstream,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn workstream_for_ticket(&self, ticket_id: &str) -> Result<Option<Workstream>> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.query_row(
            &format!("SELECT {WORKSTREAM_COLS} FROM workstreams WHERE ticket_id = ?1"),
            params![ticket_id],
            map_workstream,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn list_workstreams(&self, include_archived: bool) -> Result<Vec<Workstream>> {
        let conn = self.conn.lock().expect("sqlite lock");
        let sql = if include_archived {
            format!("SELECT {WORKSTREAM_COLS} FROM workstreams ORDER BY updated_at DESC")
        } else {
            format!("SELECT {WORKSTREAM_COLS} FROM workstreams WHERE status = 'active' ORDER BY updated_at DESC")
        };
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], map_workstream)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
    }

    /// Attaches (`Some`) or detaches (`None`) a ticket. Fails if the ticket
    /// already belongs to another workstream.
    pub fn set_workstream_ticket(&self, workstream_id: &str, ticket_id: Option<&str>, now: i64) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            "UPDATE workstreams SET ticket_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![ticket_id, now, workstream_id],
        )
        .map_err(|e| unique_ticket_err(e, ticket_id))?;
        Ok(())
    }

    pub fn set_workstream_status(&self, workstream_id: &str, status: WorkstreamStatus, now: i64) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            "UPDATE workstreams SET status = ?1, updated_at = ?2 WHERE id = ?3",
            params![status.as_str(), now, workstream_id],
        )?;
        Ok(())
    }

    /// Turns desktop notifications off (`true`) or on for a whole workstream.
    /// Upserts never touch `muted`.
    pub fn set_workstream_muted(&self, workstream_id: &str, muted: bool) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            "UPDATE workstreams SET muted = ?1 WHERE id = ?2",
            params![muted as i64, workstream_id],
        )?;
        Ok(())
    }

    pub fn set_workstream_profile(&self, workstream_id: &str, profile_id: &str, now: i64) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            "UPDATE workstreams SET profile_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![profile_id, now, workstream_id],
        )?;
        Ok(())
    }

    /// Deletes a workstream with its sessions, links and graph positions.
    /// Worktrees on disk are left alone.
    pub fn delete_workstream(&self, workstream_id: &str) -> Result<()> {
        let mut conn = self.conn.lock().expect("sqlite lock");
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM graph_positions WHERE kind = 'session' AND node_id IN (SELECT id FROM sessions WHERE workstream_id = ?1)",
            params![workstream_id],
        )?;
        tx.execute(
            "DELETE FROM graph_positions WHERE kind = 'unit' AND node_id = ?1",
            params![workstream_id],
        )?;
        tx.execute("DELETE FROM workstreams WHERE id = ?1", params![workstream_id])?;
        tx.commit()?;
        Ok(())
    }

    // ---- workstream links ----

    /// Adds or updates the link between two workstreams. Any existing link in the
    /// opposite direction is replaced so a pair has at most one link.
    pub fn upsert_workstream_link(&self, link: &WorkstreamLink) -> Result<()> {
        if link.from_workstream_id == link.to_workstream_id {
            bail!("a workstream cannot be linked to itself");
        }
        let mut conn = self.conn.lock().expect("sqlite lock");
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM workstream_links WHERE from_workstream_id = ?1 AND to_workstream_id = ?2",
            params![link.to_workstream_id, link.from_workstream_id],
        )?;
        tx.execute(
            r#"
            INSERT INTO workstream_links (from_workstream_id, to_workstream_id, kind)
            VALUES (?1, ?2, ?3)
            ON CONFLICT(from_workstream_id, to_workstream_id) DO UPDATE SET kind = excluded.kind
            "#,
            params![link.from_workstream_id, link.to_workstream_id, link.kind.as_str()],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn remove_workstream_link(&self, from_workstream_id: &str, to_workstream_id: &str) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            "DELETE FROM workstream_links WHERE from_workstream_id = ?1 AND to_workstream_id = ?2",
            params![from_workstream_id, to_workstream_id],
        )?;
        Ok(())
    }

    pub fn list_workstream_links(&self) -> Result<Vec<WorkstreamLink>> {
        let conn = self.conn.lock().expect("sqlite lock");
        let mut stmt = conn.prepare("SELECT from_workstream_id, to_workstream_id, kind FROM workstream_links")?;
        let rows = stmt.query_map([], |r| {
            Ok(WorkstreamLink {
                from_workstream_id: r.get(0)?,
                to_workstream_id: r.get(1)?,
                kind: WorkstreamLinkKind::from_str(&r.get::<_, String>(2)?),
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
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
            ON CONFLICT(id) DO UPDATE SET
                workstream_id = excluded.workstream_id,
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
                s.workstream_id,
                s.host_id,
                s.title,
                s.status.as_str(),
                s.rex_session_id,
                s.rex_block_id,
                s.cwd,
                s.worktree_path,
                s.created_at,
                s.updated_at,
                s.archived_at,
            ],
        )?;
        Ok(())
    }

    pub fn get_session(&self, id: &str) -> Result<Option<Session>> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.query_row(
            &format!("SELECT {SESSION_READ_COLS} FROM sessions WHERE id = ?1"),
            params![id],
            map_session,
        )
        .optional()
        .map_err(Into::into)
    }

    /// Lists sessions in one workstream (oldest first), or all sessions (most
    /// recently updated first).
    pub fn list_sessions(&self, workstream_id: Option<&str>) -> Result<Vec<Session>> {
        let conn = self.conn.lock().expect("sqlite lock");
        if let Some(uid) = workstream_id {
            let mut stmt = conn.prepare(&format!(
                "SELECT {SESSION_READ_COLS} FROM sessions WHERE workstream_id = ?1 ORDER BY created_at ASC"
            ))?;
            let rows = stmt.query_map(params![uid], map_session)?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
        } else {
            let mut stmt = conn.prepare(&format!(
                "SELECT {SESSION_READ_COLS} FROM sessions ORDER BY updated_at DESC"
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

    /// Archives (hides) or restores a session. Upserts never touch
    /// `archived_at`, so status updates can't silently un-archive a session.
    pub fn set_session_archived(&self, session_id: &str, archived_at: Option<i64>) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            "UPDATE sessions SET archived_at = ?1 WHERE id = ?2",
            params![archived_at, session_id],
        )?;
        Ok(())
    }

    /// Records (or clears) the coding-agent session that runs in a session.
    /// Upserts never touch it, so status updates can't erase it.
    pub fn set_session_agent(&self, session_id: &str, agent: Option<&AgentSession>) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            "UPDATE sessions SET agent = ?1, agent_session_id = ?2 WHERE id = ?3",
            params![agent.map(|a| a.agent.as_str()), agent.map(|a| a.id.as_str()), session_id],
        )?;
        Ok(())
    }

    /// Turns desktop notifications off (`true`) or on for one session.
    /// Upserts never touch `muted`.
    pub fn set_session_muted(&self, session_id: &str, muted: bool) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            "UPDATE sessions SET muted = ?1 WHERE id = ?2",
            params![muted as i64, session_id],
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

    // ---- questions ----

    pub fn insert_question(&self, q: &Question) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        let options_json = serde_json::to_string(&q.options)?;
        let answer_json = q.answer.as_ref().map(serde_json::to_string).transpose()?;
        conn.execute(
            r#"
            INSERT INTO questions (
                id, session_id, workstream_id, prompt, context, options,
                multi_select, allow_custom, status, answer, created_at, answered_at
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
            "#,
            params![
                q.id,
                q.session_id,
                q.workstream_id,
                q.prompt,
                q.context,
                options_json,
                q.multi_select as i32,
                q.allow_custom as i32,
                q.status.as_str(),
                answer_json,
                q.created_at,
                q.answered_at,
            ],
        )?;
        Ok(())
    }

    pub fn get_question(&self, id: &str) -> Result<Option<Question>> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.query_row(
            &format!("SELECT {QUESTION_COLS} FROM questions WHERE id = ?1"),
            params![id],
            map_question,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn list_questions(
        &self,
        status: Option<QuestionStatus>,
        session_id: Option<&str>,
    ) -> Result<Vec<Question>> {
        let conn = self.conn.lock().expect("sqlite lock");
        match (status, session_id) {
            (Some(st), Some(sid)) => {
                let mut stmt = conn.prepare(&format!(
                    "SELECT {QUESTION_COLS} FROM questions WHERE status = ?1 AND session_id = ?2 ORDER BY created_at ASC, id ASC"
                ))?;
                let rows = stmt.query_map(params![st.as_str(), sid], map_question)?;
                rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
            }
            (Some(st), None) => {
                let mut stmt = conn.prepare(&format!(
                    "SELECT {QUESTION_COLS} FROM questions WHERE status = ?1 ORDER BY created_at ASC, id ASC"
                ))?;
                let rows = stmt.query_map(params![st.as_str()], map_question)?;
                rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
            }
            (None, Some(sid)) => {
                let mut stmt = conn.prepare(&format!(
                    "SELECT {QUESTION_COLS} FROM questions WHERE session_id = ?1 ORDER BY created_at ASC, id ASC"
                ))?;
                let rows = stmt.query_map(params![sid], map_question)?;
                rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
            }
            (None, None) => {
                let mut stmt = conn.prepare(&format!(
                    "SELECT {QUESTION_COLS} FROM questions ORDER BY created_at ASC, id ASC"
                ))?;
                let rows = stmt.query_map([], map_question)?;
                rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
            }
        }
    }

    /// Resolves a `pending` question with `status` and optional `answer`.
    /// Returns `true` when the row was still pending and updated.
    pub fn resolve_question(
        &self,
        id: &str,
        status: QuestionStatus,
        answer: Option<&QuestionAnswer>,
        answered_at: i64,
    ) -> Result<bool> {
        let conn = self.conn.lock().expect("sqlite lock");
        let answer_json = answer.map(serde_json::to_string).transpose()?;
        let updated = conn.execute(
            r#"
            UPDATE questions
            SET status = ?1, answer = ?2, answered_at = ?3
            WHERE id = ?4 AND status = 'pending'
            "#,
            params![status.as_str(), answer_json, answered_at, id],
        )?;
        Ok(updated > 0)
    }

    /// Marks all pending questions for `session_id` as expired.
    pub fn expire_pending_questions_for_session(&self, session_id: &str, now: i64) -> Result<usize> {
        let conn = self.conn.lock().expect("sqlite lock");
        let updated = conn.execute(
            "UPDATE questions SET status = 'expired', answered_at = ?1 WHERE session_id = ?2 AND status = 'pending'",
            params![now, session_id],
        )?;
        Ok(updated)
    }

    /// Marks all pending questions across all sessions as expired (e.g. after a restart).
    pub fn expire_all_pending_questions(&self, now: i64) -> Result<usize> {
        let conn = self.conn.lock().expect("sqlite lock");
        let updated = conn.execute(
            "UPDATE questions SET status = 'expired', answered_at = ?1 WHERE status = 'pending'",
            params![now],
        )?;
        Ok(updated)
    }

    // ---- remote devices ----

    pub fn insert_remote_device(&self, d: &RemoteDevice) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            &format!("INSERT INTO remote_device ({REMOTE_DEVICE_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"),
            params![d.id, d.name, d.token_hash, d.last_seen_at, d.last_ip, d.created_at, d.updated_at],
        )?;
        Ok(())
    }

    pub fn list_remote_devices(&self) -> Result<Vec<RemoteDevice>> {
        let conn = self.conn.lock().expect("sqlite lock");
        let mut stmt = conn.prepare(&format!(
            "SELECT {REMOTE_DEVICE_COLS} FROM remote_device ORDER BY created_at ASC, id ASC"
        ))?;
        let rows = stmt.query_map([], map_remote_device)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
    }

    pub fn remote_device_by_token_hash(&self, token_hash: &str) -> Result<Option<RemoteDevice>> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.query_row(
            &format!("SELECT {REMOTE_DEVICE_COLS} FROM remote_device WHERE token_hash = ?1"),
            params![token_hash],
            map_remote_device,
        )
        .optional()
        .map_err(Into::into)
    }

    /// Records that the device just connected from `ip`.
    pub fn touch_remote_device(&self, id: &str, ip: Option<&str>, now: i64) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            "UPDATE remote_device SET last_seen_at = ?1, last_ip = ?2, updated_at = ?1 WHERE id = ?3",
            params![now, ip, id],
        )?;
        Ok(())
    }

    /// Returns `true` when a device was removed.
    pub fn delete_remote_device(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().expect("sqlite lock");
        Ok(conn.execute("DELETE FROM remote_device WHERE id = ?1", params![id])? > 0)
    }
}

fn map_remote_device(r: &rusqlite::Row<'_>) -> rusqlite::Result<RemoteDevice> {
    Ok(RemoteDevice {
        id: r.get(0)?,
        name: r.get(1)?,
        token_hash: r.get(2)?,
        last_seen_at: r.get(3)?,
        last_ip: r.get(4)?,
        created_at: r.get(5)?,
        updated_at: r.get(6)?,
    })
}

fn map_question(r: &rusqlite::Row<'_>) -> rusqlite::Result<Question> {
    let options_raw: String = r.get(5)?;
    let options: Vec<QuestionOption> = serde_json::from_str(&options_raw).unwrap_or_default();
    let answer_raw: Option<String> = r.get(9)?;
    let answer: Option<QuestionAnswer> = answer_raw
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());
    Ok(Question {
        id: r.get(0)?,
        session_id: r.get(1)?,
        workstream_id: r.get(2)?,
        prompt: r.get(3)?,
        context: r.get(4)?,
        options,
        multi_select: r.get::<_, i64>(6)? != 0,
        allow_custom: r.get::<_, i64>(7)? != 0,
        status: QuestionStatus::from_str(&r.get::<_, String>(8)?),
        answer,
        created_at: r.get(10)?,
        answered_at: r.get(11)?,
    })
}

fn map_ticket(r: &rusqlite::Row<'_>) -> rusqlite::Result<Ticket> {
    let labels_raw: String = r.get(10)?;
    let labels: Vec<String> = serde_json::from_str(&labels_raw).unwrap_or_default();
    Ok(Ticket {
        id: r.get(0)?,
        provider: r.get(1)?,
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
        profile_id: r.get(13)?,
    })
}

fn map_workstream(r: &rusqlite::Row<'_>) -> rusqlite::Result<Workstream> {
    Ok(Workstream {
        id: r.get(0)?,
        title: r.get(1)?,
        ticket_id: r.get(2)?,
        default_host_id: r.get(3)?,
        default_cwd: r.get(4)?,
        status: WorkstreamStatus::from_str(&r.get::<_, String>(5)?),
        created_at: r.get(6)?,
        updated_at: r.get(7)?,
        muted: r.get::<_, i64>(8)? != 0,
        details: r.get(9)?,
        profile_id: r.get(10)?,
    })
}

fn map_session(r: &rusqlite::Row<'_>) -> rusqlite::Result<Session> {
    Ok(Session {
        id: r.get(0)?,
        workstream_id: r.get(1)?,
        host_id: r.get(2)?,
        title: r.get(3)?,
        status: SessionStatus::from_str(&r.get::<_, String>(4)?),
        rex_session_id: r.get(5)?,
        rex_block_id: r.get(6)?,
        cwd: r.get(7)?,
        worktree_path: r.get(8)?,
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
        archived_at: r.get(11)?,
        muted: r.get::<_, i64>(12)? != 0,
        agent_session: match (r.get::<_, Option<String>>(13)?, r.get::<_, Option<String>>(14)?) {
            (Some(agent), Some(id)) => HistoryAgent::parse(&agent).map(|agent| AgentSession { agent, id }),
            _ => None,
        },
    })
}

fn unique_ticket_err(e: rusqlite::Error, ticket_id: Option<&str>) -> anyhow::Error {
    match (&e, ticket_id) {
        (rusqlite::Error::SqliteFailure(f, _), Some(tid))
            if f.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            anyhow::anyhow!("ticket {tid} already belongs to another workstream")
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
        tx.execute_batch(PROFILES_SQL)?;
        ensure_default_profile_row(&tx)?;
        tx.execute_batch(HOSTS_SQL)?;
        tx.execute_batch(TICKETS_SQL)?;
        tx.execute_batch(WORKSTREAMS_SQL)?;
        tx.execute_batch(SESSIONS_SQL)?;
        tx.execute_batch(GRAPH_POSITIONS_SQL)?;
        tx.execute_batch(QUESTIONS_SQL)?;
        tx.execute_batch(REMOTE_DEVICE_SQL)?;
        tx.execute_batch(SERVER_META_SQL)?;
        ensure_server_meta_row(&tx)?;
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
            "INSERT INTO sessions_v2 (id, unit_id, host_id, title, status, rex_session_id, rex_block_id, cwd, worktree_path, created_at, updated_at)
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

    // v5: "units" were renamed to "workstreams". RENAME TABLE/COLUMN also
    // rewrites the foreign-key references in `sessions` and `workstream_links`.
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == 4 {
        let tx = conn.transaction()?;
        tx.execute_batch(
            r#"
            ALTER TABLE units RENAME TO workstreams;
            ALTER TABLE unit_links RENAME TO workstream_links;
            ALTER TABLE workstream_links RENAME COLUMN from_unit_id TO from_workstream_id;
            ALTER TABLE workstream_links RENAME COLUMN to_unit_id TO to_workstream_id;
            ALTER TABLE sessions RENAME COLUMN unit_id TO workstream_id;
            DROP INDEX IF EXISTS idx_sessions_unit;
            CREATE INDEX IF NOT EXISTS idx_sessions_workstream ON sessions(workstream_id);
            "#,
        )?;
        tx.execute_batch("PRAGMA user_version = 5;")?;
        tx.commit()?;
    }

    // v6: sessions can be archived (hidden from the rail) without deleting them.
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == 5 {
        let has_archived = table_has_column(conn, "sessions", "archived_at")?;
        let tx = conn.transaction()?;
        if !has_archived {
            tx.execute_batch("ALTER TABLE sessions ADD COLUMN archived_at INTEGER;")?;
        }
        tx.execute_batch("PRAGMA user_version = 6;")?;
        tx.commit()?;
    }

    // v7: custom node positions on the graph view.
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == 6 {
        let tx = conn.transaction()?;
        tx.execute_batch(GRAPH_POSITIONS_SQL)?;
        tx.execute_batch("PRAGMA user_version = 7;")?;
        tx.commit()?;
    }

    // v8: per-session and per-workstream notification mutes.
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == 7 {
        let session_muted = table_has_column(conn, "sessions", "muted")?;
        let workstream_muted = table_has_column(conn, "workstreams", "muted")?;
        let tx = conn.transaction()?;
        if !session_muted {
            tx.execute_batch("ALTER TABLE sessions ADD COLUMN muted INTEGER NOT NULL DEFAULT 0;")?;
        }
        if !workstream_muted {
            tx.execute_batch("ALTER TABLE workstreams ADD COLUMN muted INTEGER NOT NULL DEFAULT 0;")?;
        }
        tx.execute_batch("PRAGMA user_version = 8;")?;
        tx.commit()?;
    }

    // v9: the coding-agent session that ran in each session, for resuming.
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == 8 {
        let has_agent = table_has_column(conn, "sessions", "agent")?;
        let has_agent_sid = table_has_column(conn, "sessions", "agent_session_id")?;
        let tx = conn.transaction()?;
        if !has_agent {
            tx.execute_batch("ALTER TABLE sessions ADD COLUMN agent TEXT;")?;
        }
        if !has_agent_sid {
            tx.execute_batch("ALTER TABLE sessions ADD COLUMN agent_session_id TEXT;")?;
        }
        tx.execute_batch("PRAGMA user_version = 9;")?;
        tx.commit()?;
    }

    // v10: free-form details on workstreams.
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == 9 {
        let has_details = table_has_column(conn, "workstreams", "details")?;
        let tx = conn.transaction()?;
        if !has_details {
            tx.execute_batch("ALTER TABLE workstreams ADD COLUMN details TEXT NOT NULL DEFAULT '';")?;
        }
        tx.execute_batch("PRAGMA user_version = 10;")?;
        tx.commit()?;
    }

    // v11: agent questions queued for the Inbox.
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == 10 {
        let tx = conn.transaction()?;
        tx.execute_batch(QUESTIONS_SQL)?;
        tx.execute_batch("PRAGMA user_version = 11;")?;
        tx.commit()?;
    }

    // v12: devices paired with Remote Control.
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == 11 {
        let tx = conn.transaction()?;
        tx.execute_batch(REMOTE_DEVICE_SQL)?;
        tx.execute_batch("PRAGMA user_version = 12;")?;
        tx.commit()?;
    }

    // v13: stable server identity (`server_meta`).
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == 12 {
        let tx = conn.transaction()?;
        tx.execute_batch(SERVER_META_SQL)?;
        ensure_server_meta_row(&tx)?;
        tx.execute_batch("PRAGMA user_version = 13;")?;
        tx.commit()?;
    }

    // v14: profiles (e.g. Work / Personal) scoping workstreams and tickets.
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == 13 {
        let has_ws_profile = table_has_column(conn, "workstreams", "profile_id")?;
        let has_ticket_profile = table_has_column(conn, "tickets", "profile_id")?;
        let tx = conn.transaction()?;
        tx.execute_batch(PROFILES_SQL)?;
        ensure_default_profile_row(&tx)?;
        if !has_ws_profile {
            tx.execute_batch(
                "ALTER TABLE workstreams ADD COLUMN profile_id TEXT NOT NULL DEFAULT 'default';",
            )?;
        }
        if !has_ticket_profile {
            tx.execute_batch(
                "ALTER TABLE tickets ADD COLUMN profile_id TEXT NOT NULL DEFAULT 'default';",
            )?;
        }
        tx.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_workstreams_profile ON workstreams(profile_id);
             CREATE INDEX IF NOT EXISTS idx_tickets_profile ON tickets(profile_id);",
        )?;
        tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
        tx.commit()?;
    }
    Ok(())
}

fn ensure_default_profile_row(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    tx.execute(
        "INSERT OR IGNORE INTO profiles (id, name, created_at, updated_at) VALUES (?1, 'Default', ?2, ?2)",
        params![DEFAULT_PROFILE_ID, now],
    )?;
    Ok(())
}

fn ensure_server_meta_row(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    let id = uuid::Uuid::new_v4().to_string();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    tx.execute(
        "INSERT OR IGNORE INTO server_meta (id, server_id, created_at) VALUES (1, ?1, ?2)",
        params![id, now],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pre-v5 schema, from before "units" were renamed to "workstreams".
    const LEGACY_UNITS_SQL: &str = r#"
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
            provider: "linear".into(),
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
            profile_id: DEFAULT_PROFILE_ID.into(),
        }
    }

    fn workstream(id: &str, ticket_id: Option<&str>) -> Workstream {
        Workstream {
            id: id.into(),
            title: id.into(),
            ticket_id: ticket_id.map(Into::into),
            default_host_id: "local".into(),
            default_cwd: "/tmp".into(),
            status: WorkstreamStatus::Active,
            muted: false,
            details: String::new(),
            profile_id: DEFAULT_PROFILE_ID.into(),
            created_at: 1,
            updated_at: 1,
        }
    }

    fn session(id: &str, workstream_id: &str) -> Session {
        Session {
            id: id.into(),
            workstream_id: workstream_id.into(),
            host_id: "local".into(),
            title: id.into(),
            status: SessionStatus::Ready,
            rex_session_id: None,
            rex_block_id: None,
            cwd: "/tmp".into(),
            worktree_path: None,
            archived_at: None,
            agent_session: None,
            muted: false,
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
    fn one_workstream_per_ticket() {
        let store = store_with_host();
        store.upsert_ticket(&ticket("1")).unwrap();
        store.upsert_workstream(&workstream("u1", Some("1"))).unwrap();
        let err = store.upsert_workstream(&workstream("u2", Some("1"))).unwrap_err();
        assert!(err.to_string().contains("already belongs"), "{err}");

        store.upsert_workstream(&workstream("u2", None)).unwrap();
        assert!(store.set_workstream_ticket("u2", Some("1"), 2).is_err());
        store.set_workstream_ticket("u1", None, 2).unwrap();
        store.set_workstream_ticket("u2", Some("1"), 3).unwrap();
        assert_eq!(store.workstream_for_ticket("1").unwrap().unwrap().id, "u2");
    }

    #[test]
    fn workstream_links_reject_self_and_replace_reverse() {
        let store = store_with_host();
        store.upsert_workstream(&workstream("a", None)).unwrap();
        store.upsert_workstream(&workstream("b", None)).unwrap();
        assert!(
            store
                .upsert_workstream_link(&WorkstreamLink {
                    from_workstream_id: "a".into(),
                    to_workstream_id: "a".into(),
                    kind: WorkstreamLinkKind::Related,
                })
                .is_err()
        );
        store
            .upsert_workstream_link(&WorkstreamLink {
                from_workstream_id: "a".into(),
                to_workstream_id: "b".into(),
                kind: WorkstreamLinkKind::Related,
            })
            .unwrap();
        store
            .upsert_workstream_link(&WorkstreamLink {
                from_workstream_id: "b".into(),
                to_workstream_id: "a".into(),
                kind: WorkstreamLinkKind::Blocks,
            })
            .unwrap();
        let links = store.list_workstream_links().unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].from_workstream_id, "b");
        assert_eq!(links[0].kind, WorkstreamLinkKind::Blocks);
    }

    #[test]
    fn deleting_workstream_cascades_sessions_and_links() {
        let store = store_with_host();
        store.upsert_workstream(&workstream("a", None)).unwrap();
        store.upsert_workstream(&workstream("b", None)).unwrap();
        store.upsert_session(&session("s1", "a")).unwrap();
        store
            .upsert_workstream_link(&WorkstreamLink {
                from_workstream_id: "a".into(),
                to_workstream_id: "b".into(),
                kind: WorkstreamLinkKind::Blocks,
            })
            .unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute("DELETE FROM workstreams WHERE id = 'a'", [])
            .unwrap();
        assert!(store.get_session("s1").unwrap().is_none());
        assert!(store.list_workstream_links().unwrap().is_empty());
    }

    #[test]
    fn deleting_ticket_detaches_workstream() {
        let store = store_with_host();
        store.upsert_ticket(&ticket("1")).unwrap();
        store.upsert_workstream(&workstream("u1", Some("1"))).unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute("DELETE FROM tickets WHERE id = '1'", [])
            .unwrap();
        assert_eq!(store.get_workstream("u1").unwrap().unwrap().ticket_id, None);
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
        let workstream = Workstream {
            id: "u1".into(),
            ticket_id: None,
            title: "Test Workstream".into(),
            status: WorkstreamStatus::Active,
            muted: false,
            details: String::new(),
            profile_id: DEFAULT_PROFILE_ID.into(),
            default_host_id: "local".into(),
            default_cwd: "/tmp".into(),
            created_at: 1,
            updated_at: 1,
        };
        store.upsert_workstream(&workstream).unwrap();
        store
            .upsert_session(&Session {
                id: "s1".into(),
                workstream_id: "u1".into(),
                host_id: "ssh:devbox".into(),
                title: "Remote".into(),
                status: SessionStatus::Ready,
                rex_session_id: None,
                rex_block_id: None,
                cwd: "/tmp".into(),
                worktree_path: None,
                archived_at: None,
                agent_session: None,
                muted: false,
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
        conn.execute_batch(LEGACY_UNITS_SQL).unwrap();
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
        conn.execute_batch(LEGACY_UNITS_SQL).unwrap();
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
        store.upsert_workstream(&workstream("w1", None)).unwrap();
        store.upsert_session(&session("s1", "w1")).unwrap();

        assert!(store.load_graph_positions().unwrap().is_empty());

        store.set_hub_position("w1", [123.5, -45.25]).unwrap();
        store.set_satellite_offset("s1", [80.0, 90.0]).unwrap();
        let loaded = store.load_graph_positions().unwrap();
        assert_eq!(loaded.hubs.get("w1"), Some(&[123.5, -45.25]));
        assert_eq!(loaded.satellites.get("s1"), Some(&[80.0, 90.0]));

        // Updating overwrites cleanly.
        store.set_hub_position("w1", [200.0, 300.0]).unwrap();
        assert_eq!(
            store.load_graph_positions().unwrap().hubs.get("w1"),
            Some(&[200.0, 300.0])
        );

        // Deleting a session cleans up its saved satellite offset.
        store.delete_session("s1").unwrap();
        let after_del = store.load_graph_positions().unwrap();
        assert!(after_del.satellites.is_empty());
        assert_eq!(after_del.hubs.get("w1"), Some(&[200.0, 300.0]));

        store.clear_graph_positions().unwrap();
        assert!(store.load_graph_positions().unwrap().is_empty());
    }

    #[test]
    fn migrates_v6_to_v7_adds_graph_positions() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(HOSTS_SQL).unwrap();
        conn.execute_batch(TICKETS_SQL).unwrap();
        conn.execute_batch(WORKSTREAMS_SQL).unwrap();
        conn.execute_batch(SESSIONS_SQL).unwrap();
        conn.execute_batch("PRAGMA user_version = 6;").unwrap();

        let store = SqliteStore::from_connection(conn).unwrap();
        store.set_hub_position("w1", [10.0, 20.0]).unwrap();
        assert_eq!(
            store.load_graph_positions().unwrap().hubs.get("w1"),
            Some(&[10.0, 20.0])
        );
    }

    #[test]
    fn migrates_v4_units_to_workstreams() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(HOSTS_SQL).unwrap();
        conn.execute_batch(TICKETS_SQL).unwrap();
        conn.execute_batch(LEGACY_UNITS_SQL).unwrap();
        conn.execute_batch(
            r#"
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
            INSERT INTO hosts VALUES ('local', 'Local', 'local', NULL, 1, '/tmp');
            INSERT INTO tickets (id, provider, external_key, title, status, updated_at)
                VALUES ('t1', 'linear', 'ENG-1', 'Ticket', 'Todo', 1);
            INSERT INTO units VALUES ('a', 'A', 't1', 'local', '/tmp', 'active', 1, 1);
            INSERT INTO units VALUES ('b', 'B', NULL, 'local', '/tmp', 'active', 1, 1);
            INSERT INTO unit_links VALUES ('a', 'b', 'blocks');
            INSERT INTO sessions VALUES ('s1', 'a', 'local', 'S', 'ready', NULL, NULL, '/tmp', NULL, 1, 2);
            PRAGMA user_version = 4;
            "#,
        )
        .unwrap();

        let store = SqliteStore::from_connection(conn).unwrap();
        {
            let conn = store.conn.lock().unwrap();
            let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
            assert_eq!(v, SCHEMA_VERSION);
            let fk_errors: i64 = conn
                .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0))
                .unwrap();
            assert_eq!(fk_errors, 0);
        }
        assert_eq!(store.workstream_for_ticket("t1").unwrap().unwrap().id, "a");
        let s1 = store.get_session("s1").unwrap().unwrap();
        assert_eq!(s1.workstream_id, "a");
        assert_eq!(s1.archived_at, None, "v6 adds archived_at, defaulting to visible");
        let links = store.list_workstream_links().unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].from_workstream_id, "a");
        assert_eq!(links[0].kind, WorkstreamLinkKind::Blocks);

        // Foreign keys follow the rename: deleting a workstream cascades.
        store
            .conn
            .lock()
            .unwrap()
            .execute("DELETE FROM workstreams WHERE id = 'a'", [])
            .unwrap();
        assert!(store.get_session("s1").unwrap().is_none());
        assert!(store.list_workstream_links().unwrap().is_empty());
    }

    #[test]
    fn archiving_session_persists_and_survives_upserts() {
        let store = store_with_host();
        store.upsert_workstream(&workstream("a", None)).unwrap();
        store.upsert_session(&session("s1", "a")).unwrap();
        assert_eq!(store.get_session("s1").unwrap().unwrap().archived_at, None);

        store.set_session_archived("s1", Some(42)).unwrap();
        assert_eq!(store.get_session("s1").unwrap().unwrap().archived_at, Some(42));

        // Status updates and upserts from the session manager don't un-archive.
        store.update_session_status("s1", SessionStatus::Finished, 50).unwrap();
        store
            .upsert_session(&Session { title: "renamed".into(), ..session("s1", "a") })
            .unwrap();
        let s = store.get_session("s1").unwrap().unwrap();
        assert_eq!(s.title, "renamed");
        assert_eq!(s.archived_at, Some(42));
        assert_eq!(store.list_sessions(Some("a")).unwrap()[0].archived_at, Some(42));

        store.set_session_archived("s1", None).unwrap();
        assert_eq!(store.get_session("s1").unwrap().unwrap().archived_at, None);
    }

    #[test]
    fn mutes_persist_and_survive_upserts() {
        let store = store_with_host();
        store.upsert_workstream(&workstream("a", None)).unwrap();
        store.upsert_session(&session("s1", "a")).unwrap();
        assert!(!store.get_session("s1").unwrap().unwrap().muted);
        assert!(!store.get_workstream("a").unwrap().unwrap().muted);

        store.set_session_muted("s1", true).unwrap();
        store.set_workstream_muted("a", true).unwrap();
        store
            .upsert_session(&Session { title: "renamed".into(), ..session("s1", "a") })
            .unwrap();
        store
            .upsert_workstream(&Workstream { title: "Renamed".into(), ..workstream("a", None) })
            .unwrap();
        assert!(store.get_session("s1").unwrap().unwrap().muted);
        assert!(store.list_sessions(None).unwrap()[0].muted);
        let w = store.get_workstream("a").unwrap().unwrap();
        assert_eq!(w.title, "Renamed");
        assert!(w.muted);
        assert!(store.list_workstreams(false).unwrap()[0].muted);

        store.set_session_muted("s1", false).unwrap();
        assert!(!store.get_session("s1").unwrap().unwrap().muted);
    }

    #[test]
    fn deleting_workstream_removes_sessions_links_and_positions() {
        let store = store_with_host();
        store.upsert_workstream(&workstream("a", None)).unwrap();
        store.upsert_workstream(&workstream("b", None)).unwrap();
        store.upsert_session(&session("s1", "a")).unwrap();
        store.upsert_session(&session("s2", "b")).unwrap();
        store
            .upsert_workstream_link(&WorkstreamLink {
                from_workstream_id: "a".into(),
                to_workstream_id: "b".into(),
                kind: WorkstreamLinkKind::Blocks,
            })
            .unwrap();
        store.set_hub_position("a", [1.0, 2.0]).unwrap();
        store.set_hub_position("b", [3.0, 4.0]).unwrap();
        store.set_satellite_offset("s1", [5.0, 6.0]).unwrap();
        store.set_satellite_offset("s2", [7.0, 8.0]).unwrap();

        store.delete_workstream("a").unwrap();
        assert!(store.get_workstream("a").unwrap().is_none());
        assert!(store.get_session("s1").unwrap().is_none());
        assert!(store.get_session("s2").unwrap().is_some());
        assert!(store.list_workstream_links().unwrap().is_empty());
        let pos = store.load_graph_positions().unwrap();
        assert_eq!(pos.hubs.keys().collect::<Vec<_>>(), vec!["b"]);
        assert_eq!(pos.satellites.keys().collect::<Vec<_>>(), vec!["s2"]);
    }

    #[test]
    fn migrates_v7_to_v8_adds_mutes() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(HOSTS_SQL).unwrap();
        conn.execute_batch(TICKETS_SQL).unwrap();
        conn.execute_batch(GRAPH_POSITIONS_SQL).unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE workstreams (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                ticket_id TEXT UNIQUE REFERENCES tickets(id) ON DELETE SET NULL,
                default_host_id TEXT NOT NULL REFERENCES hosts(id),
                default_cwd TEXT NOT NULL,
                status TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE TABLE workstream_links (
                from_workstream_id TEXT NOT NULL REFERENCES workstreams(id) ON DELETE CASCADE,
                to_workstream_id TEXT NOT NULL REFERENCES workstreams(id) ON DELETE CASCADE,
                kind TEXT NOT NULL,
                PRIMARY KEY (from_workstream_id, to_workstream_id)
            );
            CREATE TABLE sessions (
                id TEXT PRIMARY KEY,
                workstream_id TEXT NOT NULL REFERENCES workstreams(id) ON DELETE CASCADE,
                host_id TEXT NOT NULL REFERENCES hosts(id),
                title TEXT NOT NULL,
                status TEXT NOT NULL,
                rex_session_id TEXT,
                rex_block_id TEXT,
                cwd TEXT NOT NULL,
                worktree_path TEXT,
                archived_at INTEGER,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            INSERT INTO hosts VALUES ('local', 'Local', 'local', NULL, 1, '/tmp');
            INSERT INTO workstreams VALUES ('a', 'A', NULL, 'local', '/tmp', 'active', 1, 1);
            INSERT INTO sessions VALUES ('s1', 'a', 'local', 'S', 'idle', NULL, NULL, '/tmp', NULL, NULL, 1, 2);
            PRAGMA user_version = 7;
            "#,
        )
        .unwrap();

        let store = SqliteStore::from_connection(conn).unwrap();
        let v: i64 = store
            .conn
            .lock()
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        assert!(!store.get_session("s1").unwrap().unwrap().muted);
        assert!(!store.get_workstream("a").unwrap().unwrap().muted);
        store.set_workstream_muted("a", true).unwrap();
        assert!(store.get_workstream("a").unwrap().unwrap().muted);
        // v9 adds the agent session columns, empty for existing sessions.
        assert_eq!(store.get_session("s1").unwrap().unwrap().agent_session, None);
        // v10 adds workstream details, empty for existing workstreams.
        assert_eq!(store.get_workstream("a").unwrap().unwrap().details, "");
    }

    #[test]
    fn workstream_details_round_trip() {
        let store = store_with_host();
        store
            .upsert_workstream(&Workstream { details: "Line 1\nLine 2".into(), ..workstream("a", None) })
            .unwrap();
        assert_eq!(store.get_workstream("a").unwrap().unwrap().details, "Line 1\nLine 2");
        assert_eq!(store.list_workstreams(false).unwrap()[0].details, "Line 1\nLine 2");
        store.upsert_workstream(&workstream("a", None)).unwrap();
        assert_eq!(store.get_workstream("a").unwrap().unwrap().details, "");
    }

    #[test]
    fn agent_session_persists_and_survives_upserts() {
        let store = store_with_host();
        store.upsert_workstream(&workstream("a", None)).unwrap();
        store.upsert_session(&session("s1", "a")).unwrap();
        assert_eq!(store.get_session("s1").unwrap().unwrap().agent_session, None);

        let agent = AgentSession { agent: HistoryAgent::Claude, id: "abc-123".into() };
        store.set_session_agent("s1", Some(&agent)).unwrap();
        assert_eq!(store.get_session("s1").unwrap().unwrap().agent_session, Some(agent.clone()));

        // The session manager upserts stale copies on every status change.
        store.upsert_session(&session("s1", "a")).unwrap();
        store.update_session_status("s1", SessionStatus::Finished, 50).unwrap();
        assert_eq!(store.list_sessions(None).unwrap()[0].agent_session, Some(agent));

        store.set_session_agent("s1", None).unwrap();
        assert_eq!(store.get_session("s1").unwrap().unwrap().agent_session, None);
    }

    #[test]
    fn questions_round_trip_and_resolve() {
        let store = store_with_host();
        store.upsert_workstream(&workstream("w1", None)).unwrap();
        store.upsert_session(&session("s1", "w1")).unwrap();

        let q = Question {
            id: "q-1".into(),
            session_id: "s1".into(),
            workstream_id: "w1".into(),
            prompt: "Which auth flow?".into(),
            context: "Need to support SSH and local.".into(),
            options: vec![
                QuestionOption {
                    id: "opt-1".into(),
                    label: "JWT".into(),
                    description: "Stateless".into(),
                    recommended: true,
                },
                QuestionOption {
                    id: "opt-2".into(),
                    label: "Cookies".into(),
                    description: String::new(),
                    recommended: false,
                },
            ],
            multi_select: false,
            allow_custom: true,
            status: QuestionStatus::Pending,
            answer: None,
            created_at: 100,
            answered_at: None,
        };
        store.insert_question(&q).unwrap();

        let pending = store.list_questions(Some(QuestionStatus::Pending), None).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0], q);

        let ans = QuestionAnswer {
            selected_ids: vec!["opt-1".into()],
            selected_labels: vec!["JWT".into()],
            custom_text: None,
        };
        assert!(store.resolve_question("q-1", QuestionStatus::Answered, Some(&ans), 200).unwrap());
        // Already resolved: second resolve is a no-op.
        assert!(!store.resolve_question("q-1", QuestionStatus::Dismissed, None, 201).unwrap());

        let got = store.get_question("q-1").unwrap().unwrap();
        assert_eq!(got.status, QuestionStatus::Answered);
        assert_eq!(got.answer, Some(ans));
        assert_eq!(got.answered_at, Some(200));
        assert!(store.list_questions(Some(QuestionStatus::Pending), None).unwrap().is_empty());
    }

    #[test]
    fn migrates_v11_to_v12_adds_remote_device() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(HOSTS_SQL).unwrap();
        conn.execute_batch(
            r#"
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
            CREATE TABLE workstreams (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                ticket_id TEXT UNIQUE REFERENCES tickets(id) ON DELETE SET NULL,
                default_host_id TEXT NOT NULL REFERENCES hosts(id),
                default_cwd TEXT NOT NULL,
                status TEXT NOT NULL,
                muted INTEGER NOT NULL DEFAULT 0,
                details TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            "#,
        )
        .unwrap();
        conn.execute_batch("PRAGMA user_version = 11;").unwrap();
        migrate(&mut conn).unwrap();
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        assert!(table_has_column(&conn, "remote_device", "token_hash").unwrap());
        assert!(table_has_column(&conn, "remote_device", "updated_at").unwrap());
        assert!(table_has_column(&conn, "server_meta", "server_id").unwrap());
        assert!(table_has_column(&conn, "workstreams", "profile_id").unwrap());
        assert!(table_has_column(&conn, "tickets", "profile_id").unwrap());
    }

    #[test]
    fn migrates_v12_to_v14_adds_server_meta_and_profiles() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(HOSTS_SQL).unwrap();
        conn.execute_batch(
            r#"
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
            CREATE TABLE workstreams (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                ticket_id TEXT UNIQUE REFERENCES tickets(id) ON DELETE SET NULL,
                default_host_id TEXT NOT NULL REFERENCES hosts(id),
                default_cwd TEXT NOT NULL,
                status TEXT NOT NULL,
                muted INTEGER NOT NULL DEFAULT 0,
                details TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            "#,
        )
        .unwrap();
        conn.execute_batch("PRAGMA user_version = 12;").unwrap();
        migrate(&mut conn).unwrap();
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        let id: String = conn
            .query_row("SELECT server_id FROM server_meta WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert!(!id.is_empty());
        let profile_name: String = conn
            .query_row("SELECT name FROM profiles WHERE id = 'default'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(profile_name, "Default");
    }

    #[test]
    fn profiles_crud_and_delete_reassigns_items_to_default() {
        let store = store_with_host();
        let profiles = store.list_profiles().unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].id, DEFAULT_PROFILE_ID);
        assert_eq!(profiles[0].name, "Default");

        let work = Profile {
            id: "work".into(),
            name: "Work".into(),
            created_at: 10,
            updated_at: 10,
        };
        store.upsert_profile(&work).unwrap();
        store.rename_profile(DEFAULT_PROFILE_ID, "Personal", 11).unwrap();
        let profiles = store.list_profiles().unwrap();
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[0].name, "Personal");
        assert_eq!(profiles[1].name, "Work");

        let mut t = ticket("t1");
        t.profile_id = "work".into();
        store.upsert_ticket(&t).unwrap();
        let mut ws = workstream("w1", Some("t1"));
        ws.profile_id = "work".into();
        store.upsert_workstream(&ws).unwrap();

        assert_eq!(store.get_workstream("w1").unwrap().unwrap().profile_id, "work");
        assert_eq!(store.get_ticket("t1").unwrap().unwrap().profile_id, "work");

        // Deleting default is rejected.
        assert!(store.delete_profile(DEFAULT_PROFILE_ID).is_err());

        // Deleting "work" moves its workstreams and tickets to default.
        store.delete_profile("work").unwrap();
        assert_eq!(store.list_profiles().unwrap().len(), 1);
        assert_eq!(
            store.get_workstream("w1").unwrap().unwrap().profile_id,
            DEFAULT_PROFILE_ID
        );
        assert_eq!(
            store.get_ticket("t1").unwrap().unwrap().profile_id,
            DEFAULT_PROFILE_ID
        );
    }

    #[test]
    fn server_id_is_stable_across_calls() {
        let store = SqliteStore::open_in_memory().unwrap();
        let first = store.server_id().unwrap();
        let second = store.server_id().unwrap();
        assert!(!first.is_empty());
        assert_eq!(first, second);
    }

    #[test]
    fn remote_device_round_trip_touch_and_delete() {
        let store = SqliteStore::open_in_memory().unwrap();
        let d = RemoteDevice {
            id: "d-1".into(),
            name: "Pixel".into(),
            token_hash: "abc".into(),
            last_seen_at: None,
            last_ip: None,
            created_at: 10,
            updated_at: 10,
        };
        store.insert_remote_device(&d).unwrap();
        assert_eq!(store.remote_device_by_token_hash("abc").unwrap(), Some(d.clone()));
        assert_eq!(store.remote_device_by_token_hash("nope").unwrap(), None);

        store.touch_remote_device("d-1", Some("100.64.0.2"), 50).unwrap();
        let got = &store.list_remote_devices().unwrap()[0];
        assert_eq!(got.last_seen_at, Some(50));
        assert_eq!(got.last_ip.as_deref(), Some("100.64.0.2"));
        assert_eq!(got.updated_at, 50);

        assert!(store.delete_remote_device("d-1").unwrap());
        assert!(!store.delete_remote_device("d-1").unwrap());
        assert!(store.list_remote_devices().unwrap().is_empty());
    }

    #[test]
    fn remote_device_token_is_not_serialized() {
        let d = RemoteDevice {
            id: "d-1".into(),
            name: "Pixel".into(),
            token_hash: "secret".into(),
            last_seen_at: None,
            last_ip: None,
            created_at: 1,
            updated_at: 1,
        };
        assert!(!serde_json::to_string(&d).unwrap().contains("secret"));
    }
}
