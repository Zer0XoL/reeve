//! The channel's tables. Mutations take the caller's transaction, so a message and its activity entry commit
//! together; reads take the pool.
use crate::domain::{Binding, Message, NewMessage, Presence};
use chrono::{DateTime, Duration, Utc};
use reeve_protocol::{AgentState, BindingMode, ChannelDelivery, MessageKind};
use sqlx::{PgPool, Postgres, Row, Transaction, postgres::PgRow};

const MESSAGE_COLUMNS: &str = "id, thread, answers, item, from_email, from_agent, from_session, to_email, to_session, kind, body, at, \
     delivery, delivered_to, delivered_at, failure";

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

fn delivery(s: &str) -> ChannelDelivery {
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
        _ => BindingMode::Unknown,
    }
}

pub(crate) fn mode_word(m: BindingMode) -> &'static str {
    match m {
        BindingMode::Auto => "auto",
        _ => "hold",
    }
}

fn state(s: &str) -> AgentState {
    match s {
        "idle" => AgentState::Idle,
        "working" => AgentState::Working,
        "blocked" => AgentState::Blocked,
        "done" => AgentState::Done,
        "offline" => AgentState::Offline,
        _ => AgentState::Unknown,
    }
}

pub(crate) fn state_word(s: AgentState) -> &'static str {
    match s {
        AgentState::Idle => "idle",
        AgentState::Working => "working",
        AgentState::Blocked => "blocked",
        AgentState::Done => "done",
        AgentState::Offline => "offline",
        AgentState::Unknown => "unknown",
    }
}

fn message(row: &PgRow) -> Result<Message, sqlx::Error> {
    Ok(Message {
        id: row.try_get("id")?,
        thread: row.try_get("thread")?,
        answers: row.try_get("answers")?,
        item: row.try_get("item")?,
        from_email: row.try_get("from_email")?,
        from_agent: row.try_get("from_agent")?,
        from_session: row.try_get("from_session")?,
        to_email: row.try_get("to_email")?,
        to_session: row.try_get("to_session")?,
        kind: kind(row.try_get::<&str, _>("kind")?),
        body: row.try_get("body")?,
        at: row.try_get("at")?,
        delivery: delivery(row.try_get::<&str, _>("delivery")?),
        delivered_to: row.try_get("delivered_to")?,
        delivered_at: row.try_get("delivered_at")?,
        failure: row.try_get("failure")?,
    })
}

/// The message an idempotency key already made for this sender, if any.
pub(crate) async fn by_key(
    tx: &mut Transaction<'_, Postgres>,
    from: &str,
    key: &str,
) -> Result<Option<Message>, sqlx::Error> {
    let sql = format!(
        "SELECT {MESSAGE_COLUMNS} FROM channel_messages WHERE from_email = $1 AND idempotency_key = $2"
    );
    sqlx::query(&sql)
        .bind(from)
        .bind(key)
        .fetch_optional(&mut **tx)
        .await?
        .as_ref()
        .map(message)
        .transpose()
}

/// Inserts a message; a new thread's id is its own.
pub(crate) async fn insert(
    tx: &mut Transaction<'_, Postgres>,
    m: &NewMessage,
    thread: Option<i64>,
    at: DateTime<Utc>,
    key: Option<&str>,
) -> Result<Message, sqlx::Error> {
    let id: i64 = sqlx::query_scalar("SELECT nextval(pg_get_serial_sequence('channel_messages','id'))")
        .fetch_one(&mut **tx)
        .await?;
    let sql = format!(
        "INSERT INTO channel_messages (id, thread, answers, item, from_email, from_agent, to_email, to_session, kind, \
         body, at, idempotency_key, from_session) VALUES ($12, COALESCE($1, $12), $2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$13) \
         RETURNING {MESSAGE_COLUMNS}"
    );
    let row = sqlx::query(&sql)
        .bind(thread)
        .bind(m.answers)
        .bind(&m.item)
        .bind(&m.from_email)
        .bind(&m.from_agent)
        .bind(&m.to_email)
        .bind(&m.to_session)
        .bind(kind_word(m.kind))
        .bind(&m.body)
        .bind(at)
        .bind(key)
        .bind(id)
        .bind(&m.from_session)
        .fetch_one(&mut **tx)
        .await?;
    message(&row)
}

pub(crate) async fn get_for_update(
    tx: &mut Transaction<'_, Postgres>,
    id: i64,
) -> Result<Option<Message>, sqlx::Error> {
    let sql = format!("SELECT {MESSAGE_COLUMNS} FROM channel_messages WHERE id = $1 FOR UPDATE");
    sqlx::query(&sql)
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .as_ref()
        .map(message)
        .transpose()
}

pub(crate) async fn get(pool: &PgPool, id: i64) -> Result<Option<Message>, sqlx::Error> {
    let sql = format!("SELECT {MESSAGE_COLUMNS} FROM channel_messages WHERE id = $1");
    sqlx::query(&sql)
        .bind(id)
        .fetch_optional(pool)
        .await?
        .as_ref()
        .map(message)
        .transpose()
}

pub(crate) async fn set_delivery(
    tx: &mut Transaction<'_, Postgres>,
    id: i64,
    to: ChannelDelivery,
    agent: Option<&str>,
    failure: Option<&str>,
    at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    let word = crate::domain::state_word(to);
    sqlx::query(
        "UPDATE channel_messages SET delivery = $2, delivered_to = $3, failure = $4, \
         delivered_at = CASE WHEN $2 = 'delivered' THEN $5 ELSE delivered_at END WHERE id = $1",
    )
    .bind(id)
    .bind(word)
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
    pub item: Option<String>,
    /// Messages from or to this person.
    pub person: Option<String>,
    /// Only messages to this person that are waiting or released (a bridge's inbox).
    pub inbox_of: Option<String>,
    pub since: Option<DateTime<Utc>>,
    pub limit: i64,
}

/// Messages, newest first, narrowed by the filter; whole threads are read with `thread`.
pub(crate) async fn list(pool: &PgPool, f: &MessageFilter) -> Result<Vec<Message>, sqlx::Error> {
    let sql = format!(
        "SELECT {MESSAGE_COLUMNS} FROM channel_messages \
         WHERE ($1::text IS NULL OR item = $1) \
           AND ($2::text IS NULL OR from_email = $2 OR to_email = $2) \
           AND ($3::text IS NULL OR (to_email = $3 AND delivery IN ('waiting','released'))) \
           AND ($4::timestamptz IS NULL OR at >= $4) \
         ORDER BY id DESC LIMIT $5"
    );
    sqlx::query(&sql)
        .bind(&f.item)
        .bind(&f.person)
        .bind(&f.inbox_of)
        .bind(f.since)
        .bind(f.limit)
        .fetch_all(pool)
        .await?
        .iter()
        .map(message)
        .collect()
}

pub(crate) async fn thread(pool: &PgPool, thread: i64) -> Result<Vec<Message>, sqlx::Error> {
    let sql = format!("SELECT {MESSAGE_COLUMNS} FROM channel_messages WHERE thread = $1 ORDER BY id");
    sqlx::query(&sql)
        .bind(thread)
        .fetch_all(pool)
        .await?
        .iter()
        .map(message)
        .collect()
}

fn binding(row: &PgRow) -> Result<Binding, sqlx::Error> {
    let item: String = row.try_get("item")?;
    Ok(Binding {
        email: row.try_get("email")?,
        session: row.try_get("session")?,
        label: row.try_get("label")?,
        item: (!item.is_empty()).then_some(item),
        mode: mode(row.try_get::<&str, _>("mode")?),
        at: row.try_get("at")?,
    })
}

/// Bindings of one person, or of everyone.
pub(crate) async fn bindings(pool: &PgPool, email: Option<&str>) -> Result<Vec<Binding>, sqlx::Error> {
    sqlx::query(
        "SELECT email, session, label, item, mode, at FROM channel_bindings WHERE ($1::text IS NULL OR email = $1) \
         ORDER BY email, item, session",
    )
    .bind(email)
    .fetch_all(pool)
    .await?
    .iter()
    .map(binding)
    .collect()
}

pub(crate) async fn bind(tx: &mut Transaction<'_, Postgres>, b: &Binding) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO channel_bindings (email, session, item, mode, at, label) VALUES ($1,$2,$3,$4,$5,$6) \
         ON CONFLICT (email, item, session) DO UPDATE SET mode = EXCLUDED.mode, at = EXCLUDED.at, label = EXCLUDED.label",
    )
    .bind(&b.email)
    .bind(&b.session)
    .bind(b.item.as_deref().unwrap_or(""))
    .bind(mode_word(b.mode))
    .bind(b.at)
    .bind(&b.label)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Removes a binding; answers whether there was one.
pub(crate) async fn unbind(
    tx: &mut Transaction<'_, Postgres>,
    email: &str,
    session: &str,
    item: Option<&str>,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query("DELETE FROM channel_bindings WHERE email = $1 AND session = $2 AND item = $3")
        .bind(email)
        .bind(session)
        .bind(item.unwrap_or(""))
        .execute(&mut **tx)
        .await?;
    Ok(done.rows_affected() > 0)
}

fn presence(row: &PgRow) -> Result<Presence, sqlx::Error> {
    Ok(Presence {
        email: row.try_get("email")?,
        machine: row.try_get("machine")?,
        agent: row.try_get("agent")?,
        kind: row.try_get("kind")?,
        session: row.try_get("session")?,
        state: state(row.try_get::<&str, _>("state")?),
        item: row.try_get("item")?,
        since: row.try_get("since")?,
        seen: row.try_get("seen")?,
    })
}

pub(crate) async fn presence_of(
    tx: &mut Transaction<'_, Postgres>,
    email: &str,
    machine: &str,
) -> Result<Vec<Presence>, sqlx::Error> {
    sqlx::query(
        "SELECT email, machine, agent, kind, session, state, item, since, seen FROM channel_presence \
         WHERE email = $1 AND machine = $2 FOR UPDATE",
    )
    .bind(email)
    .bind(machine)
    .fetch_all(&mut **tx)
    .await?
    .iter()
    .map(presence)
    .collect()
}

pub(crate) async fn all_presence(pool: &PgPool) -> Result<Vec<Presence>, sqlx::Error> {
    sqlx::query(
        "SELECT email, machine, agent, kind, session, state, item, since, seen FROM channel_presence \
         ORDER BY email, machine, agent",
    )
    .fetch_all(pool)
    .await?
    .iter()
    .map(presence)
    .collect()
}

/// Writes one agent's report: `changed` moves `since` and logs the change; every report moves `seen`.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn upsert_presence(
    tx: &mut Transaction<'_, Postgres>,
    email: &str,
    machine: &str,
    agent: &str,
    kind: &str,
    session: Option<&str>,
    to: AgentState,
    item: Option<&str>,
    changed: bool,
    at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO channel_presence (email, machine, agent, kind, state, item, since, seen, session) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$7,$9) ON CONFLICT (email, machine, agent) DO UPDATE SET \
         kind = EXCLUDED.kind, session = EXCLUDED.session, state = EXCLUDED.state, item = EXCLUDED.item, seen = EXCLUDED.seen, \
         since = CASE WHEN $8 THEN EXCLUDED.since ELSE channel_presence.since END",
    )
    .bind(email)
    .bind(machine)
    .bind(agent)
    .bind(kind)
    .bind(state_word(to))
    .bind(item)
    .bind(at)
    .bind(changed)
    .bind(session)
    .execute(&mut **tx)
    .await?;
    if changed {
        sqlx::query(
            "INSERT INTO channel_presence_changes (email, machine, agent, state, at) VALUES ($1,$2,$3,$4,$5)",
        )
        .bind(email)
        .bind(machine)
        .bind(agent)
        .bind(state_word(to))
        .bind(at)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// State changes since `since`, oldest first; changes older than 14 days are dropped on the way.
pub(crate) async fn presence_changes(
    pool: &PgPool,
    since: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<Vec<(String, String, String, AgentState, DateTime<Utc>)>, sqlx::Error> {
    sqlx::query("DELETE FROM channel_presence_changes WHERE at < $1")
        .bind(now - Duration::days(14))
        .execute(pool)
        .await?;
    let rows = sqlx::query(
        "SELECT email, machine, agent, state, at FROM channel_presence_changes WHERE at >= $1 ORDER BY id",
    )
    .bind(since)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|r| {
            Ok((
                r.try_get("email")?,
                r.try_get("machine")?,
                r.try_get("agent")?,
                state(r.try_get::<&str, _>("state")?),
                r.try_get("at")?,
            ))
        })
        .collect()
}
