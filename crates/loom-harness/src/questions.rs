//! In-memory broker coordinating blocking `question.ask` RPC waiters with
//! answers or dismissals coming from the UI, CLI, or session exits.

use chrono::Utc;
use loom_core::models::{Question, QuestionStatus};
use loom_core::store::SqliteStore;
use std::collections::HashMap;
use std::sync::Mutex;
use tokio::sync::oneshot;

#[derive(Default)]
pub struct QuestionBroker {
    waiters: Mutex<HashMap<String, Vec<oneshot::Sender<Question>>>>,
}

impl QuestionBroker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a waiter for `question_id` that resolves as soon as the
    /// question is answered, dismissed, or expired.
    pub fn register(&self, question_id: &str) -> oneshot::Receiver<Question> {
        let (tx, rx) = oneshot::channel();
        self.waiters
            .lock()
            .expect("question waiters lock")
            .entry(question_id.to_string())
            .or_default()
            .push(tx);
        rx
    }

    /// Wakes every waiter for `question.id` with the resolved `Question`.
    pub fn notify(&self, question: &Question) {
        let senders = self
            .waiters
            .lock()
            .expect("question waiters lock")
            .remove(&question.id);
        if let Some(senders) = senders {
            for tx in senders {
                let _ = tx.send(question.clone());
            }
        }
    }

    /// Expires all pending questions for `session_id` in `store` and wakes any
    /// waiters attached to them.
    pub fn expire_for_session(&self, store: &SqliteStore, session_id: &str) {
        let pending = match store.list_questions(Some(QuestionStatus::Pending), Some(session_id)) {
            Ok(list) => list,
            Err(e) => {
                tracing::warn!("list pending questions for {session_id}: {e:#}");
                return;
            }
        };
        if pending.is_empty() {
            return;
        }
        let now = Utc::now().timestamp();
        if let Err(e) = store.expire_pending_questions_for_session(session_id, now) {
            tracing::warn!("expire pending questions for {session_id}: {e:#}");
            return;
        }
        for mut q in pending {
            q.status = QuestionStatus::Expired;
            q.answered_at = Some(now);
            self.notify(&q);
        }
    }
}
