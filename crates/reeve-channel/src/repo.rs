//! The channel's tables. Mutations take the caller's transaction, so a change and its activity entry commit
//! together; reads take the pool. A message is read with its deliveries, one per recipient.
use crate::domain::{Channel, Delivery, Binding, Message, NewMessage};
use chrono::{DateTime, Utc};
use reeve_protocol::{BindingMode, ChannelDelivery, MessageKind};
use sqlx::{PgPool, Postgres, Row, Transaction, postgres::PgRow};
use std::collections::HashMap;

const MESSAGE_COLUMNS: &str = "id, channel, thread, answers, from_email, from_agent, from_session, to_email, \
     to_session, kind, body, at";

fn kind(s: &str) -> MessageKind {
    match s {
        "ask" => MessageKind::Ask,
        "answer" => MessageKind::Answer,
        "note" => MessageKind::Note,
        "status" => MessageKind::Status,
        _ => MessageKind::Unknown,
    }
}

pub(crate) fn kind_word(k: MessageKind) -> &'static str {
    match k {
        MessageKind::Ask => "ask",
        MessageKind::Answer => "answer",
        MessageKind::Note => "note",
        MessageKind::Status => "status",
        MessageKind::Unknown => "unknown",
    }
}

fn state(s: &str) -> ChannelDelivery {
    match s {
        "waiting" => ChannelDelivery::Waiting,
        "released" => ChannelDelivery::Released,
        "delivered" => ChannelDelivery::Delivered,
        "failed" => ChannelDelivery::Failed,
        _ => ChannelDelivery::Unknown,
    }
}

fn mode(s: &str) -> BindingMode {
    match s {
        "hold" => BindingMode::Hold,
        "auto" => BindingMode::Auto,
        "listen" => BindingMode::Listen,
        _ => BindingMode::Unknown,
    }
}

pub(crate) fn mode_word(m: BindingMode) -> &'static str {
    match m {
        BindingMode::Auto => "auto",
        BindingMode::Listen => "listen",
        _ => "hold",
    }
}

// Channels.

fn channel(row: &PgRow, context: Vec<String>) -> Result<Channel, sqlx::Error> {
    Ok(Channel {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        purpose: row.try_get("purpose")?,
        context,
        created_by: row.try_get("created_by")?,
        at: row.try_get("at")?,
    })
}

async fn contexts(pool: &PgPool, ids: &[i64]) -> Result<HashMap<i64, Vec<String>>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT channel, reference FROM channel_context WHERE channel = ANY($1) ORDER BY channel, position",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    let mut out: HashMap<i64, Vec<String>> = HashMap::new();
    for row in rows {
        out.entry(row.try_get("channel")?).or_default().push(row.try_get("reference")?);
    }
    Ok(out)
}

/// Every channel, by name.
pub(crate) async fn channels(pool: &PgPool) -> Result<Vec<Channel>, sqlx::Error> {
    let rows = sqlx::query("SELECT id, name, purpose, created_by, at FROM channel_channels ORDER BY name")
        .fetch_all(pool)
        .await?;
    let ids: Vec<i64> = rows.iter().map(|r| r.try_get("id")).collect::<Result<_, _>>()?;
    let mut ctx = contexts(pool, &ids).await?;
    rows.iter()
        .map(|r| {
            let id: i64 = r.try_get("id")?;
            channel(r, ctx.remove(&id).unwrap_or_default())
        })
        .collect()
}

pub(crate) async fn channel_named(pool: &PgPool, name: &str) -> Result<Option<Channel>, sqlx::Error> {
    let Some(row) = sqlx::query("SELECT id, name, purpose, created_by, at FROM channel_channels WHERE name = $1")
        .bind(name)
        .fetch_optional(pool)
        .await?
    else {
        return Ok(None);
    };
    let id: i64 = row.try_get("id")?;
    let ctx = contexts(pool, &[id]).await?.remove(&id).unwrap_or_default();
    channel(&row, ctx).map(Some)
}

/// Inserts a channel; `None` when the name is taken.
pub(crate) async fn insert_channel(
    tx: &mut Transaction<'_, Postgres>,
    name: &str,
    purpose: &str,
    created_by: &str,
    at: DateTime<Utc>,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO channel_channels (name, purpose, created_by, at) VALUES ($1,$2,$3,$4) \
         ON CONFLICT (name) DO NOTHING RETURNING id",
    )
    .bind(name)
    .bind(purpose)
    .bind(created_by)
    .bind(at)
    .fetch_optional(&mut **tx)
    .await
}

/// Replaces a channel's context.
pub(crate) async fn set_context(
    tx: &mut Transaction<'_, Postgres>,
    channel: i64,
    context: &[String],
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM channel_context WHERE channel = $1")
        .bind(channel)
        .execute(&mut **tx)
        .await?;
    for (position, reference) in context.iter().enumerate() {
        sqlx::query("INSERT INTO channel_context (channel, reference, position) VALUES ($1,$2,$3)")
            .bind(channel)
            .bind(reference)
            .bind(position as i32)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

// Bindings.

fn binding(row: &PgRow) -> Result<Binding, sqlx::Error> {
    Ok(Binding {
        channel: row.try_get("channel")?,
        email: row.try_get("email")?,
        session: row.try_get("session")?,
        label: row.try_get("label")?,
        purpose: row.try_get("purpose")?,
        mode: mode(row.try_get::<&str, _>("mode")?),
        at: row.try_get("at")?,
    })
}

/// Bindings.of one channel or all, of one person or everyone, oldest first.
pub(crate) async fn bindings(
    pool: &PgPool,
    channel: Option<i64>,
    email: Option<&str>,
) -> Result<Vec<Binding>, sqlx::Error> {
    sqlx::query(
        "SELECT channel, email, session, label, purpose, mode, at FROM channel_bindings \
         WHERE ($1::bigint IS NULL OR channel = $1) AND ($2::text IS NULL OR email = $2) ORDER BY at, email, session",
    )
    .bind(channel)
    .bind(email)
    .fetch_all(pool)
    .await?
    .iter()
    .map(binding)
    .collect()
}

pub(crate) async fn bind(tx: &mut Transaction<'_, Postgres>, m: &Binding) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO channel_bindings (channel, email, session, label, purpose, mode, at) VALUES ($1,$2,$3,$4,$5,$6,$7) \
         ON CONFLICT (channel, email, session) DO UPDATE SET label = EXCLUDED.label, purpose = EXCLUDED.purpose, \
         mode = EXCLUDED.mode, at = EXCLUDED.at",
    )
    .bind(m.channel)
    .bind(&m.email)
    .bind(&m.session)
    .bind(&m.label)
    .bind(&m.purpose)
    .bind(mode_word(m.mode))
    .bind(m.at)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Unbinds an agent from one channel, or from all; answers how many bindings ended.
pub(crate) async fn unbind(
    tx: &mut Transaction<'_, Postgres>,
    email: &str,
    session: &str,
    channel: Option<i64>,
) -> Result<u64, sqlx::Error> {
    let done = sqlx::query(
        "DELETE FROM channel_bindings WHERE email = $1 AND session = $2 AND ($3::bigint IS NULL OR channel = $3)",
    )
    .bind(email)
    .bind(session)
    .bind(channel)
    .execute(&mut **tx)
    .await?;
    Ok(done.rows_affected())
}

// Messages.

fn message(row: &PgRow) -> Result<Message, sqlx::Error> {
    Ok(Message {
        id: row.try_get("id")?,
        channel: row.try_get("channel")?,
        thread: row.try_get("thread")?,
        answers: row.try_get("answers")?,
        from_email: row.try_get("from_email")?,
        from_agent: row.try_get("from_agent")?,
        from_session: row.try_get("from_session")?,
        to_email: row.try_get("to_email")?,
        to_session: row.try_get("to_session")?,
        kind: kind(row.try_get::<&str, _>("kind")?),
        body: row.try_get("body")?,
        at: row.try_get("at")?,
        deliveries: Vec::new(),
    })
}

/// Fills in each message's deliveries, in one statement.
async fn with_deliveries<'e, E>(executor: E, mut messages: Vec<Message>) -> Result<Vec<Message>, sqlx::Error>
where
    E: sqlx::Executor<'e, Database = Postgres>,
{
    let ids: Vec<i64> = messages.iter().map(|m| m.id).collect();
    let rows = sqlx::query(
        "SELECT message, email, state, delivered_to, delivered_at, failure FROM channel_deliveries \
         WHERE message = ANY($1) ORDER BY message, email",
    )
    .bind(&ids)
    .fetch_all(executor)
    .await?;
    let mut by_message: HashMap<i64, Vec<Delivery>> = HashMap::new();
    for row in rows {
        by_message.entry(row.try_get("message")?).or_default().push(Delivery {
            email: row.try_get("email")?,
            state: state(row.try_get::<&str, _>("state")?),
            delivered_to: row.try_get("delivered_to")?,
            delivered_at: row.try_get("delivered_at")?,
            failure: row.try_get("failure")?,
        });
    }
    for m in &mut messages {
        m.deliveries = by_message.remove(&m.id).unwrap_or_default();
    }
    Ok(messages)
}

/// The message an idempotency key already made for this sender, if any.
pub(crate) async fn by_key(
    tx: &mut Transaction<'_, Postgres>,
    from: &str,
    key: &str,
) -> Result<Option<Message>, sqlx::Error> {
    let sql = format!("SELECT {MESSAGE_COLUMNS} FROM channel_messages WHERE from_email = $1 AND idempotency_key = $2");
    let found: Vec<Message> = sqlx::query(&sql)
        .bind(from)
        .bind(key)
        .fetch_optional(&mut **tx)
        .await?
        .as_ref()
        .map(message)
        .transpose()?
        .into_iter()
        .collect();
    Ok(with_deliveries(&mut **tx, found).await?.pop())
}

/// Inserts a message and one waiting delivery per recipient; a new thread's id is its own.
pub(crate) async fn insert(
    tx: &mut Transaction<'_, Postgres>,
    m: &NewMessage,
    recipients: &[String],
    thread: Option<i64>,
    at: DateTime<Utc>,
    key: Option<&str>,
) -> Result<Message, sqlx::Error> {
    let id: i64 = sqlx::query_scalar("SELECT nextval(pg_get_serial_sequence('channel_messages','id'))")
        .fetch_one(&mut **tx)
        .await?;
    let sql = format!(
        "INSERT INTO channel_messages (id, channel, thread, answers, from_email, from_agent, from_session, to_email, \
         to_session, kind, body, at, idempotency_key) \
         VALUES ($1, $2, COALESCE($3, $1), $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) RETURNING {MESSAGE_COLUMNS}"
    );
    let row = sqlx::query(&sql)
        .bind(id)
        .bind(m.channel)
        .bind(thread)
        .bind(m.answers)
        .bind(&m.from_email)
        .bind(&m.from_agent)
        .bind(&m.from_session)
        .bind(&m.to_email)
        .bind(&m.to_session)
        .bind(kind_word(m.kind))
        .bind(&m.body)
        .bind(at)
        .bind(key)
        .fetch_one(&mut **tx)
        .await?;
    for email in recipients {
        sqlx::query("INSERT INTO channel_deliveries (message, email) VALUES ($1, $2)")
            .bind(id)
            .bind(email)
            .execute(&mut **tx)
            .await?;
    }
    Ok(with_deliveries(&mut **tx, vec![message(&row)?]).await?.remove(0))
}

/// One message, its deliveries locked for this transaction.
pub(crate) async fn get_for_update(
    tx: &mut Transaction<'_, Postgres>,
    id: i64,
) -> Result<Option<Message>, sqlx::Error> {
    let sql = format!("SELECT {MESSAGE_COLUMNS} FROM channel_messages WHERE id = $1");
    let Some(row) = sqlx::query(&sql).bind(id).fetch_optional(&mut **tx).await? else {
        return Ok(None);
    };
    sqlx::query("SELECT 1 FROM channel_deliveries WHERE message = $1 FOR UPDATE")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(with_deliveries(&mut **tx, vec![message(&row)?]).await?.pop())
}

pub(crate) async fn get(pool: &PgPool, id: i64) -> Result<Option<Message>, sqlx::Error> {
    let sql = format!("SELECT {MESSAGE_COLUMNS} FROM channel_messages WHERE id = $1");
    let found: Vec<Message> = sqlx::query(&sql)
        .bind(id)
        .fetch_optional(pool)
        .await?
        .as_ref()
        .map(message)
        .transpose()?
        .into_iter()
        .collect();
    Ok(with_deliveries(pool, found).await?.pop())
}

/// Moves one recipient's copy of a message.
pub(crate) async fn set_delivery(
    tx: &mut Transaction<'_, Postgres>,
    message: i64,
    email: &str,
    to: ChannelDelivery,
    agent: Option<&str>,
    failure: Option<&str>,
    at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE channel_deliveries SET state = $3, delivered_to = $4, failure = $5, \
         delivered_at = CASE WHEN $3 = 'delivered' THEN $6 ELSE delivered_at END WHERE message = $1 AND email = $2",
    )
    .bind(message)
    .bind(email)
    .bind(crate::domain::state_word(to))
    .bind(agent)
    .bind(failure)
    .bind(at)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// What `list` narrows to; every field is optional.
#[derive(Debug, Clone, Default)]
pub struct MessageFilter {
    pub channel: Option<i64>,
    /// Messages from this person or with a copy for them.
    pub person: Option<String>,
    /// Only messages with a copy for this person still waiting or released (a bridge's inbox).
    pub inbox_of: Option<String>,
    pub since: Option<DateTime<Utc>>,
    pub limit: i64,
}

/// Messages, newest first, narrowed by the filter; whole threads are read with `thread`.
pub(crate) async fn list(pool: &PgPool, f: &MessageFilter) -> Result<Vec<Message>, sqlx::Error> {
    let sql = format!(
        "SELECT {MESSAGE_COLUMNS} FROM channel_messages m \
         WHERE ($1::bigint IS NULL OR channel = $1) \
           AND ($2::text IS NULL OR from_email = $2 \
                OR EXISTS (SELECT 1 FROM channel_deliveries d WHERE d.message = m.id AND d.email = $2)) \
           AND ($3::text IS NULL OR EXISTS (SELECT 1 FROM channel_deliveries d \
                WHERE d.message = m.id AND d.email = $3 AND d.state IN ('waiting','released'))) \
           AND ($4::timestamptz IS NULL OR at >= $4) \
         ORDER BY id DESC LIMIT $5"
    );
    let found: Vec<Message> = sqlx::query(&sql)
        .bind(f.channel)
        .bind(&f.person)
        .bind(&f.inbox_of)
        .bind(f.since)
        .bind(f.limit)
        .fetch_all(pool)
        .await?
        .iter()
        .map(message)
        .collect::<Result<_, _>>()?;
    with_deliveries(pool, found).await
}

pub(crate) async fn thread(pool: &PgPool, thread: i64) -> Result<Vec<Message>, sqlx::Error> {
    let sql = format!("SELECT {MESSAGE_COLUMNS} FROM channel_messages WHERE thread = $1 ORDER BY id");
    let found: Vec<Message> = sqlx::query(&sql)
        .bind(thread)
        .fetch_all(pool)
        .await?
        .iter()
        .map(message)
        .collect::<Result<_, _>>()?;
    with_deliveries(pool, found).await
}

/// Channel names by id, for showing messages and bindings.
pub(crate) async fn channel_names(pool: &PgPool, ids: &[i64]) -> Result<HashMap<i64, String>, sqlx::Error> {
    let rows = sqlx::query("SELECT id, name FROM channel_channels WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await?;
    rows.iter()
        .map(|r| Ok((r.try_get("id")?, r.try_get("name")?)))
        .collect()
}
