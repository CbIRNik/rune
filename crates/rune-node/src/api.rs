use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{
        DefaultBodyLimit, Path as AxumPath, Query, State,
        ws::{Message as WsMessage, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::{get, post, put},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{SinkExt, StreamExt};
use rune_proto::{
    AccountTombstone, BlobId, Envelope, EnvelopeDelete, GuildConfig, GuildId, Hash32, KnockRequest,
    MessageId, NodeAccessTicket, ProfileVaultBlob, PublicKeyBytes, RuneId, RuneLink,
    SignatureBytes, UserProfileCard, VoiceState,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{Semaphore, broadcast::error::RecvError};
use tower_http::trace::TraceLayer;

use crate::{
    error::NodeError,
    service::{NodeService, verify_signed_request, verify_signed_request_v2},
    ws::NodePushEvent,
};

const DEFAULT_JSON_BODY_LIMIT: usize = 2 * 1024 * 1024; // 2 MiB for control/envelope routes
const MAX_WS_FRAME_BYTES: usize = 64 * 1024; // 64 KiB max WS client frame
const MAX_WS_SUBSCRIPTIONS_PER_CONN: usize = 100;
const WS_AUTH_TIMEOUT: Duration = Duration::from_secs(15);

pub const HEADER_PUBKEY: &str = "x-rune-pubkey";
pub const HEADER_TIMESTAMP: &str = "x-rune-timestamp";
pub const HEADER_SIGNATURE: &str = "x-rune-signature";
pub const HEADER_NONCE: &str = "x-rune-nonce";
pub const HEADER_SIGNATURE_V2: &str = "x-rune-signature-v2";
pub const HEADER_ACCESS_TICKET: &str = "x-rune-access-ticket";

/// Unforgeable Axum request extension inserted exclusively by `verify_v2_auth_and_replay_with_limit`
/// AFTER Ed25519 query-bound v2 signature & replay-nonce verification succeeds.
#[derive(Clone, Copy, Debug)]
struct VerifiedV2Auth(RuneId);

/// Builds the complete `axum::Router` for `rune-node`.
pub fn build_router(service: NodeService) -> Router {
    let cfg = service.config();
    let max_ws_conns = (cfg.limits.max_connections as usize).max(1);
    let ws_slots = Arc::new(Semaphore::new(max_ws_conns));
    let max_blob_body_u64 = if cfg.node.owners.is_empty() {
        cfg.storage
            .max_stored_blob_bytes
            .as_bytes()
            .saturating_add(4096)
    } else {
        cfg.limits
            .max_disk_bytes
            .as_bytes()
            .min(cfg.storage.max_stored_blob_bytes.as_bytes().max(256 * 1024 * 1024))
    };
    let max_blob_body = max_blob_body_u64.min(512 * 1024 * 1024) as usize;

    let blob_upload_route = Router::new()
        .route("/v1/guilds/{guild_id}/blobs/{blob_id}", put(upload_blob))
        .layer(DefaultBodyLimit::max(max_blob_body))
        .layer(axum::middleware::from_fn_with_state(
            (service.clone(), max_blob_body),
            verify_v2_auth_and_replay_with_limit,
        ));

    let release_upload_route = Router::new()
        .route("/v1/updates/artifacts/{blake3}", put(put_release_artifact))
        .layer(DefaultBodyLimit::max(128 * 1024 * 1024))
        .layer(axum::middleware::from_fn_with_state(
            (service.clone(), 128 * 1024 * 1024),
            verify_v2_auth_and_replay_with_limit,
        ));

    let ws_route = Router::new()
        .route("/v1/ws", get(ws_upgrade))
        .with_state((service.clone(), ws_slots));

    Router::new()
        .route("/health", get(health))
        .route("/v1/info", get(get_info))
        .route("/v1/explore", get(explore_guilds))
        .route("/join/{kind}/{payload}", get(web_invite_page))
        // Signed User Profile Cards
        .route("/v1/profiles", put(put_user_profile))
        .route("/v1/profiles/{rune_id}", get(get_user_profile))
        // Guild configs & Knock join applications
        .route(
            "/v1/guilds/{guild_id}/config",
            put(submit_guild_config).get(get_guild_config),
        )
        .route(
            "/v1/guilds/{guild_id}/config/history",
            get(get_guild_config_history),
        )
        .route(
            "/v1/guilds/{guild_id}/voice-states",
            get(get_guild_voice_states),
        )
        // Strictly RAM-only live voice rooms & WebRTC signaling
        .route("/v1/voice/state", post(post_voice_state))
        .route("/v1/voice/peers", get(get_room_voice_peers))
        .route("/v1/voice/signal", post(post_call_signal))
        .route("/v1/voice/signal/poll", get(poll_call_signals))
        .route("/v1/voice/ice", get(get_voice_ice_servers))
        .route(
            "/v1/guilds/{guild_id}/knock",
            post(submit_knock_request).get(list_knock_requests),
        )
        .route(
            "/v1/guilds/{guild_id}/knock/{applicant}",
            axum::routing::delete(delete_knock_request),
        )
        // Blind envelopes & deletion
        .route(
            "/v1/guilds/{guild_id}/envelopes",
            post(submit_envelope).get(fetch_envelopes),
        )
        .route("/v1/guilds/{guild_id}/envelopes/delete", post(delete_envelope))
        // MLS GroupInfo & single-use KeyPackages
        .route(
            "/v1/guilds/{guild_id}/group-info",
            put(put_mls_group_info).get(get_mls_group_info),
        )
        .route("/v1/key-packages", post(upload_key_package))
        .route("/v1/key-packages/{rune_id}/claim", post(claim_key_package))
        // Blob download
        .route("/v1/blobs/{blob_id}", get(download_blob))
        // Blind Mailboxes
        .route(
            "/v1/mailboxes/{recipient}",
            post(push_mailbox).get(fetch_mailbox).delete(purge_mailbox),
        )
        // Strictly RAM-only Ephemeral Relay (NAT traversal for Shadow/Secret/SuperSecret) & Presence
        .route("/v1/relay/{recipient}", post(push_ephemeral_relay))
        .route("/v1/relay/{recipient}/poll", get(poll_ephemeral_relay))
        .route(
            "/v1/relay/{recipient}/presence",
            axum::routing::delete(clear_ephemeral_presence),
        )
        .route("/v1/presence/query", post(query_online_presence))
        // Blind Profile Vaults
        .route("/v1/vaults", put(put_vault))
        .route("/v1/vaults/{owner}", get(get_vault).delete(delete_vault))
        // Global Account Tombstones
        .route("/v1/tombstones", post(submit_tombstone))
        .route("/v1/tombstones/{rune_id}", get(get_tombstone))
        // Signed Release Mirroring (`mirror_releases = true`)
        .route(
            "/v1/updates/latest",
            get(get_release_manifest).put(put_release_manifest),
        )
        .route("/v1/updates/artifacts/{blake3}", get(get_release_artifact_chunk))
        .layer(DefaultBodyLimit::max(DEFAULT_JSON_BODY_LIMIT))
        .layer(axum::middleware::from_fn_with_state(
            (service.clone(), DEFAULT_JSON_BODY_LIMIT),
            verify_v2_auth_and_replay_with_limit,
        ))
        .merge(blob_upload_route)
        .merge(release_upload_route)
        .with_state(service)
        .merge(ws_route)
        .layer(TraceLayer::new_for_http())
}

/// Middleware enforcing query-bound v2 signatures + anti-replay nonce tracking across ALL routes
/// (including `/v1/guilds/{id}/blobs/{bid}`). Supports pure-v2 clients (no legacy v1 header needed)
/// so MITMs cannot downgrade v2 clients to v1.
async fn verify_v2_auth_and_replay_with_limit(
    State((service, body_limit)): State<(NodeService, usize)>,
    req: axum::http::Request<axum::body::Body>,
    next: axum::middleware::Next,
) -> Response {
    let has_nonce = req.headers().contains_key(HEADER_NONCE);
    let has_sig_v2 = req.headers().contains_key(HEADER_SIGNATURE_V2);
    if !has_nonce && !has_sig_v2 {
        return next.run(req).await;
    }
    let (mut parts, body) = req.into_parts();
    let method = parts.method.as_str().to_string();
    let path_and_query = parts
        .uri
        .path_and_query()
        .map(|pq| pq.as_str().to_string())
        .unwrap_or_else(|| parts.uri.path().to_string());
    let collected = match axum::body::to_bytes(body, body_limit).await {
        Ok(b) => b,
        Err(_) => {
            return ApiError::from(NodeError::BlobTooLarge {
                size: (body_limit as u64).saturating_add(1),
                max_allowed: body_limit as u64,
            })
            .into_response();
        }
    };
    let now = unix_now();
    let auth_res: Result<RuneId, NodeError> = (async {
        let pk_str = parts
            .headers
            .get(HEADER_PUBKEY)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| NodeError::Unauthorized("missing x-rune-pubkey header".into()))?;
        let ts_str = parts
            .headers
            .get(HEADER_TIMESTAMP)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| NodeError::Unauthorized("missing x-rune-timestamp header".into()))?;
        let nonce = parts
            .headers
            .get(HEADER_NONCE)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| NodeError::Unauthorized("missing x-rune-nonce header".into()))?;
        let sig_v2_str = parts
            .headers
            .get(HEADER_SIGNATURE_V2)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| NodeError::Unauthorized("missing x-rune-signature-v2 header".into()))?;
        let pk = PublicKeyBytes::from_hex(pk_str)
            .map_err(|_| NodeError::Unauthorized("invalid pubkey hex".into()))?;
        let ts: i64 = ts_str
            .parse()
            .map_err(|_| NodeError::Unauthorized("invalid timestamp integer".into()))?;
        let sig_v2 = SignatureBytes::from_hex(sig_v2_str)
            .map_err(|_| NodeError::Unauthorized("invalid v2 signature hex".into()))?;
        let verified_id = verify_signed_request_v2(
            &pk,
            ts,
            nonce,
            &sig_v2,
            &method,
            &path_and_query,
            &collected,
            now,
        )?;
        service.record_http_replay_nonce(&pk, nonce, ts, now).await?;
        Ok(verified_id)
    })
    .await;
    let verified_id = match auth_res {
        Ok(id) => id,
        Err(err) => return ApiError::from(err).into_response(),
    };
    parts.extensions.insert(VerifiedV2Auth(verified_id));
    let rebuilt = axum::http::Request::from_parts(parts, axum::body::Body::from(collected));
    next.run(rebuilt).await
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    tombstone: Option<AccountTombstone>,
}

struct ApiError {
    err: Box<NodeError>,
    tombstone: Option<Box<AccountTombstone>>,
}

impl From<NodeError> for ApiError {
    fn from(err: NodeError) -> Self {
        Self {
            err: Box::new(err),
            tombstone: None,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match self.err.as_ref() {
            NodeError::BadRequest(_) | NodeError::Proto(_) | NodeError::BlobHashMismatch => {
                StatusCode::BAD_REQUEST
            }
            NodeError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            NodeError::Forbidden(_) => StatusCode::FORBIDDEN,
            NodeError::Core(e) => match e {
                rune_core::CoreError::InvalidSignature => StatusCode::UNAUTHORIZED,
                rune_core::CoreError::PermissionDenied(_) => StatusCode::FORBIDDEN,
                rune_core::CoreError::PayloadTooLarge { .. } => StatusCode::PAYLOAD_TOO_LARGE,
                _ => StatusCode::BAD_REQUEST,
            },
            NodeError::NotFound(_) => StatusCode::NOT_FOUND,
            NodeError::Conflict(_) => StatusCode::CONFLICT,
            NodeError::AccountDeleted => StatusCode::GONE,
            NodeError::BlobTooLarge { .. } => StatusCode::PAYLOAD_TOO_LARGE,
            NodeError::QuotaExceeded(_) => StatusCode::INSUFFICIENT_STORAGE,
            NodeError::ServiceUnavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            NodeError::Io(_) | NodeError::Db(_) | NodeError::Config(_) => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        };

        let body = ErrorBody {
            error: self.err.to_string(),
            tombstone: self.tombstone.map(|b| *b),
        };
        (status, Json(body)).into_response()
    }
}

/// Helper: when an endpoint fails with `AccountDeleted`, attaches the signed `AccountTombstone`
/// so reconnecting offline devices can cryptographically verify and self-wipe immediately.
async fn map_service_err(service: &NodeService, user: Option<&RuneId>, err: NodeError) -> ApiError {
    if matches!(err, NodeError::AccountDeleted)
        && let Some(u) = user
    {
        let ts = service.get_account_tombstone(u).await.ok().flatten();
        return ApiError {
            err: Box::new(err),
            tombstone: ts.map(Box::new),
        };
    }
    ApiError::from(err)
}

fn parse_access_ticket(headers: &HeaderMap) -> Result<Option<NodeAccessTicket>, NodeError> {
    let Some(raw_val) = headers.get(HEADER_ACCESS_TICKET) else {
        return Ok(None);
    };
    let s = raw_val
        .to_str()
        .map_err(|_| NodeError::BadRequest("invalid UTF-8 in access ticket header".into()))?;
    let bytes = URL_SAFE_NO_PAD
        .decode(s.trim())
        .map_err(|_| NodeError::BadRequest("invalid base64url in access ticket header".into()))?;
    let ticket: NodeAccessTicket = postcard::from_bytes(&bytes)
        .map_err(|_| NodeError::BadRequest("malformed NodeAccessTicket payload".into()))?;
    Ok(Some(ticket))
}

fn extract_optional_auth(
    verified_v2: Option<Extension<VerifiedV2Auth>>,
    headers: &HeaderMap,
    method: &str,
    path: &str,
    body: &[u8],
    now: i64,
) -> Result<Option<RuneId>, NodeError> {
    if let Some(Extension(VerifiedV2Auth(verified_id))) = verified_v2 {
        return Ok(Some(verified_id));
    }
    let Some(pk_hdr) = headers.get(HEADER_PUBKEY) else {
        return Ok(None);
    };
    // Fail closed if v2 headers were sent without passing through `verify_v2_auth_and_replay_with_limit`!
    if headers.contains_key(HEADER_NONCE) || headers.contains_key(HEADER_SIGNATURE_V2) {
        return Err(NodeError::Unauthorized(
            "v2 authentication headers were not verified by middleware".into(),
        ));
    }
    let pk_str = pk_hdr
        .to_str()
        .map_err(|_| NodeError::Unauthorized("invalid pubkey header".into()))?;
    let pk = PublicKeyBytes::from_hex(pk_str)
        .map_err(|_| NodeError::Unauthorized("invalid pubkey hex".into()))?;

    let ts_hdr = headers
        .get(HEADER_TIMESTAMP)
        .ok_or_else(|| NodeError::Unauthorized("missing x-rune-timestamp header".into()))?;
    let sig_hdr = headers
        .get(HEADER_SIGNATURE)
        .ok_or_else(|| NodeError::Unauthorized("missing x-rune-signature header".into()))?;

    let ts_str = ts_hdr
        .to_str()
        .map_err(|_| NodeError::Unauthorized("invalid timestamp header".into()))?;
    let sig_str = sig_hdr
        .to_str()
        .map_err(|_| NodeError::Unauthorized("invalid signature header".into()))?;

    let ts: i64 = ts_str
        .parse()
        .map_err(|_| NodeError::Unauthorized("invalid timestamp integer".into()))?;
    let sig = SignatureBytes::from_hex(sig_str)
        .map_err(|_| NodeError::Unauthorized("invalid signature hex".into()))?;

    let rune_id = verify_signed_request(&pk, ts, &sig, method, path, body, now)?;
    Ok(Some(rune_id))
}

fn extract_required_auth(
    verified_v2: Option<Extension<VerifiedV2Auth>>,
    headers: &HeaderMap,
    method: &str,
    path: &str,
    body: &[u8],
    now: i64,
) -> Result<RuneId, NodeError> {
    extract_optional_auth(verified_v2, headers, method, path, body, now)?.ok_or_else(|| {
        NodeError::Unauthorized(
            "missing signed authentication headers (x-rune-pubkey, x-rune-timestamp, x-rune-signature-v2)"
                .into(),
        )
    })
}

fn parse_guild_id(hex_str: &str) -> Result<GuildId, NodeError> {
    Ok(GuildId(PublicKeyBytes::from_hex(hex_str)?))
}

fn parse_rune_id(hex_str: &str) -> Result<RuneId, NodeError> {
    Ok(RuneId(PublicKeyBytes::from_hex(hex_str)?))
}

fn parse_blob_id(hex_str: &str) -> Result<BlobId, NodeError> {
    Ok(BlobId(Hash32::from_hex(hex_str)?))
}

// -----------------------------------------------------------------------------
// Handlers
// -----------------------------------------------------------------------------

async fn health() -> impl IntoResponse {
    Json(serde_json::json!({ "status": "ok" }))
}

async fn get_info(State(service): State<NodeService>) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(service.info().await?))
}

#[derive(Deserialize)]
struct ExploreQuery {
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    tag: Option<String>,
    #[serde(default = "default_explore_limit")]
    limit: u32,
}

fn default_explore_limit() -> u32 {
    50
}

async fn explore_guilds(
    State(service): State<NodeService>,
    Query(q): Query<ExploreQuery>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let now = unix_now();
    let requester = extract_optional_auth(v2, &headers, "GET", "/v1/explore", &[], now)?;
    let ticket = parse_access_ticket(&headers)?;
    match service
        .explore_guilds(
            q.q.as_deref(),
            q.tag.as_deref(),
            q.limit,
            requester.as_ref(),
            ticket.as_ref(),
            now,
        )
        .await
    {
        Ok(list) => Ok(Json(list)),
        Err(e) => Err(map_service_err(&service, requester.as_ref(), e).await),
    }
}

async fn put_user_profile(
    State(service): State<NodeService>,
    headers: HeaderMap,
    Json(card): Json<UserProfileCard>,
) -> Result<impl IntoResponse, ApiError> {
    let ticket = parse_access_ticket(&headers)?;
    let owner = card.rune_id;
    match service.put_user_profile(card, ticket.as_ref(), unix_now()).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(e) => Err(map_service_err(&service, Some(&owner), e).await),
    }
}

async fn get_user_profile(
    State(service): State<NodeService>,
    AxumPath(rune_hex): AxumPath<String>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let target = parse_rune_id(&rune_hex)?;
    let now = unix_now();
    let path = format!("/v1/profiles/{rune_hex}");
    let requester = extract_optional_auth(v2, &headers, "GET", &path, &[], now)?;
    let ticket = parse_access_ticket(&headers)?;
    match service
        .get_user_profile(&target, requester.as_ref(), ticket.as_ref(), now)
        .await
    {
        Ok(card) => Ok(Json(card)),
        Err(e) => Err(map_service_err(&service, requester.as_ref().or(Some(&target)), e).await),
    }
}

async fn submit_knock_request(
    State(service): State<NodeService>,
    AxumPath(guild_hex): AxumPath<String>,
    headers: HeaderMap,
    Json(req): Json<KnockRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let guild_id = parse_guild_id(&guild_hex)?;
    if req.guild_id != guild_id {
        return Err(
            NodeError::BadRequest("path guild_id does not match knock.guild_id".into()).into(),
        );
    }
    let ticket = parse_access_ticket(&headers)?;
    let applicant = req.applicant;
    match service
        .submit_knock_request(req, ticket.as_ref(), unix_now())
        .await
    {
        Ok(()) => Ok(StatusCode::CREATED),
        Err(e) => Err(map_service_err(&service, Some(&applicant), e).await),
    }
}

async fn list_knock_requests(
    State(service): State<NodeService>,
    AxumPath(guild_hex): AxumPath<String>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let guild_id = parse_guild_id(&guild_hex)?;
    let now = unix_now();
    let path = format!("/v1/guilds/{guild_hex}/knock");
    let requester = extract_required_auth(v2, &headers, "GET", &path, &[], now)?;
    match service.list_knock_requests(&requester, &guild_id).await {
        Ok(list) => Ok(Json(list)),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

async fn delete_knock_request(
    State(service): State<NodeService>,
    AxumPath((guild_hex, applicant_hex)): AxumPath<(String, String)>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let guild_id = parse_guild_id(&guild_hex)?;
    let applicant = parse_rune_id(&applicant_hex)?;
    let now = unix_now();
    let path = format!("/v1/guilds/{guild_hex}/knock/{applicant_hex}");
    let requester = extract_required_auth(v2, &headers, "DELETE", &path, &[], now)?;
    match service
        .delete_knock_request(&requester, &guild_id, &applicant)
        .await
    {
        Ok(_) => Ok(StatusCode::NO_CONTENT),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

/// Safe HTML invite landing page for `https://<node>/join/<kind>/<payload>` (strictly XSS-escaped + CSP).
async fn web_invite_page(
    AxumPath((kind, payload)): AxumPath<(String, String)>,
) -> Result<Response, ApiError> {
    let raw_link = format!("rune://{kind}/{payload}");
    let decoded = RuneLink::decode(&raw_link)
        .map_err(|e| NodeError::BadRequest(format!("invalid rune link: {e}")))?;

    let title = match &decoded {
        RuneLink::Guild(g) => g
            .guild_name_hint
            .as_deref()
            .unwrap_or("Private Rune Guild"),
        RuneLink::User(u) => u.display_name.as_deref().unwrap_or("Rune Contact"),
        RuneLink::Node(_) => "Rune Node",
        RuneLink::Device(_) => "Rune Device Pairing",
    };

    let safe_title = html_escape(title);
    let safe_link = html_escape(&raw_link);
    let safe_kind = html_escape(decoded.kind_str());

    let html = format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>Rune — {safe_title}</title>
</head>
<body>
  <main>
    <h1>{safe_title}</h1>
    <p>Type: <code>{safe_kind}</code></p>
    <p><a href="{safe_link}">Open in Rune Desktop</a></p>
    <p><code>{safe_link}</code></p>
  </main>
</body>
</html>"#
    );

    let mut resp = Html(html).into_response();
    resp.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; frame-ancestors 'none'"),
    );
    resp.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(resp)
}

fn html_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(ch),
        }
    }
    out
}

async fn submit_guild_config(
    State(service): State<NodeService>,
    AxumPath(guild_hex): AxumPath<String>,
    headers: HeaderMap,
    Json(config): Json<GuildConfig>,
) -> Result<impl IntoResponse, ApiError> {
    let guild_id = parse_guild_id(&guild_hex)?;
    if config.guild_id != guild_id {
        return Err(NodeError::BadRequest("path guild_id does not match config.guild_id".into()).into());
    }
    let ticket = parse_access_ticket(&headers)?;
    let signer = config.signed_by;
    let saved = service
        .submit_guild_config(config, ticket.as_ref(), unix_now())
        .await
        .map_err(|e| map_service_err(&service, Some(&signer), e));
    match saved {
        Ok(cfg) => Ok((StatusCode::OK, Json(cfg))),
        Err(fut) => Err(fut.await),
    }
}

async fn get_guild_config(
    State(service): State<NodeService>,
    AxumPath(guild_hex): AxumPath<String>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let guild_id = parse_guild_id(&guild_hex)?;
    let now = unix_now();
    let path = format!("/v1/guilds/{guild_hex}/config");
    let requester = extract_optional_auth(v2, &headers, "GET", &path, &[], now)?;
    let ticket = parse_access_ticket(&headers)?;
    match service
        .get_latest_guild_config(&guild_id, requester.as_ref(), ticket.as_ref(), now)
        .await
    {
        Ok(cfg) => Ok(Json(cfg)),
        Err(e) => Err(map_service_err(&service, requester.as_ref(), e).await),
    }
}

#[derive(Deserialize)]
struct ConfigHistoryQuery {
    #[serde(default)]
    after_version: u64,
}

async fn get_guild_config_history(
    State(service): State<NodeService>,
    AxumPath(guild_hex): AxumPath<String>,
    Query(q): Query<ConfigHistoryQuery>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let guild_id = parse_guild_id(&guild_hex)?;
    let now = unix_now();
    let path = format!("/v1/guilds/{guild_hex}/config/history");
    let requester = extract_optional_auth(v2, &headers, "GET", &path, &[], now)?;
    let ticket = parse_access_ticket(&headers)?;
    match service
        .get_guild_config_history(
            &guild_id,
            q.after_version,
            requester.as_ref(),
            ticket.as_ref(),
            now,
        )
        .await
    {
        Ok(cfgs) => Ok(Json(cfgs)),
        Err(e) => Err(map_service_err(&service, requester.as_ref(), e).await),
    }
}

async fn post_voice_state(
    State(service): State<NodeService>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<impl IntoResponse, ApiError> {
    let now = unix_now();
    let requester = extract_required_auth(v2, &headers, "POST", "/v1/voice/state", &body, now)?;
    let ticket = parse_access_ticket(&headers)?;
    let state: VoiceState = serde_json::from_slice(&body)
        .map_err(|e| NodeError::BadRequest(format!("invalid VoiceState JSON: {e}")))?;
    match service
        .update_voice_room_state(&requester, state, ticket.as_ref(), now)
        .await
    {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

#[derive(Deserialize)]
struct VoiceRoomQuery {
    room_id: String,
}

async fn get_room_voice_peers(
    State(service): State<NodeService>,
    Query(q): Query<VoiceRoomQuery>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let now = unix_now();
    let requester = extract_required_auth(v2, &headers, "GET", "/v1/voice/peers", &[], now)?;
    let ticket = parse_access_ticket(&headers)?;
    match service
        .get_room_voice_states_with_ticket(&requester, &q.room_id, ticket.as_ref(), now)
        .await
    {
        Ok(list) => Ok(Json(list)),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

async fn get_guild_voice_states(
    State(service): State<NodeService>,
    AxumPath(guild_hex): AxumPath<String>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let guild_id = parse_guild_id(&guild_hex)?;
    let now = unix_now();
    let path = format!("/v1/guilds/{guild_hex}/voice-states");
    let requester = extract_required_auth(v2, &headers, "GET", &path, &[], now)?;
    match service
        .get_guild_voice_states(&requester, &guild_id, now)
        .await
    {
        Ok(list) => Ok(Json(list)),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

#[derive(Deserialize)]
struct PushCallSignalBody {
    room_id: String,
    target: RuneId,
    signal_json: String,
}

async fn post_call_signal(
    State(service): State<NodeService>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<impl IntoResponse, ApiError> {
    let now = unix_now();
    let requester = extract_required_auth(v2, &headers, "POST", "/v1/voice/signal", &body, now)?;
    let ticket = parse_access_ticket(&headers)?;
    let req: PushCallSignalBody = serde_json::from_slice(&body)
        .map_err(|e| NodeError::BadRequest(format!("invalid call signal JSON: {e}")))?;
    match service
        .push_call_signal_with_ticket(
            &requester,
            req.room_id,
            req.target,
            req.signal_json,
            ticket.as_ref(),
            now,
        )
        .await
    {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

#[derive(Deserialize)]
struct PollCallSignalQuery {
    #[serde(default)]
    room_id: Option<String>,
}

async fn poll_call_signals(
    State(service): State<NodeService>,
    Query(q): Query<PollCallSignalQuery>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let now = unix_now();
    let requester = extract_required_auth(v2, &headers, "GET", "/v1/voice/signal/poll", &[], now)?;
    match service
        .poll_call_signals(&requester, q.room_id.as_deref(), now)
        .await
    {
        Ok(list) => Ok(Json(list)),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

async fn get_voice_ice_servers(
    State(service): State<NodeService>,
    Query(q): Query<PollCallSignalQuery>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let now = unix_now();
    let requester = extract_required_auth(v2, &headers, "GET", "/v1/voice/ice", &[], now)?;
    let ticket = parse_access_ticket(&headers)?;
    match service
        .issue_voice_ice_servers(&requester, q.room_id.as_deref(), ticket.as_ref(), now)
        .await
    {
        Ok(servers) => Ok(Json(servers)),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

async fn submit_envelope(
    State(service): State<NodeService>,
    AxumPath(guild_hex): AxumPath<String>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<impl IntoResponse, ApiError> {
    let guild_id = parse_guild_id(&guild_hex)?;
    let now = unix_now();
    let path = format!("/v1/guilds/{guild_hex}/envelopes");
    let requester = extract_required_auth(v2, &headers, "POST", &path, &body, now)?;
    let env: Envelope = serde_json::from_slice(&body)
        .map_err(|e| NodeError::BadRequest(format!("invalid envelope JSON: {e}")))?;
    if env.guild_id != guild_id {
        return Err(NodeError::BadRequest("path guild_id does not match envelope.guild_id".into()).into());
    }
    match service.submit_envelope(&requester, env, now).await {
        Ok(saved) => Ok((StatusCode::CREATED, Json(saved))),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

#[derive(Deserialize)]
struct FetchQuery {
    #[serde(default)]
    after_seq: u64,
    #[serde(default = "default_limit")]
    limit: u32,
}

fn default_limit() -> u32 {
    100
}

async fn fetch_envelopes(
    State(service): State<NodeService>,
    AxumPath(guild_hex): AxumPath<String>,
    Query(q): Query<FetchQuery>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let guild_id = parse_guild_id(&guild_hex)?;
    let now = unix_now();
    let path = format!("/v1/guilds/{guild_hex}/envelopes");
    let requester = extract_required_auth(v2, &headers, "GET", &path, &[], now)?;
    match service
        .fetch_envelopes(&requester, &guild_id, q.after_seq, q.limit)
        .await
    {
        Ok(list) => Ok(Json(list)),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

async fn delete_envelope(
    State(service): State<NodeService>,
    AxumPath(guild_hex): AxumPath<String>,
    Json(del): Json<EnvelopeDelete>,
) -> Result<impl IntoResponse, ApiError> {
    let guild_id = parse_guild_id(&guild_hex)?;
    if del.guild_id != guild_id {
        return Err(NodeError::BadRequest("path guild_id does not match delete guild_id".into()).into());
    }
    let requester = del.requested_by;
    match service.delete_envelope(del).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

#[derive(Serialize, Deserialize)]
struct GroupInfoBody {
    epoch: u64,
    raw_group_info: Vec<u8>,
}

async fn put_mls_group_info(
    State(service): State<NodeService>,
    AxumPath(guild_hex): AxumPath<String>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<impl IntoResponse, ApiError> {
    let guild_id = parse_guild_id(&guild_hex)?;
    let now = unix_now();
    let path = format!("/v1/guilds/{guild_hex}/group-info");
    let requester = extract_required_auth(v2, &headers, "PUT", &path, &body, now)?;
    let payload: GroupInfoBody = serde_json::from_slice(&body)
        .map_err(|e| NodeError::BadRequest(format!("invalid group-info JSON: {e}")))?;
    match service
        .put_mls_group_info(&requester, &guild_id, payload.epoch, &payload.raw_group_info, now)
        .await
    {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

async fn get_mls_group_info(
    State(service): State<NodeService>,
    AxumPath(guild_hex): AxumPath<String>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let guild_id = parse_guild_id(&guild_hex)?;
    let now = unix_now();
    let path = format!("/v1/guilds/{guild_hex}/group-info");
    let requester = extract_optional_auth(v2, &headers, "GET", &path, &[], now)?;
    match service.get_mls_group_info(&guild_id, requester.as_ref()).await {
        Ok((epoch, raw_group_info)) => Ok(Json(GroupInfoBody {
            epoch,
            raw_group_info,
        })),
        Err(e) => Err(map_service_err(&service, requester.as_ref(), e).await),
    }
}

#[derive(Deserialize)]
struct UploadKeyPackageBody {
    device_id: PublicKeyBytes,
    raw_key_package: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct ClaimKeyPackageResp {
    raw_key_package: Vec<u8>,
}

async fn upload_key_package(
    State(service): State<NodeService>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<impl IntoResponse, ApiError> {
    let now = unix_now();
    let requester = extract_required_auth(v2, &headers, "POST", "/v1/key-packages", &body, now)?;
    let ticket = parse_access_ticket(&headers)?;
    let payload: UploadKeyPackageBody = serde_json::from_slice(&body)
        .map_err(|e| NodeError::BadRequest(format!("invalid key package JSON: {e}")))?;
    match service
        .add_key_package(
            &requester,
            payload.device_id.as_bytes(),
            &payload.raw_key_package,
            ticket.as_ref(),
            now,
        )
        .await
    {
        Ok(()) => Ok(StatusCode::CREATED),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

#[derive(Deserialize)]
struct ClaimKeyPackageQuery {
    device_id: Option<String>,
}

async fn claim_key_package(
    State(service): State<NodeService>,
    AxumPath(target_hex): AxumPath<String>,
    Query(q): Query<ClaimKeyPackageQuery>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let target = parse_rune_id(&target_hex)?;
    let device_filter: Option<[u8; 32]> = match q.device_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(hex_dev) => Some(
            PublicKeyBytes::from_hex(hex_dev)
                .map_err(|_| NodeError::BadRequest("invalid device_id hex".into()))?
                .0,
        ),
        None => None,
    };
    let now = unix_now();
    let path = match q.device_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(hex_dev) => format!("/v1/key-packages/{target_hex}/claim?device_id={hex_dev}"),
        None => format!("/v1/key-packages/{target_hex}/claim"),
    };
    let requester = extract_required_auth(v2, &headers, "POST", &path, &[], now)?;
    let ticket = parse_access_ticket(&headers)?;
    match service
        .claim_key_package_for_device(
            &requester,
            &target,
            device_filter.as_ref(),
            ticket.as_ref(),
            now,
        )
        .await
    {
        Ok(raw_key_package) => Ok(Json(ClaimKeyPackageResp { raw_key_package })),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

async fn upload_blob(
    State(service): State<NodeService>,
    AxumPath((guild_hex, blob_hex)): AxumPath<(String, String)>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<impl IntoResponse, ApiError> {
    let guild_id = parse_guild_id(&guild_hex)?;
    let blob_id = parse_blob_id(&blob_hex)?;
    let now = unix_now();
    let path = format!("/v1/guilds/{guild_hex}/blobs/{blob_hex}");
    let requester = extract_required_auth(v2, &headers, "PUT", &path, &body, now)?;
    let ticket = parse_access_ticket(&headers)?;
    match service
        .upload_blob(&requester, &guild_id, &blob_id, &body, ticket.as_ref(), now)
        .await
    {
        Ok(()) => Ok(StatusCode::CREATED),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

async fn download_blob(
    State(service): State<NodeService>,
    AxumPath(blob_hex): AxumPath<String>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let blob_id = parse_blob_id(&blob_hex)?;
    let now = unix_now();
    let path = format!("/v1/blobs/{blob_hex}");
    let requester = extract_optional_auth(v2, &headers, "GET", &path, &[], now)?;
    let ticket = parse_access_ticket(&headers)?;
    match service
        .download_blob(requester.as_ref(), &blob_id, ticket.as_ref(), now)
        .await
    {
        Ok(bytes) => Ok((StatusCode::OK, bytes)),
        Err(e) => Err(map_service_err(&service, requester.as_ref(), e).await),
    }
}

#[derive(Deserialize)]
struct PushMailboxBody {
    msg_id: MessageId,
    ciphertext: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct MailboxItemDto {
    seq: u64,
    msg_id: MessageId,
    sender_pubkey: RuneId,
    ciphertext: Vec<u8>,
    created_at: i64,
}

async fn push_mailbox(
    State(service): State<NodeService>,
    AxumPath(recipient_hex): AxumPath<String>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<impl IntoResponse, ApiError> {
    let recipient = parse_rune_id(&recipient_hex)?;
    let now = unix_now();
    let path = format!("/v1/mailboxes/{recipient_hex}");
    let sender = extract_required_auth(v2, &headers, "POST", &path, &body, now)?;
    let ticket = parse_access_ticket(&headers)?;
    let payload: PushMailboxBody = serde_json::from_slice(&body)
        .map_err(|e| NodeError::BadRequest(format!("invalid mailbox JSON: {e}")))?;
    match service
        .push_mailbox(
            &sender,
            &recipient,
            payload.msg_id,
            payload.ciphertext,
            ticket.as_ref(),
            now,
        )
        .await
    {
        Ok(seq) => Ok((StatusCode::CREATED, Json(serde_json::json!({ "seq": seq })))),
        Err(e) => Err(map_service_err(&service, Some(&sender), e).await),
    }
}

async fn fetch_mailbox(
    State(service): State<NodeService>,
    AxumPath(recipient_hex): AxumPath<String>,
    Query(q): Query<FetchQuery>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let recipient = parse_rune_id(&recipient_hex)?;
    let now = unix_now();
    let path = format!("/v1/mailboxes/{recipient_hex}");
    let requester = extract_required_auth(v2, &headers, "GET", &path, &[], now)?;
    match service
        .fetch_mailbox(&requester, &recipient, q.after_seq, q.limit)
        .await
    {
        Ok(entries) => {
            let items: Vec<MailboxItemDto> = entries
                .into_iter()
                .map(|m| MailboxItemDto {
                    seq: m.seq,
                    msg_id: m.msg_id,
                    sender_pubkey: m.sender_pubkey,
                    ciphertext: m.ciphertext,
                    created_at: m.created_at,
                })
                .collect();
            Ok(Json(items))
        }
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

async fn purge_mailbox(
    State(service): State<NodeService>,
    AxumPath(recipient_hex): AxumPath<String>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let recipient = parse_rune_id(&recipient_hex)?;
    let now = unix_now();
    let path = format!("/v1/mailboxes/{recipient_hex}");
    let requester = extract_required_auth(v2, &headers, "DELETE", &path, &[], now)?;
    match service.purge_mailbox(&requester, &recipient).await {
        Ok(deleted) => Ok(Json(serde_json::json!({ "deleted": deleted }))),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

#[derive(Deserialize)]
struct PushEphemeralRelayBody {
    payload: Vec<u8>,
    #[serde(default)]
    require_online: bool,
}

async fn push_ephemeral_relay(
    State(service): State<NodeService>,
    AxumPath(recipient_hex): AxumPath<String>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<impl IntoResponse, ApiError> {
    let recipient = parse_rune_id(&recipient_hex)?;
    let now = unix_now();
    let path = format!("/v1/relay/{recipient_hex}");
    let sender = extract_required_auth(v2, &headers, "POST", &path, &body, now)?;
    let ticket = parse_access_ticket(&headers)?;
    let parsed: PushEphemeralRelayBody = serde_json::from_slice(&body)
        .map_err(|e| NodeError::BadRequest(format!("invalid relay JSON: {e}")))?;
    match service
        .push_ephemeral_relay(
            &sender,
            &recipient,
            parsed.payload,
            parsed.require_online,
            ticket.as_ref(),
            now,
        )
        .await
    {
        Ok(()) => Ok(StatusCode::ACCEPTED),
        Err(e) => Err(map_service_err(&service, Some(&sender), e).await),
    }
}

async fn poll_ephemeral_relay(
    State(service): State<NodeService>,
    AxumPath(recipient_hex): AxumPath<String>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let recipient = parse_rune_id(&recipient_hex)?;
    let now = unix_now();
    let path = format!("/v1/relay/{recipient_hex}/poll");
    let requester = extract_required_auth(v2, &headers, "GET", &path, &[], now)?;
    let announce_self = headers
        .get("x-rune-presence")
        .and_then(|v| v.to_str().ok())
        .map(|v| !v.eq_ignore_ascii_case("invisible"))
        .unwrap_or(true);
    let device_key = headers
        .get("x-rune-device-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 96)
        .unwrap_or("default");
    match service
        .poll_ephemeral_relay_with_device(&requester, &recipient, device_key, announce_self, now)
        .await
    {
        Ok(packets) => Ok(Json(packets)),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

async fn clear_ephemeral_presence(
    State(service): State<NodeService>,
    AxumPath(recipient_hex): AxumPath<String>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let recipient = parse_rune_id(&recipient_hex)?;
    let now = unix_now();
    let path = format!("/v1/relay/{recipient_hex}/presence");
    let requester = extract_required_auth(v2, &headers, "DELETE", &path, &[], now)?;
    let device_key = headers
        .get("x-rune-device-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 96);
    match service
        .clear_ephemeral_presence_device(&requester, &recipient, device_key)
        .await
    {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

fn default_announce_self() -> bool {
    true
}

#[derive(Deserialize)]
struct PresenceQueryBody {
    rune_ids: Vec<RuneId>,
    #[serde(default = "default_announce_self")]
    announce_self: bool,
}

#[derive(Serialize)]
struct PresenceQueryResponse {
    online: Vec<RuneId>,
}

async fn query_online_presence(
    State(service): State<NodeService>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<impl IntoResponse, ApiError> {
    let now = unix_now();
    let path = "/v1/presence/query";
    let requester = extract_required_auth(v2, &headers, "POST", path, &body, now)?;
    let ticket = parse_access_ticket(&headers)?;
    let device_key = headers
        .get("x-rune-device-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 96)
        .unwrap_or("default");
    let parsed: PresenceQueryBody = serde_json::from_slice(&body)
        .map_err(|e| NodeError::BadRequest(format!("invalid presence query JSON: {e}")))?;
    match service
        .query_online_presence_full(
            &requester,
            device_key,
            &parsed.rune_ids,
            parsed.announce_self,
            ticket.as_ref(),
            now,
        )
        .await
    {
        Ok(online) => Ok(Json(PresenceQueryResponse { online })),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

async fn put_vault(
    State(service): State<NodeService>,
    headers: HeaderMap,
    Json(blob): Json<ProfileVaultBlob>,
) -> Result<impl IntoResponse, ApiError> {
    let ticket = parse_access_ticket(&headers)?;
    let owner = blob.owner_pubkey;
    match service.put_vault(blob, ticket.as_ref(), unix_now()).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(e) => Err(map_service_err(&service, Some(&owner), e).await),
    }
}

async fn get_vault(
    State(service): State<NodeService>,
    AxumPath(owner_hex): AxumPath<String>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let owner = parse_rune_id(&owner_hex)?;
    let now = unix_now();
    let path = format!("/v1/vaults/{owner_hex}");
    let requester = extract_optional_auth(v2, &headers, "GET", &path, &[], now)?;
    let ticket = parse_access_ticket(&headers)?;
    match service
        .get_vault(&owner, requester.as_ref(), ticket.as_ref(), now)
        .await
    {
        Ok(blob) => Ok(Json(blob)),
        Err(e) => Err(map_service_err(&service, Some(&owner), e).await),
    }
}

async fn delete_vault(
    State(service): State<NodeService>,
    AxumPath(owner_hex): AxumPath<String>,
    v2: Option<Extension<VerifiedV2Auth>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let owner = parse_rune_id(&owner_hex)?;
    let now = unix_now();
    let path = format!("/v1/vaults/{owner_hex}");
    let requester = extract_required_auth(v2, &headers, "DELETE", &path, &[], now)?;
    match service.delete_vault(&requester, &owner).await {
        Ok(_) => Ok(StatusCode::NO_CONTENT),
        Err(e) => Err(map_service_err(&service, Some(&requester), e).await),
    }
}

async fn submit_tombstone(
    State(service): State<NodeService>,
    Json(tombstone): Json<AccountTombstone>,
) -> Result<impl IntoResponse, ApiError> {
    service.submit_account_tombstone(tombstone).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_tombstone(
    State(service): State<NodeService>,
    AxumPath(rune_hex): AxumPath<String>,
) -> Result<impl IntoResponse, ApiError> {
    let rune_id = parse_rune_id(&rune_hex)?;
    match service.get_account_tombstone(&rune_id).await? {
        Some(ts) => Ok(Json(ts)),
        None => Err(NodeError::NotFound("no account tombstone".into()).into()),
    }
}

// -----------------------------------------------------------------------------
// WebSocket Real-time Subscriptions
// -----------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WsClientMsg {
    Auth {
        pubkey: PublicKeyBytes,
        timestamp: i64,
        signature: SignatureBytes,
        #[serde(default)]
        nonce: Option<String>,
        #[serde(default)]
        access_ticket: Option<String>,
        #[serde(default)]
        device_id: Option<String>,
        #[serde(default)]
        invisible: bool,
    },
    SubscribeGuild {
        guild_id: GuildId,
    },
    UnsubscribeGuild {
        guild_id: GuildId,
    },
    SubscribeMailbox,
    SubscribeVoiceRoom {
        room_id: String,
    },
    UnsubscribeVoiceRoom {
        room_id: String,
    },
    SubscribePresence {
        peers: Vec<RuneId>,
    },
    SetPresence {
        invisible: bool,
    },
    Ping,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum WsSubKey {
    UserMailbox(RuneId),
    Guild(GuildId),
    VoiceRoom(String),
    Presence(RuneId),
}

enum WsMuxCmd {
    Add {
        key: WsSubKey,
        rx: tokio::sync::broadcast::Receiver<NodePushEvent>,
    },
    Remove(WsSubKey),
    SetAuthedUser(RuneId),
}

async fn ws_upgrade(
    ws: WebSocketUpgrade,
    State((service, ws_slots)): State<(NodeService, Arc<Semaphore>)>,
) -> Response {
    let Ok(permit) = ws_slots.try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(MAX_WS_FRAME_BYTES)
        .max_frame_size(MAX_WS_FRAME_BYTES)
        .on_upgrade(move |socket| async move {
            let _ws_permit = permit;
            handle_ws_connection(socket, service).await;
        })
}

/// Single multiplexed subscription pump per WebSocket connection (replaces up to ~630 spawned
/// per-peer/guild/voice tasks with 1 task, tracks per-subscription generations to prevent
/// duplicate receivers across unsubscribe/re-subscribe cycles, guarantees `AccountTombstone` &
/// `PresenceChanged` survive `RecvError::Lagged`, and cleans up revoked guild subscriptions).
async fn run_ws_subscription_mux(
    mut cmd_rx: tokio::sync::mpsc::Receiver<WsMuxCmd>,
    out_tx: tokio::sync::mpsc::Sender<NodePushEvent>,
    service: NodeService,
    sub_guilds: Arc<tokio::sync::Mutex<HashSet<GuildId>>>,
) {
    use futures_util::stream::FuturesUnordered;

    async fn next_recv(
        key: WsSubKey,
        sub_gen: u64,
        mut rx: tokio::sync::broadcast::Receiver<NodePushEvent>,
    ) -> (
        WsSubKey,
        u64,
        tokio::sync::broadcast::Receiver<NodePushEvent>,
        Result<NodePushEvent, RecvError>,
    ) {
        let res = rx.recv().await;
        (key, sub_gen, rx, res)
    }

    let mut active_gens: HashMap<WsSubKey, u64> = HashMap::new();
    let mut next_gen: u64 = 1;
    let mut authed_user: Option<RuneId> = None;
    let mut futs = FuturesUnordered::new();

    loop {
        tokio::select! {
            cmd_opt = cmd_rx.recv() => {
                let Some(cmd) = cmd_opt else { break; };
                match cmd {
                    WsMuxCmd::SetAuthedUser(u) => {
                        authed_user = Some(u);
                    }
                    WsMuxCmd::Add { key, rx } => {
                        let sub_gen = next_gen;
                        next_gen = next_gen.wrapping_add(1).max(1);
                        active_gens.insert(key.clone(), sub_gen);
                        futs.push(next_recv(key, sub_gen, rx));
                    }
                    WsMuxCmd::Remove(key) => {
                        active_gens.remove(&key);
                    }
                }
            }
            Some((key, sub_gen, rx, res)) = futs.next(), if !futs.is_empty() => {
                if active_gens.get(&key) != Some(&sub_gen) {
                    // Unsubscribed or superseded by a newer generation -> drop stale receiver cleanly!
                    continue;
                }
                match res {
                    Ok(ev) => {
                        match &key {
                            WsSubKey::Guild(guild_id) => {
                                if matches!(ev, NodePushEvent::GuildConfigUpdated { .. })
                                    && let Some(user) = authed_user
                                    && service.authorize_guild_subscription(&user, guild_id).await.is_err()
                                {
                                    active_gens.remove(&key);
                                    sub_guilds.lock().await.remove(guild_id);
                                    let _ = out_tx
                                        .send(NodePushEvent::Error {
                                            code: "access_revoked".into(),
                                            message: format!("access revoked for guild:{}", guild_id.0),
                                        })
                                        .await;
                                    continue;
                                }
                            }
                            WsSubKey::UserMailbox(_) => {
                                let is_tombstone = matches!(ev, NodePushEvent::AccountTombstone { .. });
                                if out_tx.send(ev).await.is_err() || is_tombstone {
                                    break;
                                }
                                futs.push(next_recv(key, sub_gen, rx));
                                continue;
                            }
                            WsSubKey::VoiceRoom(_) | WsSubKey::Presence(_) => {}
                        }
                        if out_tx.send(ev).await.is_err() {
                            break;
                        }
                        futs.push(next_recv(key, sub_gen, rx));
                    }
                    Err(RecvError::Lagged(_)) => {
                        match &key {
                            WsSubKey::UserMailbox(user) => {
                                // Never lose an AccountTombstone across broadcast lag!
                                if let Ok(Some(ts)) = service.get_account_tombstone(user).await {
                                    let _ = out_tx.send(NodePushEvent::AccountTombstone { tombstone: ts }).await;
                                    break;
                                }
                                if out_tx
                                    .send(NodePushEvent::ResyncRequired {
                                        topic: format!("mailbox:{}", user.0),
                                    })
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            WsSubKey::Presence(peer) => {
                                // Re-emit authoritative live presence snapshot after lag!
                                let online = service.is_peer_online_now(peer, unix_now()).await;
                                if out_tx
                                    .send(NodePushEvent::PresenceChanged {
                                        rune_id: *peer,
                                        online,
                                    })
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            WsSubKey::Guild(gid) => {
                                if out_tx
                                    .send(NodePushEvent::ResyncRequired {
                                        topic: format!("guild:{}", gid.0),
                                    })
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            WsSubKey::VoiceRoom(rid) => {
                                if out_tx
                                    .send(NodePushEvent::ResyncRequired {
                                        topic: format!("voice:{rid}"),
                                    })
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        }
                        futs.push(next_recv(key, sub_gen, rx));
                    }
                    Err(RecvError::Closed) => {
                        if active_gens.get(&key) == Some(&sub_gen) {
                            active_gens.remove(&key);
                        }
                    }
                }
            }
        }
    }
}

async fn handle_ws_connection(socket: WebSocket, service: NodeService) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (out_tx, mut out_rx) = tokio::sync::mpsc::channel::<NodePushEvent>(256);

    let writer = tokio::spawn(async move {
        let mut keepalive = tokio::time::interval(Duration::from_secs(25));
        keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        keepalive.tick().await; // skip initial immediate tick
        loop {
            tokio::select! {
                ev_opt = out_rx.recv() => {
                    let Some(ev) = ev_opt else { break; };
                    let Ok(text) = serde_json::to_string(&ev) else {
                        continue;
                    };
                    if ws_tx.send(WsMessage::Text(text.into())).await.is_err() {
                        break;
                    }
                }
                _ = keepalive.tick() => {
                    if ws_tx.send(WsMessage::Ping(Bytes::new())).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    let sub_guilds: Arc<tokio::sync::Mutex<HashSet<GuildId>>> =
        Arc::new(tokio::sync::Mutex::new(HashSet::new()));
    let (mux_tx, mux_rx) = tokio::sync::mpsc::channel::<WsMuxCmd>(128);
    let mux_task = tokio::spawn(run_ws_subscription_mux(
        mux_rx,
        out_tx.clone(),
        service.clone(),
        Arc::clone(&sub_guilds),
    ));

    let mut authed_user: Option<RuneId> = None;
    let mut ws_device_key = format!("ws-{}", uuid::Uuid::new_v4());
    let mut ws_invisible = false;
    let mut sub_voices: HashSet<String> = HashSet::new();
    let mut sub_presence: HashSet<RuneId> = HashSet::new();
    let mut subscribed_mailbox = false;
    let mut tombstone_rx: Option<tokio::sync::broadcast::Receiver<NodePushEvent>> = None;
    let mut presence_refresh = tokio::time::interval(Duration::from_secs(25));
    presence_refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    presence_refresh.tick().await;

    loop {
        let next_frame = if authed_user.is_none() {
            match tokio::time::timeout(WS_AUTH_TIMEOUT, ws_rx.next()).await {
                Ok(frame) => frame,
                Err(_) => {
                    let _ = out_tx
                        .send(NodePushEvent::Error {
                            code: "auth_timeout".into(),
                            message: "authentication timed out".into(),
                        })
                        .await;
                    break;
                }
            }
        } else if let Some(ts_rx) = tombstone_rx.as_mut() {
            tokio::select! {
                ev = ts_rx.recv() => {
                    match ev {
                        Ok(ts @ NodePushEvent::AccountTombstone { .. }) => {
                            let _ = out_tx.send(ts).await;
                            break;
                        }
                        Err(RecvError::Lagged(_)) => {
                            if let Some(u) = authed_user
                                && let Ok(Some(ts)) = service.get_account_tombstone(&u).await
                            {
                                let _ = out_tx.send(NodePushEvent::AccountTombstone { tombstone: ts }).await;
                                break;
                            }
                        }
                        _ => {}
                    }
                    continue;
                }
                _ = presence_refresh.tick() => {
                    if let Some(u) = authed_user {
                        service.set_ws_device_presence(u, &ws_device_key, ws_invisible, unix_now()).await;
                    }
                    continue;
                }
                frame = ws_rx.next() => frame,
            }
        } else {
            ws_rx.next().await
        };

        let Some(Ok(frame)) = next_frame else {
            break;
        };

        let WsMessage::Text(text) = frame else {
            if matches!(frame, WsMessage::Close(_)) {
                break;
            }
            if matches!(frame, WsMessage::Pong(_))
                && let Some(u) = authed_user
            {
                service
                    .set_ws_device_presence(u, &ws_device_key, ws_invisible, unix_now())
                    .await;
            }
            continue;
        };

        let msg: WsClientMsg = match serde_json::from_str(&text) {
            Ok(m) => m,
            Err(e) => {
                let _ = out_tx
                    .send(NodePushEvent::Error {
                        code: "bad_request".into(),
                        message: e.to_string(),
                    })
                    .await;
                continue;
            }
        };

        match msg {
            WsClientMsg::Auth {
                pubkey,
                timestamp,
                signature,
                nonce,
                access_ticket,
                device_id,
                invisible,
            } => {
                if authed_user.is_some() {
                    let _ = out_tx
                        .send(NodePushEvent::Error {
                            code: "already_authenticated".into(),
                            message: "re-authentication on an active WebSocket is not allowed".into(),
                        })
                        .await;
                    break;
                }
                let now = unix_now();
                let auth_res = match nonce.as_deref() {
                    Some(n) if !n.is_empty() => {
                        match verify_signed_request_v2(
                            &pubkey,
                            timestamp,
                            n,
                            &signature,
                            "WS",
                            "/v1/ws",
                            &[],
                            now,
                        ) {
                            Ok(u) => service
                                .record_http_replay_nonce(&pubkey, n, timestamp, now)
                                .await
                                .map(|()| u),
                            Err(e) => Err(e),
                        }
                    }
                    _ => verify_signed_request(&pubkey, timestamp, &signature, "WS", "/v1/ws", &[], now),
                };
                match auth_res {
                    Ok(rune_id) => {
                        if let Ok(Some(ts)) = service.get_account_tombstone(&rune_id).await {
                            let _ = out_tx
                                .send(NodePushEvent::AccountTombstone { tombstone: ts })
                                .await;
                            break;
                        }
                        let parsed_ticket = match access_ticket.as_deref() {
                            Some(raw) if !raw.trim().is_empty() => {
                                match URL_SAFE_NO_PAD
                                    .decode(raw.trim())
                                    .ok()
                                    .and_then(|b| postcard::from_bytes::<NodeAccessTicket>(&b).ok())
                                {
                                    Some(t) => Some(t),
                                    None => {
                                        let _ = out_tx
                                            .send(NodePushEvent::Error {
                                                code: "bad_request".into(),
                                                message: "malformed access_ticket".into(),
                                            })
                                            .await;
                                        break;
                                    }
                                }
                            }
                            _ => None,
                        };
                        if let Err(e) =
                            service.check_ws_admission(&rune_id, parsed_ticket.as_ref(), now)
                        {
                            let _ = out_tx
                                .send(NodePushEvent::Error {
                                    code: "forbidden".into(),
                                    message: e.to_string(),
                                })
                                .await;
                            break;
                        }
                        if let Some(d) = device_id
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty() && s.len() <= 96)
                        {
                            ws_device_key = d;
                        }
                        ws_invisible = invisible;
                        authed_user = Some(rune_id);
                        let _ = mux_tx.send(WsMuxCmd::SetAuthedUser(rune_id)).await;
                        tombstone_rx = Some(service.hub().subscribe_user(rune_id).await);
                        service
                            .set_ws_device_presence(rune_id, &ws_device_key, ws_invisible, now)
                            .await;
                        let _ = out_tx.send(NodePushEvent::Authenticated { rune_id }).await;
                    }
                    Err(e) => {
                        let _ = out_tx
                            .send(NodePushEvent::Error {
                                code: "unauthorized".into(),
                                message: e.to_string(),
                            })
                            .await;
                        break;
                    }
                }
            }
            WsClientMsg::SetPresence { invisible } => {
                let Some(user) = authed_user else { continue };
                ws_invisible = invisible;
                service
                    .set_ws_device_presence(user, &ws_device_key, ws_invisible, unix_now())
                    .await;
            }
            WsClientMsg::Ping => {
                if let Some(user) = authed_user {
                    service
                        .set_ws_device_presence(user, &ws_device_key, ws_invisible, unix_now())
                        .await;
                }
                let _ = out_tx.send(NodePushEvent::Pong).await;
            }
            WsClientMsg::SubscribeGuild { guild_id } => {
                let Some(user) = authed_user else {
                    let _ = out_tx
                        .send(NodePushEvent::Error {
                            code: "unauthorized".into(),
                            message: "authenticate first".into(),
                        })
                        .await;
                    continue;
                };
                {
                    let sg = sub_guilds.lock().await;
                    if sg.contains(&guild_id) {
                        continue;
                    }
                    if sg.len() >= MAX_WS_SUBSCRIPTIONS_PER_CONN {
                        let _ = out_tx
                            .send(NodePushEvent::Error {
                                code: "limit_exceeded".into(),
                                message: "too many active subscriptions".into(),
                            })
                            .await;
                        continue;
                    }
                }
                if let Err(e) = service.authorize_guild_subscription(&user, &guild_id).await {
                    let _ = out_tx
                        .send(NodePushEvent::Error {
                            code: "forbidden".into(),
                            message: e.to_string(),
                        })
                        .await;
                    continue;
                }
                let rx = service.hub().subscribe_guild(guild_id).await;
                let topic = format!("guild:{}", guild_id.0);
                sub_guilds.lock().await.insert(guild_id);
                let _ = mux_tx
                    .send(WsMuxCmd::Add {
                        key: WsSubKey::Guild(guild_id),
                        rx,
                    })
                    .await;
                let _ = out_tx.send(NodePushEvent::Subscribed { topic }).await;
            }
            WsClientMsg::UnsubscribeGuild { guild_id } => {
                if sub_guilds.lock().await.remove(&guild_id) {
                    let _ = mux_tx.send(WsMuxCmd::Remove(WsSubKey::Guild(guild_id))).await;
                    let _ = out_tx
                        .send(NodePushEvent::Unsubscribed {
                            topic: format!("guild:{}", guild_id.0),
                        })
                        .await;
                }
            }
            WsClientMsg::SubscribeVoiceRoom { room_id } => {
                let Some(user) = authed_user else {
                    let _ = out_tx
                        .send(NodePushEvent::Error {
                            code: "unauthorized".into(),
                            message: "authenticate first".into(),
                        })
                        .await;
                    continue;
                };
                if room_id.is_empty() || room_id.len() > 256 || sub_voices.contains(&room_id) {
                    continue;
                }
                if sub_voices.len() >= 16 {
                    let _ = out_tx
                        .send(NodePushEvent::Error {
                            code: "limit_exceeded".into(),
                            message: "too many active voice room subscriptions".into(),
                        })
                        .await;
                    continue;
                }
                if let Err(e) = service
                    .get_room_voice_states(&user, &room_id, unix_now())
                    .await
                {
                    let _ = out_tx
                        .send(NodePushEvent::Error {
                            code: "forbidden".into(),
                            message: e.to_string(),
                        })
                        .await;
                    continue;
                }
                let rx = service.hub().subscribe_voice_room(room_id.clone()).await;
                let topic = format!("voice:{room_id}");
                sub_voices.insert(room_id.clone());
                let _ = mux_tx
                    .send(WsMuxCmd::Add {
                        key: WsSubKey::VoiceRoom(room_id),
                        rx,
                    })
                    .await;
                let _ = out_tx.send(NodePushEvent::Subscribed { topic }).await;
            }
            WsClientMsg::UnsubscribeVoiceRoom { room_id } => {
                if sub_voices.remove(&room_id) {
                    let _ = mux_tx
                        .send(WsMuxCmd::Remove(WsSubKey::VoiceRoom(room_id.clone())))
                        .await;
                    let _ = out_tx
                        .send(NodePushEvent::Unsubscribed {
                            topic: format!("voice:{room_id}"),
                        })
                        .await;
                }
            }
            WsClientMsg::SubscribePresence { peers } => {
                let Some(_user) = authed_user else {
                    let _ = out_tx
                        .send(NodePushEvent::Error {
                            code: "unauthorized".into(),
                            message: "authenticate first".into(),
                        })
                        .await;
                    continue;
                };
                let desired: HashSet<RuneId> = peers.into_iter().take(512).collect();
                let to_remove: Vec<RuneId> = sub_presence
                    .iter()
                    .filter(|p| !desired.contains(*p))
                    .copied()
                    .collect();
                for p in to_remove {
                    sub_presence.remove(&p);
                    let _ = mux_tx.send(WsMuxCmd::Remove(WsSubKey::Presence(p))).await;
                }
                let now = unix_now();
                for peer in desired {
                    if !sub_presence.insert(peer) {
                        continue;
                    }
                    let rx = service.hub().subscribe_presence(peer).await;
                    let is_online = service.is_peer_online_now(&peer, now).await;
                    if is_online {
                        let _ = out_tx
                            .send(NodePushEvent::PresenceChanged {
                                rune_id: peer,
                                online: true,
                            })
                            .await;
                    }
                    let _ = mux_tx
                        .send(WsMuxCmd::Add {
                            key: WsSubKey::Presence(peer),
                            rx,
                        })
                        .await;
                }
            }
            WsClientMsg::SubscribeMailbox => {
                let Some(user) = authed_user else {
                    let _ = out_tx
                        .send(NodePushEvent::Error {
                            code: "unauthorized".into(),
                            message: "authenticate first".into(),
                        })
                        .await;
                    continue;
                };
                if subscribed_mailbox {
                    continue;
                }
                subscribed_mailbox = true;
                let rx = service.hub().subscribe_user(user).await;
                let topic = format!("mailbox:{}", user.0);
                let _ = mux_tx
                    .send(WsMuxCmd::Add {
                        key: WsSubKey::UserMailbox(user),
                        rx,
                    })
                    .await;
                let _ = out_tx.send(NodePushEvent::Subscribed { topic }).await;
            }
        }
    }

    if let Some(u) = authed_user {
        let now = unix_now();
        service
            .clear_ws_device_voice(&u, &ws_device_key, now)
            .await;
        service
            .clear_ws_device_presence(&u, &ws_device_key, now)
            .await;
    }
    drop(mux_tx);
    mux_task.abort();
    drop(out_tx);
    let _ = writer.await;
}

// -----------------------------------------------------------------------------
// Signed Release Mirroring HTTP Endpoints (`/v1/updates/...`)
// -----------------------------------------------------------------------------

#[derive(Deserialize)]
struct ReleaseChunkQuery {
    #[serde(default)]
    offset: u64,
    #[serde(default = "default_release_chunk_len")]
    len: u32,
}

fn default_release_chunk_len() -> u32 {
    256 * 1024
}

async fn get_release_manifest(
    State(service): State<NodeService>,
) -> Result<Json<rune_updater::manifest::ReleaseManifest>, ApiError> {
    let manifest = service
        .get_release_manifest()?
        .ok_or_else(|| NodeError::NotFound("no release manifest cached on this node".into()))?;
    Ok(Json(manifest))
}

async fn put_release_manifest(
    State(service): State<NodeService>,
    Json(manifest): Json<rune_updater::manifest::ReleaseManifest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let updated = service.put_release_manifest(manifest)?;
    Ok(Json(serde_json::json!({ "status": "ok", "updated": updated })))
}

async fn put_release_artifact(
    State(service): State<NodeService>,
    AxumPath(blake3_hex): AxumPath<String>,
    body: axum::body::Body,
) -> Result<Json<serde_json::Value>, ApiError> {
    // Validate `mirror_releases`, signed manifest, and expected artifact size BEFORE reading a single byte!
    let (_version, expected) = service.prepare_release_artifact_upload(&blake3_hex)?;
    let max_size = (expected.size_bytes as usize).min(128 * 1024 * 1024);
    let collected = axum::body::to_bytes(body, max_size)
        .await
        .map_err(|_| {
            NodeError::BlobTooLarge {
                size: expected.size_bytes.saturating_add(1),
                max_allowed: expected.size_bytes,
            }
        })?;
    if collected.len() as u64 != expected.size_bytes {
        return Err(NodeError::BadRequest(format!(
            "artifact size mismatch: expected {} bytes, got {}",
            expected.size_bytes,
            collected.len()
        ))
        .into());
    }
    let size_bytes = collected.len();
    let svc_clone = service.clone();
    let b3_clone = blake3_hex.clone();
    tokio::task::spawn_blocking(move || svc_clone.put_release_artifact(&b3_clone, &collected))
        .await
        .map_err(|e| NodeError::Io(std::io::Error::other(e.to_string())))??;
    Ok(Json(serde_json::json!({ "status": "ok", "size_bytes": size_bytes })))
}

async fn get_release_artifact_chunk(
    State(service): State<NodeService>,
    AxumPath(blake3_hex): AxumPath<String>,
    Query(q): Query<ReleaseChunkQuery>,
) -> Result<Response, ApiError> {
    let svc_clone = service.clone();
    let offset = q.offset;
    let len = q.len;
    let (total_size, data) =
        tokio::task::spawn_blocking(move || svc_clone.get_release_chunk(&blake3_hex, offset, len))
            .await
            .map_err(|e| NodeError::Io(std::io::Error::other(e.to_string())))??;
    let mut resp = Response::new(axum::body::Body::from(data));
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(val) = HeaderValue::from_str(&total_size.to_string()) {
        resp.headers_mut().insert("x-rune-total-size", val);
    }
    Ok(resp)
}
