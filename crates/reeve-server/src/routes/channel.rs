//! The agent channel (docs/agent-channel.md): messages between team members' agents, bindings and presence.
//! Everyone signed in reads the channel; a write acts as the caller, and only the recipient moves a message (R1).
use crate::{
    auth::Caller,
    error::{AppError, ok},
    extract::{ApiJson, ApiPath, ApiQuery},
    state::AppState,
};
use axum::{Json, extract::State};
use chrono::{DateTime, Duration, Utc};
use reeve_channel::{ChannelCtx, Message, MessageFilter, Outgoing, ReportedAgent};
use reeve_identity::Role;
use reeve_protocol::*;
use serde::Deserialize;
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

fn dto(m: Message) -> ChannelMessageDto {
    ChannelMessageDto {
        id: m.id,
        thread: m.thread,
        answers: m.answers,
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
    Ok(ok(dto(sent.message)))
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
    Ok(ok(s.channel.list(&filter).await?.into_iter().map(dto).collect()))
}

#[utoipa::path(get, path = "/channel/threads/{id}", params(("id" = i64, Path)), responses((status = 200, body = Response<ChannelThreadDto>)))]
async fn thread(
    State(s): State<AppState>,
    _c: Caller,
    ApiPath(id): ApiPath<i64>,
) -> Result<Json<Response<ChannelThreadDto>>, AppError> {
    let (messages, waiting_on) = s.channel.thread(id).await?;
    let first = messages.first().ok_or(AppError::NotFound)?;
    Ok(ok(ChannelThreadDto {
        thread: first.thread,
        item: first.item.clone(),
        waiting_on,
        messages: messages.into_iter().map(dto).collect(),
    }))
}

#[utoipa::path(post, path = "/channel/messages/{id}/release", params(("id" = i64, Path)), responses((status = 200, body = Response<ChannelMessageDto>)))]
async fn release(
    State(s): State<AppState>,
    c: Caller,
    ApiPath(id): ApiPath<i64>,
) -> Result<Json<Response<ChannelMessageDto>>, AppError> {
    Ok(ok(dto(s.channel.release(&ctx(&c), id).await?)))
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
    Ok(ok(dto(message)))
}

fn binding_dto(b: reeve_channel::Binding) -> ChannelBindingDto {
    ChannelBindingDto {
        person: b.email,
        session: b.session,
        label: b.label,
        item: b.item,
        mode: b.mode,
        at: b.at,
    }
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
    Ok(ok(all.into_iter().map(binding_dto).collect()))
}

#[utoipa::path(post, path = "/channel/bindings", request_body = BindAgent, responses((status = 200, body = Response<ChannelBindingDto>)))]
async fn bind(
    State(s): State<AppState>,
    c: Caller,
    ApiJson(b): ApiJson<BindAgent>,
) -> Result<Json<Response<ChannelBindingDto>>, AppError> {
    let bound = s
        .channel
        .bind(&ctx(&c), &b.session, b.label.as_deref(), b.item.as_deref(), b.mode)
        .await?;
    Ok(ok(binding_dto(bound)))
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct UnbindQuery {
    pub session: String,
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
    Ok(ok(mine.into_iter().map(binding_dto).collect()))
}

#[utoipa::path(put, path = "/channel/presence", request_body = ReportPresence, responses((status = 200, body = Response<Vec<PresenceDto>>)))]
async fn report_presence(
    State(s): State<AppState>,
    c: Caller,
    ApiJson(b): ApiJson<ReportPresence>,
) -> Result<Json<Response<Vec<PresenceDto>>>, AppError> {
    let agents: Vec<_> = b
        .agents
        .into_iter()
        .map(|a| ReportedAgent {
            agent: a.agent,
            kind: a.kind,
            session: a.session,
            state: a.state,
            item: a.item,
        })
        .collect();
    s.channel.report_presence(&ctx(&c), &b.machine, &agents).await?;
    presence_all(&s).await
}

async fn presence_all(s: &AppState) -> Result<Json<Response<Vec<PresenceDto>>>, AppError> {
    let all = s.channel.presence().await?;
    Ok(ok(all
        .into_iter()
        .map(|p| PresenceDto {
            person: p.email,
            machine: p.machine,
            agent: p.agent,
            kind: p.kind,
            session: p.session,
            state: p.state,
            item: p.item,
            since: p.since,
            seen: p.seen,
        })
        .collect()))
}

#[utoipa::path(get, path = "/channel/presence", responses((status = 200, body = Response<Vec<PresenceDto>>)))]
async fn presence(
    State(s): State<AppState>,
    _c: Caller,
) -> Result<Json<Response<Vec<PresenceDto>>>, AppError> {
    presence_all(&s).await
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ChangesQuery {
    /// From this instant; the last 24 hours without it. Changes are kept 14 days.
    pub since: Option<DateTime<Utc>>,
}

#[utoipa::path(get, path = "/channel/presence/changes", params(ChangesQuery), responses((status = 200, body = Response<Vec<PresenceChangeDto>>)))]
async fn presence_changes(
    State(s): State<AppState>,
    c: Caller,
    ApiQuery(q): ApiQuery<ChangesQuery>,
) -> Result<Json<Response<Vec<PresenceChangeDto>>>, AppError> {
    let now = c.ctx().now;
    let since = q.since.unwrap_or(now - Duration::hours(24));
    let changes = s.channel.presence_changes(since, now).await?;
    Ok(ok(changes
        .into_iter()
        .map(|(person, machine, agent, state, at)| PresenceChangeDto {
            person,
            machine,
            agent,
            state,
            at,
        })
        .collect()))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(send, list))
        .routes(routes!(thread))
        .routes(routes!(release))
        .routes(routes!(delivery))
        .routes(routes!(bindings, bind, unbind))
        .routes(routes!(presence, report_presence))
        .routes(routes!(presence_changes))
}
