use crate::models::{
    ChatMessage, EdgeType, HarnessKind, Host, HostKind, MessageRole, NodeRole, Session,
    SessionEdge, SessionStatus, Ticket, TicketProvider, TransportKind,
};
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct SqliteStore {
    conn: Arc<Mutex<Connection>>,
}

impl SqliteStore {
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().context("open in-memory sqlite")?;
        let store = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        store.migrate()?;
        Ok(store)
    }

    pub fn open_path(path: impl AsRef<Path>) -> Result<Self> {
        if let Some(parent) = path.as_ref().parent() {
            std::fs::create_dir_all(parent).context("create sqlite parent directory")?;
        }
        let conn = Connection::open(path).context("open sqlite db")?;
        let store = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute_batch(
            r#"
            PRAGMA foreign_keys = ON;
            PRAGMA journal_mode = WAL;

            CREATE TABLE IF NOT EXISTS hosts (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                kind TEXT NOT NULL,
                ssh_uri TEXT,
                rex_enabled INTEGER NOT NULL DEFAULT 0,
                default_repo_root TEXT
            );

            CREATE TABLE IF NOT EXISTS tickets (
                id TEXT PRIMARY KEY,
                provider TEXT NOT NULL,
                external_id TEXT,
                external_key TEXT NOT NULL,
                title TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                status TEXT NOT NULL,
                url TEXT,
                default_host_id TEXT,
                workspace_path TEXT,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY,
                ticket_id TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
                host_id TEXT NOT NULL REFERENCES hosts(id),
                node_role TEXT NOT NULL,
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

            CREATE TABLE IF NOT EXISTS session_edges (
                parent_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                child_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                edge_type TEXT NOT NULL,
                PRIMARY KEY (parent_id, child_id)
            );

            CREATE TABLE IF NOT EXISTS messages (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                role TEXT NOT NULL,
                content_json TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );
            "#,
        )?;
        Ok(())
    }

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

    pub fn upsert_ticket(&self, ticket: &Ticket) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            r#"
            INSERT INTO tickets (id, provider, external_id, external_key, title, description, status, url, default_host_id, workspace_path, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
            ON CONFLICT(id) DO UPDATE SET
                provider = excluded.provider,
                external_id = excluded.external_id,
                external_key = excluded.external_key,
                title = excluded.title,
                description = excluded.description,
                status = excluded.status,
                url = excluded.url,
                default_host_id = excluded.default_host_id,
                workspace_path = excluded.workspace_path,
                updated_at = excluded.updated_at
            "#,
            params![
                ticket.id,
                ticket.provider.as_str(),
                ticket.external_id,
                ticket.external_key,
                ticket.title,
                ticket.description,
                ticket.status,
                ticket.url,
                ticket.default_host_id,
                ticket.workspace_path,
                ticket.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn list_tickets(&self) -> Result<Vec<Ticket>> {
        let conn = self.conn.lock().expect("sqlite lock");
        let mut stmt = conn.prepare(
            "SELECT id, provider, external_id, external_key, title, description, status, url, default_host_id, workspace_path, updated_at FROM tickets ORDER BY updated_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Ticket {
                id: r.get(0)?,
                provider: TicketProvider::from_str(&r.get::<_, String>(1)?),
                external_id: r.get(2)?,
                external_key: r.get(3)?,
                title: r.get(4)?,
                description: r.get(5)?,
                status: r.get(6)?,
                url: r.get(7)?,
                default_host_id: r.get(8)?,
                workspace_path: r.get(9)?,
                updated_at: r.get(10)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
    }

    pub fn upsert_session(&self, s: &Session) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            r#"
            INSERT INTO sessions (id, ticket_id, host_id, node_role, title, harness, transport, model, mode, status, harness_session_id, rex_block_id, cwd, worktree_path, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
            ON CONFLICT(id) DO UPDATE SET
                ticket_id = excluded.ticket_id,
                host_id = excluded.host_id,
                node_role = excluded.node_role,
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
            "#,
            params![
                s.id,
                s.ticket_id,
                s.host_id,
                s.node_role.as_str(),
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
            "SELECT id, ticket_id, host_id, node_role, title, harness, transport, model, mode, status, harness_session_id, rex_block_id, cwd, worktree_path, created_at, updated_at FROM sessions WHERE id = ?1",
            params![id],
            Self::map_session,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn list_sessions(&self, ticket_id: Option<&str>) -> Result<Vec<Session>> {
        let conn = self.conn.lock().expect("sqlite lock");
        if let Some(tid) = ticket_id {
            let mut stmt = conn.prepare(
                "SELECT id, ticket_id, host_id, node_role, title, harness, transport, model, mode, status, harness_session_id, rex_block_id, cwd, worktree_path, created_at, updated_at FROM sessions WHERE ticket_id = ?1 ORDER BY created_at ASC",
            )?;
            let rows = stmt.query_map(params![tid], Self::map_session)?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, ticket_id, host_id, node_role, title, harness, transport, model, mode, status, harness_session_id, rex_block_id, cwd, worktree_path, created_at, updated_at FROM sessions ORDER BY updated_at DESC",
            )?;
            let rows = stmt.query_map([], Self::map_session)?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
        }
    }

    fn map_session(r: &rusqlite::Row<'_>) -> rusqlite::Result<Session> {
        Ok(Session {
            id: r.get(0)?,
            ticket_id: r.get(1)?,
            host_id: r.get(2)?,
            node_role: NodeRole::from_str(&r.get::<_, String>(3)?),
            title: r.get(4)?,
            harness: HarnessKind::from_str(&r.get::<_, String>(5)?),
            transport: TransportKind::from_str(&r.get::<_, String>(6)?),
            model: r.get(7)?,
            mode: r.get(8)?,
            status: SessionStatus::from_str(&r.get::<_, String>(9)?),
            harness_session_id: r.get(10)?,
            rex_block_id: r.get(11)?,
            cwd: r.get(12)?,
            worktree_path: r.get(13)?,
            created_at: r.get(14)?,
            updated_at: r.get(15)?,
        })
    }

    pub fn add_edge(&self, edge: &SessionEdge) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            r#"
            INSERT INTO session_edges (parent_id, child_id, edge_type)
            VALUES (?1, ?2, ?3)
            ON CONFLICT(parent_id, child_id) DO UPDATE SET edge_type = excluded.edge_type
            "#,
            params![edge.parent_id, edge.child_id, edge.edge_type.as_str()],
        )?;
        Ok(())
    }

    pub fn list_edges_for_ticket(&self, ticket_id: &str) -> Result<Vec<SessionEdge>> {
        let conn = self.conn.lock().expect("sqlite lock");
        let mut stmt = conn.prepare(
            r#"
            SELECT e.parent_id, e.child_id, e.edge_type
            FROM session_edges e
            JOIN sessions p ON p.id = e.parent_id
            WHERE p.ticket_id = ?1
            "#,
        )?;
        let rows = stmt.query_map(params![ticket_id], |r| {
            Ok(SessionEdge {
                parent_id: r.get(0)?,
                child_id: r.get(1)?,
                edge_type: EdgeType::from_str(&r.get::<_, String>(2)?),
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
    }

    /// Updates a session's status and, if it transitioned to `Finished`,
    /// automatically promotes any `WaitingOnSibling` children whose upstream
    /// dependencies are all `Finished` to `Ready`. Returns newly unblocked IDs.
    pub fn update_session_status(&self, session_id: &str, status: SessionStatus, now: i64) -> Result<Vec<String>> {
        let mut conn = self.conn.lock().expect("sqlite lock");
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE sessions SET status = ?1, updated_at = ?2 WHERE id = ?3",
            params![status.as_str(), now, session_id],
        )?;

        let mut unblocked = Vec::new();
        if status == SessionStatus::Finished {
            let mut stmt = tx.prepare(
                "SELECT child_id FROM session_edges WHERE parent_id = ?1",
            )?;
            let children: Vec<String> = stmt
                .query_map(params![session_id], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(stmt);

            for child_id in children {
                let child_status: Option<String> = tx
                    .query_row(
                        "SELECT status FROM sessions WHERE id = ?1",
                        params![child_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if child_status.as_deref() != Some(SessionStatus::WaitingOnSibling.as_str()) {
                    continue;
                }

                let unfinished_parents: i64 = tx.query_row(
                    r#"
                    SELECT COUNT(*)
                    FROM session_edges e
                    JOIN sessions p ON p.id = e.parent_id
                    WHERE e.child_id = ?1 AND p.status != 'finished'
                    "#,
                    params![child_id],
                    |r| r.get(0),
                )?;

                if unfinished_parents == 0 {
                    tx.execute(
                        "UPDATE sessions SET status = 'ready', updated_at = ?1 WHERE id = ?2",
                        params![now, child_id],
                    )?;
                    unblocked.push(child_id);
                }
            }
        }
        tx.commit()?;
        Ok(unblocked)
    }

    pub fn delete_session(&self, session_id: &str) -> Result<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute("DELETE FROM sessions WHERE id = ?1", params![session_id])?;
        Ok(())
    }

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
            "SELECT id, session_id, role, content_json, created_at FROM messages WHERE session_id = ?1 ORDER BY created_at ASC",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finishing_all_parents_unblocks_waiting_child() {
        let store = SqliteStore::open_in_memory().unwrap();
        store
            .upsert_host(&Host {
                id: "local".into(),
                name: "Local".into(),
                kind: HostKind::Local,
                ssh_uri: None,
                rex_enabled: true,
                default_repo_root: None,
            })
            .unwrap();
        store
            .upsert_ticket(&Ticket {
                id: "t1".into(),
                provider: TicketProvider::Linear,
                external_id: Some("ext-1".into()),
                external_key: "ENG-42".into(),
                title: "Auth flow".into(),
                description: String::new(),
                status: "In Progress".into(),
                url: None,
                default_host_id: Some("local".into()),
                workspace_path: None,
                updated_at: 100,
            })
            .unwrap();

        let mk_session = |id: &str, status: SessionStatus| Session {
            id: id.into(),
            ticket_id: "t1".into(),
            host_id: "local".into(),
            node_role: NodeRole::Thread,
            title: id.into(),
            harness: HarnessKind::Claude,
            transport: TransportKind::Structured,
            model: "sonnet".into(),
            mode: "auto".into(),
            status,
            harness_session_id: None,
            rex_block_id: None,
            cwd: "/tmp".into(),
            worktree_path: None,
            created_at: 1,
            updated_at: 1,
        };

        store.upsert_session(&mk_session("p1", SessionStatus::Working)).unwrap();
        store.upsert_session(&mk_session("p2", SessionStatus::Working)).unwrap();
        store
            .upsert_session(&mk_session("child", SessionStatus::WaitingOnSibling))
            .unwrap();

        store
            .add_edge(&SessionEdge {
                parent_id: "p1".into(),
                child_id: "child".into(),
                edge_type: EdgeType::Dependency,
            })
            .unwrap();
        store
            .add_edge(&SessionEdge {
                parent_id: "p2".into(),
                child_id: "child".into(),
                edge_type: EdgeType::Dependency,
            })
            .unwrap();

        let unblocked = store
            .update_session_status("p1", SessionStatus::Finished, 2)
            .unwrap();
        assert!(unblocked.is_empty());

        let unblocked = store
            .update_session_status("p2", SessionStatus::Finished, 3)
            .unwrap();
        assert_eq!(unblocked, vec!["child"]);
        assert_eq!(
            store.get_session("child").unwrap().unwrap().status,
            SessionStatus::Ready
        );
    }
}
