//! The channel's use cases. Each mutation runs in one transaction and records its activity entry last, immediately
//! before commit, so the event stream carries it (the architecture's event-stream rule).
use crate::domain::{self, Channel as ChannelRow, Binding, Message, Refusal};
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

/// A Reeve item named in a channel's context: its key as the planner writes it, and its title as it reads now.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemName {
    pub key: String,
    pub title: String,
}

/// Reeve's items, read through planning to show a context reference's title (this port is defined here, by its
/// consumer). Context only informs: a reference that names no item is shown as written.
#[async_trait]
pub trait ChannelItems: Send + Sync {
    /// Each reference as given that names an initiative, an epic or a story; any other is absent.
    async fn names(&self, references: &[String]) -> Result<HashMap<String, ItemName>, String>;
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

/// A message to send, as the route took it.
pub struct Outgoing<'a> {
    /// The channel's name; an answer stays in its ask's channel without it.
    pub channel: Option<&'a str>,
    /// One person; everyone in the channel without it.
    pub to: Option<&'a str>,
    pub to_session: Option<&'a str>,
    pub kind: MessageKind,
    pub body: &'a str,
    pub from_agent: &'a str,
    pub from_session: Option<&'a str>,
    pub answers: Option<i64>,
    pub idempotency_key: Option<&'a str>,
}

/// An agent being bound to a channel, as the route took it.
pub struct Bind<'a> {
    pub session: &'a str,
    pub label: Option<&'a str>,
    pub purpose: &'a str,
    pub mode: BindingMode,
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

    async fn named(&self, name: &str) -> Result<ChannelRow, ChannelError> {
        let name = domain::name(name)?;
        repo::channel_named(&self.pool, &name)
            .await?
            .ok_or_else(|| Refusal::UnknownChannel(format!("#{name}")).into())
    }

    /// Opens a channel with a purpose and, for its agents to know, a context.
    pub async fn create(
        &self,
        ctx: &ChannelCtx,
        name: &str,
        purpose: &str,
        context: &[String],
    ) -> Result<ChannelRow, ChannelError> {
        let name = domain::name(name)?;
        let purpose = domain::purpose(purpose)?;
        let context = domain::context(context)?;
        let created_by = normalise_email(&ctx.actor);
        let mut tx = self.pool.begin().await?;
        let Some(id) = repo::insert_channel(&mut tx, &name, &purpose, &created_by, ctx.now).await? else {
            return Err(Refusal::NameTaken(format!("#{name}")).into());
        };
        repo::set_context(&mut tx, id, &context).await?;
        let payload = serde_json::json!({ "purpose": purpose, "context": context });
        self.record(&mut tx, ctx, name.clone(), "created", payload).await?;
        tx.commit().await?;
        Ok(ChannelRow { id, name, purpose, context, created_by, at: ctx.now })
    }

    /// Replaces a channel's context; any member of the team may, as context only informs.
    pub async fn set_context(&self, ctx: &ChannelCtx, name: &str, context: &[String]) -> Result<ChannelRow, ChannelError> {
        let mut channel = self.named(name).await?;
        let context = domain::context(context)?;
        let mut tx = self.pool.begin().await?;
        repo::set_context(&mut tx, channel.id, &context).await?;
        let payload = serde_json::json!({ "context": context });
        self.record(&mut tx, ctx, channel.name.clone(), "context_set", payload).await?;
        tx.commit().await?;
        channel.context = context;
        Ok(channel)
    }

    /// Every channel with its bindings, by name.
    pub async fn channels(&self) -> Result<Vec<(ChannelRow, Vec<Binding>)>, ChannelError> {
        let channels = repo::channels(&self.pool).await?;
        let mut bindings: HashMap<i64, Vec<Binding>> = HashMap::new();
        for m in repo::bindings(&self.pool, None, None).await? {
            bindings.entry(m.channel).or_default().push(m);
        }
        Ok(channels
            .into_iter()
            .map(|c| {
                let of = bindings.remove(&c.id).unwrap_or_default();
                (c, of)
            })
            .collect())
    }

    /// One channel with its bindings.
    pub async fn channel(&self, name: &str) -> Result<(ChannelRow, Vec<Binding>), ChannelError> {
        let channel = self.named(name).await?;
        let bindings = repo::bindings(&self.pool, Some(channel.id), None).await?;
        Ok((channel, bindings))
    }

    /// Binds one of the caller's own agents to a channel, for a stated purpose; binding it again changes its purpose,
    /// label and mode.
    pub async fn bind(&self, ctx: &ChannelCtx, name: &str, j: Bind<'_>) -> Result<Binding, ChannelError> {
        if j.mode == BindingMode::Unknown {
            return Err(Refusal::Unknown("mode").into());
        }
        let channel = self.named(name).await?;
        let binding = Binding {
            channel: channel.id,
            email: normalise_email(&ctx.actor),
            session: domain::label(j.session)?,
            label: j.label.map(domain::label).transpose()?,
            purpose: domain::purpose(j.purpose)?,
            mode: j.mode,
            at: ctx.now,
        };
        let mut tx = self.pool.begin().await?;
        repo::bind(&mut tx, &binding).await?;
        let payload = serde_json::json!({
            "person": binding.email,
            "session": binding.session,
            "label": binding.label,
            "purpose": binding.purpose,
            "mode": repo::mode_word(binding.mode),
        });
        self.record(&mut tx, ctx, channel.name, "bound", payload).await?;
        tx.commit().await?;
        Ok(binding)
    }

    /// Unbinds one of the caller's agents from a channel, or from every channel it is bound to.
    pub async fn unbind(&self, ctx: &ChannelCtx, session: &str, name: Option<&str>) -> Result<(), ChannelError> {
        let email = normalise_email(&ctx.actor);
        let channel = match name {
            Some(n) => Some(self.named(n).await?),
            None => None,
        };
        let mut tx = self.pool.begin().await?;
        if repo::unbind(&mut tx, &email, session, channel.as_ref().map(|c| c.id)).await? == 0 {
            return Err(ChannelError::NotFound);
        }
        let key = channel.map_or_else(|| "*".to_string(), |c| c.name);
        let payload = serde_json::json!({ "person": email, "session": session });
        self.record(&mut tx, ctx, key, "unbound", payload).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Bindings to one channel or all, of one person or everyone.
    pub async fn bindings(&self, name: Option<&str>, email: Option<&str>) -> Result<Vec<Binding>, ChannelError> {
        let channel = match name {
            Some(n) => Some(self.named(n).await?.id),
            None => None,
        };
        let email = email.map(normalise_email);
        Ok(repo::bindings(&self.pool, channel, email.as_deref()).await?)
    }

    /// Sends as the caller, to one person or to everyone in the channel. An answer joins its ask's thread and goes to
    /// the asking session; a retried key answers the message it already made.
    pub async fn send(&self, ctx: &ChannelCtx, out: Outgoing<'_>) -> Result<Sent, ChannelError> {
        let from = normalise_email(&ctx.actor);
        let channel = match out.channel {
            Some(n) => Some(self.named(n).await?.id),
            None => None,
        };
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
            channel,
            out.to,
            out.to_session,
            out.kind,
            out.body,
            answers.as_ref(),
        )?;
        let bound = repo::bindings(&self.pool, Some(new.channel), None).await?;
        let recipients = domain::recipients(&new, &bound)?;
        let thread = answers.as_ref().map(|m| m.thread);
        let message = repo::insert(&mut tx, &new, &recipients, thread, ctx.now, out.idempotency_key).await?;
        let payload = serde_json::json!({
            "channel": message.channel,
            "thread": message.thread,
            "to": message.to_email,
            "recipients": recipients,
            "kind": repo::kind_word(message.kind),
            "from_agent": message.from_agent,
        });
        self.record(&mut tx, ctx, message.id.to_string(), "sent", payload)
            .await?;
        tx.commit().await?;
        Ok(Sent { message, created: true })
    }

    /// R1: a recipient releases their own held copy for their bridge; an admin may name another recipient.
    pub async fn release(&self, ctx: &ChannelCtx, id: i64, recipient: Option<&str>) -> Result<Message, ChannelError> {
        let recipient = normalise_email(recipient.unwrap_or(&ctx.actor));
        let mut tx = self.pool.begin().await?;
        let mut message = repo::get_for_update(&mut tx, id).await?.ok_or(ChannelError::NotFound)?;
        domain::release(&message, &recipient, &ctx.actor, ctx.is_admin)?;
        repo::set_delivery(&mut tx, id, &recipient, ChannelDelivery::Released, None, None, ctx.now).await?;
        if let Some(d) = message.deliveries.iter_mut().find(|d| d.email == recipient) {
            d.state = ChannelDelivery::Released;
        }
        self.record(&mut tx, ctx, id.to_string(), "released", serde_json::json!({ "recipient": recipient }))
            .await?;
        tx.commit().await?;
        Ok(message)
    }

    /// R1: a recipient's bridge or hook says what became of their copy.
    pub async fn report_delivery(
        &self,
        ctx: &ChannelCtx,
        id: i64,
        delivered: bool,
        agent: Option<&str>,
        failure: Option<&str>,
    ) -> Result<Message, ChannelError> {
        let me = normalise_email(&ctx.actor);
        let agent = agent.map(domain::label).transpose()?;
        let mut tx = self.pool.begin().await?;
        let mut message = repo::get_for_update(&mut tx, id).await?.ok_or(ChannelError::NotFound)?;
        let mine = repo::bindings(&self.pool, None, Some(&me)).await?;
        let mode = domain::binding_for(&message, &me, &mine).map(|m| m.mode);
        domain::report_delivery(&message, &me, mode)?;
        let (to, failure) = if delivered {
            (ChannelDelivery::Delivered, None)
        } else {
            let mut why = failure.unwrap_or("not delivered").to_string();
            reeve_protocol::cut(&mut why, 300);
            (ChannelDelivery::Failed, Some(why))
        };
        repo::set_delivery(&mut tx, id, &me, to, agent.as_deref(), failure.as_deref(), ctx.now).await?;
        if let Some(d) = message.deliveries.iter_mut().find(|d| d.email == me) {
            d.state = to;
            d.delivered_to = agent.clone();
            d.failure = failure.clone();
            if delivered {
                d.delivered_at = Some(ctx.now);
            }
        }
        let action = if delivered { "delivered" } else { "delivery_failed" };
        self.record(&mut tx, ctx, id.to_string(), action, serde_json::json!({ "recipient": me, "agent": agent }))
            .await?;
        tx.commit().await?;
        Ok(message)
    }

    /// Messages, newest first, in one channel or all.
    pub async fn list(&self, name: Option<&str>, mut filter: MessageFilter) -> Result<Vec<Message>, ChannelError> {
        if let Some(n) = name {
            filter.channel = Some(self.named(n).await?.id);
        }
        Ok(repo::list(&self.pool, &filter).await?)
    }

    /// A thread oldest first, its channel's name, and whom its unanswered asks wait on.
    pub async fn thread(&self, id: i64) -> Result<(Vec<Message>, String, Vec<String>), ChannelError> {
        let first = repo::get(&self.pool, id).await?.ok_or(ChannelError::NotFound)?;
        let messages = repo::thread(&self.pool, first.thread).await?;
        let name = repo::channel_names(&self.pool, &[first.channel])
            .await?
            .remove(&first.channel)
            .unwrap_or_default();
        let waiting = domain::waiting_on(&messages, &name);
        Ok((messages, name, waiting))
    }

    /// Channel names by id.
    pub async fn names(&self, ids: &[i64]) -> Result<HashMap<i64, String>, ChannelError> {
        Ok(repo::channel_names(&self.pool, ids).await?)
    }

    /// The Reeve items a context names, by reference as written; other references are absent.
    pub async fn items(&self, references: &[String]) -> Result<HashMap<String, ItemName>, ChannelError> {
        if references.is_empty() {
            return Ok(HashMap::new());
        }
        self.items.names(references).await.map_err(ChannelError::Items)
    }
}
