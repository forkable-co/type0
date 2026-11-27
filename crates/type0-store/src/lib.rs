//! Persistence behind a backend-agnostic [`Store`] trait (docs/design.md §4).
//!
//! This crate ships the **SQLite** implementation; a Postgres impl slots in behind the same trait.
//! Core domain logic never sees SQL. Queries are runtime (no compile-time `DATABASE_URL` needed).

use async_trait::async_trait;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use sqlx::Row;
use std::str::FromStr;
use time::OffsetDateTime;
use type0_core::*;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("not found")]
    NotFound,
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("data error: {0}")]
    Data(String),
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Backend-agnostic persistence surface for the contract's objects.
#[async_trait]
pub trait Store: Send + Sync + 'static {
    async fn create_contact(
        &self,
        identifier: Option<String>,
        name: Option<String>,
        email: Option<String>,
    ) -> Result<Contact>;
    async fn get_contact(&self, id: i64) -> Result<Contact>;

    async fn create_conversation(&self, new: NewConversation) -> Result<Conversation>;
    async fn get_conversation(&self, id: i64) -> Result<Conversation>;
    async fn list_conversations(&self, filter: ConversationFilter) -> Result<Vec<Conversation>>;
    async fn update_conversation(&self, id: i64, patch: ConversationPatch) -> Result<Conversation>;

    async fn create_message(&self, conversation_id: i64, new: NewMessage) -> Result<Message>;
    async fn list_messages(&self, conversation_id: i64) -> Result<Vec<Message>>;
    /// Messages in a conversation with id strictly greater than `after_id`, ascending, capped at
    /// `limit`. The monotonic message id is the resume cursor (SSE `Last-Event-ID` / `?since=`), so
    /// clients reconcile missed events over HTTP after a reconnect rather than trusting the transport.
    async fn messages_since(
        &self,
        conversation_id: i64,
        after_id: i64,
        limit: i64,
    ) -> Result<Vec<Message>>;
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS contacts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  identifier TEXT, name TEXT, email TEXT,
  created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS conversations (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  channel TEXT NOT NULL,
  status TEXT NOT NULL,
  priority TEXT NOT NULL,
  contact_id INTEGER NOT NULL,
  assignee_id INTEGER,
  team_id INTEGER,
  labels TEXT NOT NULL DEFAULT '[]',
  created_at INTEGER NOT NULL,
  last_activity_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS messages (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  conversation_id INTEGER NOT NULL,
  type TEXT NOT NULL,
  content TEXT NOT NULL,
  private INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL
);
"#;

#[derive(Clone)]
pub struct SqliteStore {
    pool: SqlitePool,
}

impl SqliteStore {
    /// Connect (creating the file if missing) and ensure the schema. `url` is e.g.
    /// `sqlite://type0.db` or `sqlite::memory:`.
    pub async fn connect(url: &str) -> Result<Self> {
        let opts = SqliteConnectOptions::from_str(url)
            .map_err(StoreError::Db)?
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(opts)
            .await?;
        sqlx::raw_sql(SCHEMA).execute(&pool).await?;
        Ok(Self { pool })
    }
}

fn ts(secs: i64) -> Result<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp(secs).map_err(|e| StoreError::Data(e.to_string()))
}

fn now() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

fn conv_from_row(r: &sqlx::sqlite::SqliteRow) -> Result<Conversation> {
    let status = Status::parse(r.get::<String, _>("status").as_str())
        .ok_or_else(|| StoreError::Data("bad status".into()))?;
    let priority = Priority::parse(r.get::<String, _>("priority").as_str())
        .ok_or_else(|| StoreError::Data("bad priority".into()))?;
    let labels: Vec<String> =
        serde_json::from_str(&r.get::<String, _>("labels")).unwrap_or_default();
    Ok(Conversation {
        id: r.get("id"),
        channel: r.get("channel"),
        status,
        priority,
        contact_id: r.get("contact_id"),
        assignee_id: r.get("assignee_id"),
        team_id: r.get("team_id"),
        labels,
        created_at: ts(r.get("created_at"))?,
        last_activity_at: ts(r.get("last_activity_at"))?,
    })
}

fn msg_from_row(r: &sqlx::sqlite::SqliteRow) -> Result<Message> {
    let message_type = MessageType::parse(r.get::<String, _>("type").as_str())
        .ok_or_else(|| StoreError::Data("bad message type".into()))?;
    Ok(Message {
        id: r.get("id"),
        conversation_id: r.get("conversation_id"),
        message_type,
        content: r.get("content"),
        private: r.get::<i64, _>("private") != 0,
        created_at: ts(r.get("created_at"))?,
    })
}

#[async_trait]
impl Store for SqliteStore {
    async fn create_contact(
        &self,
        identifier: Option<String>,
        name: Option<String>,
        email: Option<String>,
    ) -> Result<Contact> {
        let row = sqlx::query(
            "INSERT INTO contacts (identifier, name, email, created_at) VALUES (?,?,?,?) RETURNING id",
        )
        .bind(&identifier)
        .bind(&name)
        .bind(&email)
        .bind(now())
        .fetch_one(&self.pool)
        .await?;
        Ok(Contact {
            id: row.get("id"),
            identifier,
            name,
            email,
        })
    }

    async fn get_contact(&self, id: i64) -> Result<Contact> {
        let row = sqlx::query("SELECT id, identifier, name, email FROM contacts WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or(StoreError::NotFound)?;
        Ok(Contact {
            id: row.get("id"),
            identifier: row.get("identifier"),
            name: row.get("name"),
            email: row.get("email"),
        })
    }

    async fn create_conversation(&self, new: NewConversation) -> Result<Conversation> {
        let n = now();
        let priority = new.priority.unwrap_or(Priority::None);
        let id: i64 = sqlx::query(
            "INSERT INTO conversations (channel, status, priority, contact_id, labels, created_at, last_activity_at)
             VALUES (?,?,?,?,'[]',?,?) RETURNING id",
        )
        .bind(&new.channel)
        .bind(Status::Pending.as_str())
        .bind(priority.as_str())
        .bind(new.contact_id)
        .bind(n)
        .bind(n)
        .fetch_one(&self.pool)
        .await?
        .get("id");
        self.get_conversation(id).await
    }

    async fn get_conversation(&self, id: i64) -> Result<Conversation> {
        let row = sqlx::query("SELECT * FROM conversations WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or(StoreError::NotFound)?;
        conv_from_row(&row)
    }

    async fn list_conversations(&self, filter: ConversationFilter) -> Result<Vec<Conversation>> {
        // Simple, index-friendly filtering; label match is a substring on the JSON array text.
        let mut sql = String::from("SELECT * FROM conversations WHERE 1=1");
        if filter.status.is_some() {
            sql.push_str(" AND status = ?");
        }
        if filter.priority.is_some() {
            sql.push_str(" AND priority = ?");
        }
        if filter.assignee_id.is_some() {
            sql.push_str(" AND assignee_id = ?");
        }
        if filter.label.is_some() {
            sql.push_str(" AND labels LIKE ?");
        }
        sql.push_str(" ORDER BY last_activity_at DESC");

        let mut q = sqlx::query(&sql);
        if let Some(s) = filter.status {
            q = q.bind(s.as_str().to_string());
        }
        if let Some(p) = filter.priority {
            q = q.bind(p.as_str().to_string());
        }
        if let Some(a) = filter.assignee_id {
            q = q.bind(a);
        }
        if let Some(l) = filter.label {
            q = q.bind(format!("%\"{l}\"%"));
        }
        let rows = q.fetch_all(&self.pool).await?;
        rows.iter().map(conv_from_row).collect()
    }

    async fn update_conversation(&self, id: i64, patch: ConversationPatch) -> Result<Conversation> {
        // Ensure it exists (clear 404).
        self.get_conversation(id).await?;
        if let Some(s) = patch.status {
            sqlx::query("UPDATE conversations SET status = ?, last_activity_at = ? WHERE id = ?")
                .bind(s.as_str())
                .bind(now())
                .bind(id)
                .execute(&self.pool)
                .await?;
        }
        if let Some(p) = patch.priority {
            sqlx::query("UPDATE conversations SET priority = ? WHERE id = ?")
                .bind(p.as_str())
                .bind(id)
                .execute(&self.pool)
                .await?;
        }
        if let Some(a) = patch.assignee_id {
            sqlx::query("UPDATE conversations SET assignee_id = ? WHERE id = ?")
                .bind(a)
                .bind(id)
                .execute(&self.pool)
                .await?;
        }
        if let Some(labels) = patch.labels {
            let json = serde_json::to_string(&labels).unwrap_or_else(|_| "[]".into());
            sqlx::query("UPDATE conversations SET labels = ? WHERE id = ?")
                .bind(json)
                .bind(id)
                .execute(&self.pool)
                .await?;
        }
        self.get_conversation(id).await
    }

    async fn create_message(&self, conversation_id: i64, new: NewMessage) -> Result<Message> {
        self.get_conversation(conversation_id).await?; // 404 if missing
        let n = now();
        let id: i64 = sqlx::query(
            "INSERT INTO messages (conversation_id, type, content, private, created_at)
             VALUES (?,?,?,?,?) RETURNING id",
        )
        .bind(conversation_id)
        .bind(new.message_type.as_str())
        .bind(&new.content)
        .bind(new.private as i64)
        .bind(n)
        .fetch_one(&self.pool)
        .await?
        .get("id");
        sqlx::query("UPDATE conversations SET last_activity_at = ? WHERE id = ?")
            .bind(n)
            .bind(conversation_id)
            .execute(&self.pool)
            .await?;
        Ok(Message {
            id,
            conversation_id,
            message_type: new.message_type,
            content: new.content,
            private: new.private,
            created_at: ts(n)?,
        })
    }

    async fn list_messages(&self, conversation_id: i64) -> Result<Vec<Message>> {
        let rows = sqlx::query("SELECT * FROM messages WHERE conversation_id = ? ORDER BY id ASC")
            .bind(conversation_id)
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(msg_from_row).collect()
    }

    async fn messages_since(
        &self,
        conversation_id: i64,
        after_id: i64,
        limit: i64,
    ) -> Result<Vec<Message>> {
        let rows = sqlx::query(
            "SELECT * FROM messages WHERE conversation_id = ? AND id > ? ORDER BY id ASC LIMIT ?",
        )
        .bind(conversation_id)
        .bind(after_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(msg_from_row).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn conversation_and_message_roundtrip() {
        let s = SqliteStore::connect("sqlite::memory:").await.unwrap();
        let c = s
            .create_contact(Some("nurse.jane".into()), Some("Jane".into()), None)
            .await
            .unwrap();
        let conv = s
            .create_conversation(NewConversation {
                channel: "web".into(),
                contact_id: c.id,
                priority: Some(Priority::Urgent),
            })
            .await
            .unwrap();
        assert_eq!(conv.status, Status::Pending);
        assert_eq!(conv.priority, Priority::Urgent);

        let m = s
            .create_message(
                conv.id,
                NewMessage {
                    content: "How do I file an ACC45 claim?".into(),
                    message_type: MessageType::Incoming,
                    private: false,
                },
            )
            .await
            .unwrap();
        assert_eq!(m.message_type, MessageType::Incoming);

        let updated = s
            .update_conversation(
                conv.id,
                ConversationPatch {
                    status: Some(Status::Open),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(updated.status, Status::Open);

        let open = s
            .list_conversations(ConversationFilter {
                status: Some(Status::Open),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(s.list_messages(conv.id).await.unwrap().len(), 1);
        assert!(matches!(
            s.get_conversation(9999).await,
            Err(StoreError::NotFound)
        ));
    }

    #[tokio::test]
    async fn messages_since_is_a_cursor() {
        let s = SqliteStore::connect("sqlite::memory:").await.unwrap();
        let c = s.create_contact(None, None, None).await.unwrap();
        let conv = s
            .create_conversation(NewConversation {
                channel: "web".into(),
                contact_id: c.id,
                priority: None,
            })
            .await
            .unwrap();
        for i in 0..5 {
            s.create_message(
                conv.id,
                NewMessage {
                    content: format!("m{i}"),
                    message_type: MessageType::Incoming,
                    private: false,
                },
            )
            .await
            .unwrap();
        }
        // Everything strictly after id 2, ascending.
        let since = s.messages_since(conv.id, 2, 100).await.unwrap();
        assert_eq!(
            since.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![3, 4, 5]
        );
        // Caught up ⇒ nothing.
        assert!(s.messages_since(conv.id, 5, 100).await.unwrap().is_empty());
        // Limit is honoured.
        assert_eq!(s.messages_since(conv.id, 0, 2).await.unwrap().len(), 2);
    }
}
