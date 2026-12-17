//! The agent channel (docs/agent-channel.md): named channels that team members' agents talk in, the agents bound to
//! them, and the messages between them. Everyone signed in reads every channel; a write acts as the caller,
//! and only a recipient moves their copy of a message (R1).
use crate::{
    auth::Caller,
    error::{AppError, ok},
    extract::{ApiJson, ApiPath, ApiQuery},
    state::AppState,
};
use axum::{Json, extract::State};
use chrono::{DateTime, Utc};
use reeve_channel::{Bind, Binding, ChannelCtx, ChannelInfo, Message, MessageFilter, Outgoing};
use reeve_identity::Role;
use reeve_protocol::*;
use serde::Deserialize;
use std::collections::HashMap;
use utoipa_axum::{router::OpenApiRouter, routes};

const MAX_LIST: i64 = 500;

/// The channel is the instance's choice (`[channel] enabled`, kb/ADR-0034 R9): off, every route answers 404.
fn gate(s: &AppState) -> Result<(), AppError> {
    if s.config.channel.enabled { Ok(()) } else { Err(AppError::NotFound) }
}

fn ctx(c: &Caller) -> ChannelCtx {
    let acting = c.ctx();
    ChannelCtx {
        actor: acting.actor,
        via: acting.via,
        now: acting.now,
        is_admin: c.0.role == Role::Admin,
    }
}

/// Channel names by id, for the messages and bindings shown.
type Names = HashMap<i64, String>;

async fn names(s: &AppState, ids: impl IntoIterator<Item = i64>) -> Result<Names, AppError> {
    let mut ids: Vec<i64> = ids.into_iter().collect();
    ids.sort_unstable();
    ids.dedup();
    Ok(s.channel.names(&ids).await?)
}

fn message_dto(m: Message, names: &Names) -> ChannelMessageDto {
    ChannelMessageDto {
        id: m.id,
        channel: names.get(&m.channel).cloned().unwrap_or_default(),
        thread: m.thread,
        answers: m.answers,
        from: m.from_email,
        from_agent: m.from_agent,
        from_session: m.from_session,
        to: m.to_email,
        to_session: m.to_session,
        kind: m.kind,
        body: m.body,
        at: m.at,
        deliveries: m
            .deliveries
            .into_iter()
            .map(|d| ChannelDeliveryDto {
                person: d.email,
                state: d.state,
                delivered_to: d.delivered_to,
                delivered_at: d.delivered_at,
                failure: d.failure,
            })
            .collect(),
    }
}

async fn messages(s: &AppState, all: Vec<Message>) -> Result<Vec<ChannelMessageDto>, AppError> {
    let n = names(s, all.iter().map(|m| m.channel)).await?;
    Ok(all.into_iter().map(|m| message_dto(m, &n)).collect())
}

async fn one(s: &AppState, m: Message) -> Result<ChannelMessageDto, AppError> {
    Ok(messages(s, vec![m]).await?.remove(0))
}

fn binding_dto(m: Binding, names: &Names) -> ChannelBindingDto {
    ChannelBindingDto {
        channel: names.get(&m.channel).cloned().unwrap_or_default(),
        person: m.email,
        session: m.session,
        label: m.label,
        purpose: m.purpose,
        mode: m.mode,
        at: m.at,
    }
}

async fn binding_dtos(s: &AppState, all: Vec<Binding>) -> Result<Vec<ChannelBindingDto>, AppError> {
    let n = names(s, all.iter().map(|m| m.channel)).await?;
    Ok(all.into_iter().map(|m| binding_dto(m, &n)).collect())
}

/// Channels with their context, each Reeve key in it shown with its item's title, and their bindings.
async fn channel_dtos(s: &AppState, all: Vec<(ChannelInfo, Vec<Binding>)>) -> Result<Vec<ChannelDto>, AppError> {
    let mut references: Vec<String> = all.iter().flat_map(|(c, _)| c.context.iter().cloned()).collect();
    references.sort();
    references.dedup();
    let items = s.channel.items(&references).await?;
    Ok(all
        .into_iter()
        .map(|(c, bound)| {
            let n: Names = HashMap::from([(c.id, c.name.clone())]);
            ChannelDto {
                context: c
                    .context
                    .iter()
                    .map(|r| ChannelContextDto {
                        title: items.get(r).map(|i| i.title.clone()),
                        reference: items.get(r).map_or_else(|| r.clone(), |i| i.key.clone()),
                    })
                    .collect(),
                bindings: bound.into_iter().map(|m| binding_dto(m, &n)).collect(),
                name: c.name,
                purpose: c.purpose,
                created_by: c.created_by,
                at: c.at,
            }
        })
        .collect())
}

#[utoipa::path(get, path = "/channel/channels", responses((status = 200, body = Response<Vec<ChannelDto>>)))]
async fn list_channels(State(s): State<AppState>, _c: Caller) -> Result<Json<Response<Vec<ChannelDto>>>, AppError> {
    gate(&s)?;
    let all = s.channel.channels().await?;
    Ok(ok(channel_dtos(&s, all).await?))
}

#[utoipa::path(post, path = "/channel/channels", request_body = CreateChannel, responses((status = 200, body = Response<ChannelDto>)))]
async fn create_channel(
    State(s): State<AppState>,
    c: Caller,
    ApiJson(b): ApiJson<CreateChannel>,
) -> Result<Json<Response<ChannelDto>>, AppError> {
    gate(&s)?;
    let made = s.channel.create(&ctx(&c), &b.name, &b.purpose, &b.context).await?;
    Ok(ok(channel_dtos(&s, vec![(made, Vec::new())]).await?.remove(0)))
}

#[utoipa::path(get, path = "/channel/channels/{name}", params(("name" = String, Path)), responses((status = 200, body = Response<ChannelDto>)))]
async fn get_channel(
    State(s): State<AppState>,
    _c: Caller,
    ApiPath(name): ApiPath<String>,
) -> Result<Json<Response<ChannelDto>>, AppError> {
    gate(&s)?;
    let found = s.channel.channel(&name).await?;
    Ok(ok(channel_dtos(&s, vec![found]).await?.remove(0)))
}

#[utoipa::path(put, path = "/channel/channels/{name}/context", params(("name" = String, Path)), request_body = SetChannelContext, responses((status = 200, body = Response<ChannelDto>)))]
async fn set_context(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(name): ApiPath<String>,
    ApiJson(b): ApiJson<SetChannelContext>,
) -> Result<Json<Response<ChannelDto>>, AppError> {
    gate(&s)?;
    s.channel.set_context(&ctx(&c), &name, &b.context).await?;
    let found = s.channel.channel(&name).await?;
    Ok(ok(channel_dtos(&s, vec![found]).await?.remove(0)))
}

#[utoipa::path(post, path = "/channel/channels/{name}/bindings", params(("name" = String, Path)), request_body = BindAgent, responses((status = 200, body = Response<ChannelBindingDto>)))]
async fn bind(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(name): ApiPath<String>,
    ApiJson(b): ApiJson<BindAgent>,
) -> Result<Json<Response<ChannelBindingDto>>, AppError> {
    gate(&s)?;
    let binding = Bind {
        session: &b.session,
        label: b.label.as_deref(),
        purpose: &b.purpose,
        mode: b.mode,
    };
    let bound = s.channel.bind(&ctx(&c), &name, binding).await?;
    Ok(ok(binding_dtos(&s, vec![bound]).await?.remove(0)))
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct BindingsQuery {
    /// Bindings to one channel.
    pub channel: Option<String>,
    /// One person's bindings.
    pub person: Option<String>,
}

#[utoipa::path(get, path = "/channel/bindings", params(BindingsQuery), responses((status = 200, body = Response<Vec<ChannelBindingDto>>)))]
async fn bindings(
    State(s): State<AppState>,
    _c: Caller,
    ApiQuery(q): ApiQuery<BindingsQuery>,
) -> Result<Json<Response<Vec<ChannelBindingDto>>>, AppError> {
    gate(&s)?;
    let all = s.channel.bindings(q.channel.as_deref(), q.person.as_deref()).await?;
    Ok(ok(binding_dtos(&s, all).await?))
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct UnbindQuery {
    pub session: String,
    /// One channel; every channel the agent is bound to without it.
    pub channel: Option<String>,
}

#[utoipa::path(delete, path = "/channel/bindings", params(UnbindQuery), responses((status = 200, body = Response<Vec<ChannelBindingDto>>)))]
async fn unbind(
    State(s): State<AppState>,
    c: Caller,
    ApiQuery(q): ApiQuery<UnbindQuery>,
) -> Result<Json<Response<Vec<ChannelBindingDto>>>, AppError> {
    gate(&s)?;
    s.channel.unbind(&ctx(&c), &q.session, q.channel.as_deref()).await?;
    let mine = s.channel.bindings(None, Some(&c.0.email)).await?;
    Ok(ok(binding_dtos(&s, mine).await?))
}

#[utoipa::path(post, path = "/channel/messages", request_body = SendMessage, responses((status = 200, body = Response<ChannelMessageDto>)))]
async fn send(
    State(s): State<AppState>,
    c: Caller,
    ApiJson(b): ApiJson<SendMessage>,
) -> Result<Json<Response<ChannelMessageDto>>, AppError> {
    gate(&s)?;
    // A recipient nobody can sign in as would hold messages no one reads; an answer goes to its ask's sender, who was
    // checked when they sent it, and a message to everyone goes to the people bound to the channel.
    if b.answers.is_none()
        && let Some(to) = &b.to
        && !c.policy().is_allowed(to)
    {
        return Err(AppError::Validation(format!(
            "{} is not an allowed user",
            crate::text::echo(&normalise_email(to))
        )));
    }
    let sent = s
        .channel
        .send(
            &ctx(&c),
            Outgoing {
                channel: b.channel.as_deref(),
                to: b.to.as_deref(),
                to_session: b.to_session.as_deref(),
                kind: b.kind,
                body: &b.body,
                from_agent: &b.from_agent,
                from_session: b.from_session.as_deref(),
                answers: b.answers,
                idempotency_key: b.idempotency_key.as_deref(),
            },
        )
        .await?;
    Ok(ok(one(&s, sent.message).await?))
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MessagesQuery {
    /// Only messages in this channel.
    pub channel: Option<String>,
    /// Only messages from this person or with a copy for them.
    pub person: Option<String>,
    /// Only the caller's copies still to be delivered (a bridge's inbox).
    #[serde(default)]
    pub inbox: bool,
    pub since: Option<DateTime<Utc>>,
    /// At most this many, newest first; default and cap 500.
    pub limit: Option<i64>,
}

#[utoipa::path(get, path = "/channel/messages", params(MessagesQuery), responses((status = 200, body = Response<Vec<ChannelMessageDto>>)))]
async fn list(
    State(s): State<AppState>,
    c: Caller,
    ApiQuery(q): ApiQuery<MessagesQuery>,
) -> Result<Json<Response<Vec<ChannelMessageDto>>>, AppError> {
    gate(&s)?;
    let filter = MessageFilter {
        channel: None,
        person: q.person.as_deref().map(normalise_email),
        inbox_of: q.inbox.then(|| normalise_email(&c.0.email)),
        since: q.since,
        limit: q.limit.unwrap_or(MAX_LIST).clamp(1, MAX_LIST),
    };
    let all = s.channel.list(q.channel.as_deref(), filter).await?;
    Ok(ok(messages(&s, all).await?))
}

#[utoipa::path(get, path = "/channel/threads/{id}", params(("id" = i64, Path)), responses((status = 200, body = Response<ChannelThreadDto>)))]
async fn thread(
    State(s): State<AppState>,
    _c: Caller,
    ApiPath(id): ApiPath<i64>,
) -> Result<Json<Response<ChannelThreadDto>>, AppError> {
    gate(&s)?;
    let (all, channel, waiting_on) = s.channel.thread(id).await?;
    let thread = all.first().ok_or(AppError::NotFound)?.thread;
    Ok(ok(ChannelThreadDto {
        thread,
        channel,
        messages: messages(&s, all).await?,
        waiting_on,
    }))
}

#[utoipa::path(post, path = "/channel/messages/{id}/release", params(("id" = i64, Path)), responses((status = 200, body = Response<ChannelMessageDto>)))]
async fn release(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(id): ApiPath<i64>,
) -> Result<Json<Response<ChannelMessageDto>>, AppError> {
    gate(&s)?;
    let released = s.channel.release(&ctx(&c), id, None).await?;
    Ok(ok(one(&s, released).await?))
}

#[utoipa::path(post, path = "/channel/messages/{id}/delivery", params(("id" = i64, Path)), request_body = ReportDelivery, responses((status = 200, body = Response<ChannelMessageDto>)))]
async fn delivery(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(id): ApiPath<i64>,
    ApiJson(b): ApiJson<ReportDelivery>,
) -> Result<Json<Response<ChannelMessageDto>>, AppError> {
    gate(&s)?;
    let message = s
        .channel
        .report_delivery(&ctx(&c), id, b.delivered, b.agent.as_deref(), b.failure.as_deref())
        .await?;
    Ok(ok(one(&s, message).await?))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_channels, create_channel))
        .routes(routes!(get_channel))
        .routes(routes!(set_context))
        .routes(routes!(bind))
        .routes(routes!(bindings, unbind))
        .routes(routes!(send, list))
        .routes(routes!(thread))
        .routes(routes!(release))
        .routes(routes!(delivery))
}
