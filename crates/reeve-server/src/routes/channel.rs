//! The agent channel (docs/agent-channel.md): messages between team members' agents and the bindings of their sessions.
//! Everyone signed in reads the channel; a write acts as the caller, and only the recipient moves a message (R1).
use crate::{
    auth::Caller,
    error::{AppError, ok},
    extract::{ApiJson, ApiPath, ApiQuery},
    state::AppState,
};
use axum::{Json, extract::State};
use chrono::{DateTime, Utc};
use reeve_channel::{ChannelCtx, Message, MessageFilter, Outgoing};
use reeve_identity::Role;
use reeve_protocol::*;
use serde::Deserialize;
use std::collections::HashMap;
use utoipa_axum::{router::OpenApiRouter, routes};

const MAX_LIST: i64 = 500;

fn ctx(c: &Caller) -> ChannelCtx {
    let acting = c.ctx();
    ChannelCtx {
        actor: acting.actor,
        via: acting.via,
        now: acting.now,
        is_admin: c.0.role == Role::Admin,
    }
}

/// Titles by item key, as `Channel::names` reads them.
type Titles = HashMap<String, String>;

async fn titles<'a>(s: &AppState, items: impl IntoIterator<Item = &'a str>) -> Result<Titles, AppError> {
    Ok(s.channel
        .names(items)
        .await?
        .into_iter()
        .map(|(given, name)| (given, name.title))
        .collect())
}

async fn messages(s: &AppState, all: Vec<Message>) -> Result<Vec<ChannelMessageDto>, AppError> {
    let t = titles(s, all.iter().filter_map(|m| m.item.as_deref())).await?;
    Ok(all.into_iter().map(|m| dto(m, &t)).collect())
}

async fn one(s: &AppState, m: Message) -> Result<ChannelMessageDto, AppError> {
    Ok(messages(s, vec![m]).await?.remove(0))
}

fn dto(m: Message, titles: &Titles) -> ChannelMessageDto {
    ChannelMessageDto {
        id: m.id,
        thread: m.thread,
        answers: m.answers,
        item_title: m.item.as_ref().and_then(|i| titles.get(i).cloned()),
        item: m.item,
        from: m.from_email,
        from_agent: m.from_agent,
        from_session: m.from_session,
        to: m.to_email,
        to_session: m.to_session,
        kind: m.kind,
        body: m.body,
        at: m.at,
        delivery: m.delivery,
        delivered_to: m.delivered_to,
        delivered_at: m.delivered_at,
        failure: m.failure,
    }
}

#[utoipa::path(post, path = "/channel/messages", request_body = SendMessage, responses((status = 200, body = Response<ChannelMessageDto>)))]
async fn send(
    State(s): State<AppState>,
    c: Caller,
    ApiJson(b): ApiJson<SendMessage>,
) -> Result<Json<Response<ChannelMessageDto>>, AppError> {
    // A recipient nobody can sign in as would hold messages no one reads; an answer goes to its ask's sender, who was
    // checked when they sent it.
    if b.answers.is_none() && !c.policy().is_allowed(&b.to) {
        return Err(AppError::Validation(format!(
            "{} is not an allowed user",
            crate::text::echo(&normalise_email(&b.to))
        )));
    }
    let sent = s
        .channel
        .send(
            &ctx(&c),
            Outgoing {
                to: &b.to,
                to_session: b.to_session.as_deref(),
                item: b.item.as_deref(),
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
    /// Only messages about this item.
    pub item: Option<String>,
    /// Only messages from or to this person.
    pub person: Option<String>,
    /// Only the caller's messages still to be delivered (a bridge's inbox).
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
    let filter = MessageFilter {
        item: q.item,
        person: q.person.as_deref().map(normalise_email),
        inbox_of: q.inbox.then(|| normalise_email(&c.0.email)),
        since: q.since,
        limit: q.limit.unwrap_or(MAX_LIST).clamp(1, MAX_LIST),
    };
    let all = s.channel.list(&filter).await?;
    Ok(ok(messages(&s, all).await?))
}

#[utoipa::path(get, path = "/channel/threads/{id}", params(("id" = i64, Path)), responses((status = 200, body = Response<ChannelThreadDto>)))]
async fn thread(
    State(s): State<AppState>,
    _c: Caller,
    ApiPath(id): ApiPath<i64>,
) -> Result<Json<Response<ChannelThreadDto>>, AppError> {
    let (messages, waiting_on) = s.channel.thread(id).await?;
    let first = messages.first().ok_or(AppError::NotFound)?;
    let (thread, item) = (first.thread, first.item.clone());
    let messages = self::messages(&s, messages).await?;
    Ok(ok(ChannelThreadDto {
        thread,
        item_title: messages.first().and_then(|m| m.item_title.clone()),
        item,
        waiting_on,
        messages,
    }))
}

#[utoipa::path(post, path = "/channel/messages/{id}/release", params(("id" = i64, Path)), responses((status = 200, body = Response<ChannelMessageDto>)))]
async fn release(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(id): ApiPath<i64>,
) -> Result<Json<Response<ChannelMessageDto>>, AppError> {
    let released = s.channel.release(&ctx(&c), id).await?;
    Ok(ok(one(&s, released).await?))
}

#[utoipa::path(post, path = "/channel/messages/{id}/delivery", params(("id" = i64, Path)), request_body = ReportDelivery, responses((status = 200, body = Response<ChannelMessageDto>)))]
async fn delivery(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(id): ApiPath<i64>,
    ApiJson(b): ApiJson<ReportDelivery>,
) -> Result<Json<Response<ChannelMessageDto>>, AppError> {
    let message = s
        .channel
        .report_delivery(&ctx(&c), id, b.delivered, b.agent.as_deref(), b.failure.as_deref())
        .await?;
    Ok(ok(one(&s, message).await?))
}

async fn binding_dtos(s: &AppState, all: Vec<reeve_channel::Binding>) -> Result<Vec<ChannelBindingDto>, AppError> {
    let t = titles(s, all.iter().map(|b| b.item.as_str())).await?;
    Ok(all
        .into_iter()
        .map(|b| ChannelBindingDto {
            person: b.email,
            session: b.session,
            label: b.label,
            item_title: t.get(&b.item).cloned(),
            item: b.item,
            purpose: b.purpose,
            mode: b.mode,
            at: b.at,
        })
        .collect())
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct BindingsQuery {
    /// One person's bindings; everyone's without it.
    pub person: Option<String>,
}

#[utoipa::path(get, path = "/channel/bindings", params(BindingsQuery), responses((status = 200, body = Response<Vec<ChannelBindingDto>>)))]
async fn bindings(
    State(s): State<AppState>,
    _c: Caller,
    ApiQuery(q): ApiQuery<BindingsQuery>,
) -> Result<Json<Response<Vec<ChannelBindingDto>>>, AppError> {
    let all = s.channel.bindings(q.person.as_deref()).await?;
    Ok(ok(binding_dtos(&s, all).await?))
}

#[utoipa::path(post, path = "/channel/bindings", request_body = BindAgent, responses((status = 200, body = Response<ChannelBindingDto>)))]
async fn bind(
    State(s): State<AppState>,
    c: Caller,
    ApiJson(b): ApiJson<BindAgent>,
) -> Result<Json<Response<ChannelBindingDto>>, AppError> {
    let bound = s
        .channel
        .bind(&ctx(&c), &b.session, b.label.as_deref(), &b.item, &b.purpose, b.mode)
        .await?;
    Ok(ok(binding_dtos(&s, vec![bound]).await?.remove(0)))
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct UnbindQuery {
    pub session: String,
    /// One item's binding; every binding of the session without it.
    pub item: Option<String>,
}

#[utoipa::path(delete, path = "/channel/bindings", params(UnbindQuery), responses((status = 200, body = Response<Vec<ChannelBindingDto>>)))]
async fn unbind(
    State(s): State<AppState>,
    c: Caller,
    ApiQuery(q): ApiQuery<UnbindQuery>,
) -> Result<Json<Response<Vec<ChannelBindingDto>>>, AppError> {
    s.channel.unbind(&ctx(&c), &q.session, q.item.as_deref()).await?;
    let mine = s.channel.bindings(Some(&c.0.email)).await?;
    Ok(ok(binding_dtos(&s, mine).await?))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(send, list))
        .routes(routes!(thread))
        .routes(routes!(release))
        .routes(routes!(delivery))
        .routes(routes!(bindings, bind, unbind))
}
