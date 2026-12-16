//! The channel's use cases. Each mutation runs in one transaction and records its activity entry last, immediately
//! before commit, so the event stream carries it (the architecture's event-stream rule).
use crate::domain::{self, Binding, Message, Refusal};
use crate::repo::{self, MessageFilter};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use reeve_protocol::{BindingMode, ChannelDelivery, MessageKind, Via, normalise_email};
use sqlx::{PgPool, Postgres, Transaction};
use std::collections::HashMap;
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

/// An item as the channel names it: its key as the planner writes it, and its title as it reads now.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemName {
    pub key: String,
    pub title: String,
}

/// The items messages and bindings are about, read through planning (this port is defined here, by its consumer).
#[async_trait]
pub trait ChannelItems: Send + Sync {
    /// Each key as given that names an initiative, an epic or a story; any other key is absent.
    async fn names(&self, keys: &[String]) -> Result<HashMap<String, ItemName>, String>;
}

#[derive(Debug, thiserror::Error)]
pub enum ChannelError {
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error("not found")]
    NotFound,
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    #[error("reading items: {0}")]
    Items(String),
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
    pub items: Arc<dyn ChannelItems>,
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
    /// Binds one of the caller's sessions to an item for a stated purpose; binding it again changes its purpose,
    /// label and mode.
    pub async fn bind(
        &self,
        ctx: &ChannelCtx,
        session: &str,
        label: Option<&str>,
        item: &str,
        purpose: &str,
        mode: BindingMode,
    ) -> Result<Binding, ChannelError> {
        if mode == BindingMode::Unknown {
            return Err(Refusal::Unknown("mode").into());
        }
        let item = item.trim();
        if item.is_empty() {
            return Err(Refusal::NoItem.into());
        }
        let purpose = domain::purpose(purpose)?;
        let session = domain::label(session)?;
        let label = label.map(domain::label).transpose()?;
        let Some(named) = self.names([item]).await?.remove(item) else {
            return Err(Refusal::UnknownItem(reeve_protocol::echo(item)).into());
        };
        let binding = Binding {
            email: normalise_email(&ctx.actor),
            session,
            label,
            item: named.key,
            purpose,
            mode,
            at: ctx.now,
        };
        let mut tx = self.pool.begin().await?;
        repo::bind(&mut tx, &binding).await?;
        let payload = serde_json::json!({
            "session": binding.session,
            "label": binding.label,
            "item": binding.item,
            "purpose": binding.purpose,
            "mode": repo::mode_word(mode),
        });
        self.record(&mut tx, ctx, binding.email.clone(), "bound", payload)
            .await?;
        tx.commit().await?;
        Ok(binding)
    }

    /// The items named, by the keys as given; a key that names no item is absent.
    pub async fn names<'a>(
        &self,
        items: impl IntoIterator<Item = &'a str>,
    ) -> Result<HashMap<String, ItemName>, ChannelError> {
        let mut keys: Vec<String> = items.into_iter().map(str::to_string).collect();
        keys.sort();
        keys.dedup();
        if keys.is_empty() {
            return Ok(HashMap::new());
        }
        self.items.names(&keys).await.map_err(ChannelError::Items)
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
}
