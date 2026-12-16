//! The channel's use cases. Each mutation runs in one transaction and records its activity entry last, immediately
//! before commit, so the event stream carries it (the architecture's event-stream rule).
use crate::domain::{self, Binding, Message, Refusal};
use crate::repo::{self, MessageFilter};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use reeve_protocol::{AgentState, BindingMode, ChannelDelivery, MessageKind, Via, normalise_email};
use sqlx::{PgPool, Postgres, Transaction};
use std::sync::Arc;

/// Who is acting, when, and how; the server builds it from the authenticated caller.
#[derive(Debug, Clone)]
pub struct ChannelCtx {
    pub actor: String,
    pub via: Via,
    pub now: DateTime<Utc>,
    pub is_admin: bool,
}

/// One activity entry, written by the activity context through this port (defined here, by its consumer).
#[derive(Debug, Clone)]
pub struct ChannelRecord {
    pub at: DateTime<Utc>,
    pub actor: String,
    pub via: Via,
    pub entity_key: String,
    pub action: &'static str,
    pub payload: serde_json::Value,
}

#[async_trait]
pub trait ChannelActivity: Send + Sync {
    async fn record_channel(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        rec: ChannelRecord,
    ) -> Result<(), sqlx::Error>;
}

#[derive(Debug, thiserror::Error)]
pub enum ChannelError {
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error("not found")]
    NotFound,
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// One agent in a bridge's presence report.
pub struct ReportedAgent {
    pub agent: String,
    pub kind: String,
    pub session: Option<String>,
    pub state: AgentState,
    pub item: Option<String>,
}

/// What sending answers: the message, and whether this call made it.
pub struct Sent {
    pub message: Message,
    pub created: bool,
}

/// A message to send, as the route or tool took it.
pub struct Outgoing<'a> {
    pub to: &'a str,
    pub to_session: Option<&'a str>,
    pub item: Option<&'a str>,
    pub kind: MessageKind,
    pub body: &'a str,
    pub from_agent: &'a str,
    pub from_session: Option<&'a str>,
    pub answers: Option<i64>,
    pub idempotency_key: Option<&'a str>,
}

#[derive(Clone)]
pub struct Channel {
    pub pool: PgPool,
    pub activity: Arc<dyn ChannelActivity>,
}

impl Channel {
    async fn record(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        ctx: &ChannelCtx,
        key: String,
        action: &'static str,
        payload: serde_json::Value,
    ) -> Result<(), ChannelError> {
        let rec = ChannelRecord {
            at: ctx.now,
            actor: ctx.actor.clone(),
            via: ctx.via,
            entity_key: key,
            action,
            payload,
        };
        Ok(self.activity.record_channel(tx, rec).await?)
    }

    /// Sends as the caller. An answer joins its ask's thread; a retried key answers the message it already made.
    pub async fn send(&self, ctx: &ChannelCtx, out: Outgoing<'_>) -> Result<Sent, ChannelError> {
        let from = normalise_email(&ctx.actor);
        let mut tx = self.pool.begin().await?;
        if let Some(key) = out.idempotency_key
            && let Some(message) = repo::by_key(&mut tx, &from, key).await?
        {
            return Ok(Sent { message, created: false });
        }
        let answers = match out.answers {
            Some(id) => Some(
                repo::get_for_update(&mut tx, id)
                    .await?
                    .ok_or(Refusal::UnknownMessage(id))?,
            ),
            None => None,
        };
        let new = domain::new_message(
            &from,
            out.from_agent,
            out.from_session,
            out.to,
            out.to_session,
            out.item,
            out.kind,
            out.body,
            answers.as_ref(),
        )?;
        let thread = answers.as_ref().map(|m| m.thread);
        let message = repo::insert(&mut tx, &new, thread, ctx.now, out.idempotency_key).await?;
        let payload = serde_json::json!({
            "thread": message.thread,
            "item": message.item,
            "to": message.to_email,
            "kind": repo::kind_word(message.kind),
            "from_agent": message.from_agent,
        });
        self.record(&mut tx, ctx, message.id.to_string(), "sent", payload)
            .await?;
        tx.commit().await?;
        Ok(Sent { message, created: true })
    }

    /// R1: the recipient releases a held message for their bridge.
    pub async fn release(&self, ctx: &ChannelCtx, id: i64) -> Result<Message, ChannelError> {
        let mut tx = self.pool.begin().await?;
        let mut message = repo::get_for_update(&mut tx, id).await?.ok_or(ChannelError::NotFound)?;
        domain::release(&message, &ctx.actor, ctx.is_admin)?;
        repo::set_delivery(&mut tx, id, ChannelDelivery::Released, None, None, ctx.now).await?;
        message.delivery = ChannelDelivery::Released;
        self.record(&mut tx, ctx, id.to_string(), "released", serde_json::json!({}))
            .await?;
        tx.commit().await?;
        Ok(message)
    }

    /// R1: the recipient's bridge says what became of a message.
    pub async fn report_delivery(
        &self,
        ctx: &ChannelCtx,
        id: i64,
        delivered: bool,
        agent: Option<&str>,
        failure: Option<&str>,
    ) -> Result<Message, ChannelError> {
        let agent = agent.map(domain::label).transpose()?;
        let mut tx = self.pool.begin().await?;
        let mut message = repo::get_for_update(&mut tx, id).await?.ok_or(ChannelError::NotFound)?;
        let bindings = repo::bindings(&self.pool, Some(&message.to_email)).await?;
        let mode = domain::binding_for(&message, &bindings).map(|b| b.mode);
        domain::report_delivery(&message, &ctx.actor, mode)?;
        let (to, failure) = if delivered {
            (ChannelDelivery::Delivered, None)
        } else {
            let mut why = failure.unwrap_or("not delivered").to_string();
            reeve_protocol::cut(&mut why, 300);
            (ChannelDelivery::Failed, Some(why))
        };
        repo::set_delivery(&mut tx, id, to, agent.as_deref(), failure.as_deref(), ctx.now).await?;
        message.delivery = to;
        message.delivered_to = agent.clone();
        message.failure = failure.clone();
        if delivered {
            message.delivered_at = Some(ctx.now);
        }
        let action = if delivered { "delivered" } else { "delivery_failed" };
        self.record(&mut tx, ctx, id.to_string(), action, serde_json::json!({ "agent": agent }))
            .await?;
        tx.commit().await?;
        Ok(message)
    }

    /// A person binds one of their own agents (R1): never someone else's.
    pub async fn bind(
        &self,
        ctx: &ChannelCtx,
        session: &str,
        label: Option<&str>,
        item: Option<&str>,
        mode: BindingMode,
    ) -> Result<Binding, ChannelError> {
        if mode == BindingMode::Unknown {
            return Err(Refusal::Unknown("mode").into());
        }
        let binding = Binding {
            email: normalise_email(&ctx.actor),
            session: domain::label(session)?,
            label: label.map(domain::label).transpose()?,
            item: item.map(str::to_string),
            mode,
            at: ctx.now,
        };
        let mut tx = self.pool.begin().await?;
        repo::bind(&mut tx, &binding).await?;
        let payload = serde_json::json!({ "session": binding.session, "label": binding.label, "item": binding.item, "mode": repo::mode_word(mode) });
        self.record(&mut tx, ctx, binding.email.clone(), "bound", payload)
            .await?;
        tx.commit().await?;
        Ok(binding)
    }

    pub async fn unbind(&self, ctx: &ChannelCtx, session: &str, item: Option<&str>) -> Result<(), ChannelError> {
        let email = normalise_email(&ctx.actor);
        let mut tx = self.pool.begin().await?;
        if !repo::unbind(&mut tx, &email, session, item).await? {
            return Err(ChannelError::NotFound);
        }
        let payload = serde_json::json!({ "session": session, "item": item });
        self.record(&mut tx, ctx, email, "unbound", payload).await?;
        tx.commit().await?;
        Ok(())
    }

    /// A bridge reports the caller's agents on one machine. Only changes are logged; an agent the report no longer
    /// names goes offline. Presence writes no activity entry: state changes would flood the log.
    pub async fn report_presence(
        &self,
        ctx: &ChannelCtx,
        machine: &str,
        agents: &[ReportedAgent],
    ) -> Result<(), ChannelError> {
        let email = normalise_email(&ctx.actor);
        let machine = domain::label(machine)?;
        for a in agents {
            domain::label(&a.agent)?;
            domain::label(&a.kind)?;
            a.session.as_deref().map(domain::label).transpose()?;
        }
        let mut tx = self.pool.begin().await?;
        let stored = repo::presence_of(&mut tx, &email, &machine).await?;
        let reported: Vec<(String, AgentState)> =
            agents.iter().map(|a| (a.agent.clone(), a.state)).collect();
        let changed: Vec<String> = domain::presence_changes(&stored, &reported)
            .into_iter()
            .map(|(agent, _)| agent.to_string())
            .collect();
        for a in agents {
            let moved = changed.contains(&a.agent);
            repo::upsert_presence(
                &mut tx,
                &email,
                &machine,
                &a.agent,
                &a.kind,
                a.session.as_deref(),
                a.state,
                a.item.as_deref(),
                moved,
                ctx.now,
            )
            .await?;
        }
        for gone in stored.iter().filter(|p| changed.contains(&p.agent) && !reported.iter().any(|(a, _)| a == &p.agent)) {
            repo::upsert_presence(
                &mut tx,
                &email,
                &machine,
                &gone.agent,
                &gone.kind,
                gone.session.as_deref(),
                AgentState::Offline,
                gone.item.as_deref(),
                true,
                ctx.now,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn list(&self, filter: &MessageFilter) -> Result<Vec<Message>, ChannelError> {
        Ok(repo::list(&self.pool, filter).await?)
    }

    /// A thread oldest first, with whom its unanswered asks wait on.
    pub async fn thread(&self, id: i64) -> Result<(Vec<Message>, Vec<String>), ChannelError> {
        let first = repo::get(&self.pool, id).await?.ok_or(ChannelError::NotFound)?;
        let messages = repo::thread(&self.pool, first.thread).await?;
        let waiting = domain::waiting_on(&messages);
        Ok((messages, waiting))
    }

    pub async fn bindings(&self, email: Option<&str>) -> Result<Vec<Binding>, ChannelError> {
        Ok(repo::bindings(&self.pool, email.map(normalise_email).as_deref()).await?)
    }

    pub async fn presence(&self) -> Result<Vec<domain::Presence>, ChannelError> {
        Ok(repo::all_presence(&self.pool).await?)
    }

    pub async fn presence_changes(
        &self,
        since: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<Vec<(String, String, String, AgentState, DateTime<Utc>)>, ChannelError> {
        Ok(repo::presence_changes(&self.pool, since, now).await?)
    }
}
