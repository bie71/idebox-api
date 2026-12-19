use axum::{
    extract::{DefaultBodyLimit, Request, State},
    http::{header, HeaderValue, Method},
    middleware::{self, Next},
    response::Response,
    routing::{any, delete, get, patch, post},
    Json, Router,
};
use serde::Serialize;
use std::net::SocketAddr;
use tower_http::{
    cors::{AllowOrigin, CorsLayer},
    limit::RequestBodyLimitLayer,
    trace::TraceLayer,
};

use crate::{auth, bins, contact, docs, grpc, inspect, logs, media, news, playground, proxy, secret, short, site, vps, AppState};

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    service: &'static str,
    version: &'static str,
    database: &'static str,
    uptime_seconds: u64,
}

#[derive(Serialize)]
struct IndexResponse {
    service: &'static str,
    status: &'static str,
}

async fn index() -> Json<IndexResponse> {
    Json(IndexResponse {
        service: "idebox-api",
        status: "ok",
    })
}

async fn no_store_cache(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    res.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    res
}

async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    let db_ok = sqlx::query("SELECT 1").execute(&state.db).await.is_ok();
    Json(HealthResponse {
        status: if db_ok { "ok" } else { "degraded" },
        service: "idebox-api",
        version: env!("CARGO_PKG_VERSION"),
        database: if db_ok { "postgres:ok" } else { "postgres:error" },
        uptime_seconds: state.started_at.elapsed().as_secs(),
    })
}

pub fn build_router(state: AppState) -> Router {
    let max_upload_bytes = state.max_upload_bytes;
    let cors_origins: Vec<HeaderValue> = state
        .app_allowed_origins
        .iter()
        .chain(state.admin_allowed_origins.iter())
        .filter_map(|o| HeaderValue::from_str(o).ok())
        .collect();

    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::list(cors_origins))
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([header::CONTENT_TYPE, header::AUTHORIZATION]);

    let upload_router = Router::new()
        .route("/v1/media/upload", post(media::upload_media))
        .layer(DefaultBodyLimit::max(max_upload_bytes + 4 * 1024 * 1024));

    let playground_upload_router = Router::new()
        .route(
            "/v1/playground/media/upload",
            post(playground::upload_playground_media),
        )
        .route(
            "/v1/playground/profile/avatar",
            post(playground::upload_profile_avatar),
        )
        .layer(DefaultBodyLimit::max(6 * 1024 * 1024));

    let playground_inbox_router = Router::new()
        .route(
            "/v1/playground/inbox/conversations",
            get(playground::list_inbox_conversations).post(playground::open_inbox_conversation),
        )
        .route(
            "/v1/playground/inbox/conversations/{id}/messages",
            get(playground::list_inbox_messages).post(playground::send_inbox_message),
        )
        .route(
            "/v1/playground/inbox/conversations/{id}/read",
            post(playground::mark_inbox_conversation_read),
        )
        .route(
            "/v1/playground/inbox/media/{id}",
            get(playground::serve_inbox_media),
        )
        .route(
            "/v1/playground/inbox/messages/{id}/open",
            post(playground::open_inbox_view_once),
        )
        .route(
            "/v1/playground/inbox/unread",
            get(playground::inbox_unread_summary),
        )
        .layer(DefaultBodyLimit::max(6 * 1024 * 1024))
        .route_layer(middleware::from_fn(no_store_cache));

    let proxy_router = Router::new()
        .route("/v1/proxy", post(proxy::proxy_http))
        .route("/v1/grpc/reflect", post(grpc::grpc_reflect))
        .route("/v1/grpc/invoke", post(grpc::grpc_invoke))
        .layer(DefaultBodyLimit::max(15 * 1024 * 1024))
        .layer(RequestBodyLimitLayer::new(15 * 1024 * 1024));

    let api_router = Router::new()
        .route("/", get(index))
        .route("/health", get(health))
        .route("/v1/inspect/dns", get(inspect::inspect_dns))
        .route("/v1/inspect/ssl", get(inspect::inspect_ssl))
        .route("/v1/inspect/http", get(inspect::inspect_http))
        .route("/v1/bins", post(bins::create_bin))
        .route("/v1/hook/{bin_id}", any(bins::capture_hook_root))
        .route("/v1/hook/{bin_id}/{*subpath}", any(bins::capture_hook_subpath))
        .route(
            "/v1/bins/{bin_id}/requests",
            get(bins::list_bin_requests).delete(bins::clear_bin_requests),
        )
        .route("/v1/short", post(short::create_short))
        .route("/s/{code}", get(short::redirect_short))
        .route("/v1/short/{code}/stats", get(short::short_stats))
        .route("/v1/news", get(news::get_news))
        .route("/v1/auth/login", post(auth::login))
        .route("/v1/auth/me", get(auth::me))
        .route("/v1/auth/logout", post(auth::logout))
        .route("/v1/users", get(auth::list_users).post(auth::create_user))
        .route(
            "/v1/users/{id}",
            axum::routing::put(auth::update_user).delete(auth::delete_user),
        )
        .route("/v1/contact", post(contact::submit_contact))
        .route("/v1/contact/messages", get(contact::list_contact_messages))
        .route(
            "/v1/contact/messages/{id}",
            delete(contact::delete_contact_message),
        )
        .route("/v1/secret", post(secret::create_secret))
        .route("/v1/secret/{id}/meta", get(secret::secret_meta))
        .route("/v1/secret/{id}/burn", post(secret::burn_secret))
        .route("/v1/logs", get(logs::list_logs).delete(logs::clear_logs))
        .route(
            "/v1/site/config",
            get(site::get_site_config)
                .put(site::save_site_config)
                .delete(site::reset_site_config),
        )
        .route("/v1/docs", get(docs::list_docs).post(docs::create_doc))
        .route(
            "/v1/docs/{id}",
            axum::routing::put(docs::update_doc).delete(docs::delete_doc),
        )
        .route("/v1/docs/reset-defaults", post(docs::reset_default_docs))
        .route("/v1/media/status", get(media::media_status))
        .route(
            "/v1/media/config",
            axum::routing::put(media::save_media_config).delete(media::reset_media_config),
        )
        .route("/v1/media", get(media::list_media))
        .route(
            "/v1/media/{id}",
            get(media::serve_media)
                .patch(media::update_media)
                .delete(media::delete_media),
        )
        .route("/v1/auth/google/config", get(playground::google_auth_config))
        .route("/v1/auth/google", post(playground::google_login))
        .route("/v1/auth/google/logout", post(playground::google_logout))
        .route("/v1/auth/local/register", post(playground::local_register))
        .route("/v1/auth/local/login", post(playground::local_login))
        .route("/v1/playground/profile", patch(playground::update_profile))
        .route("/v1/playground/account", delete(playground::close_account))
        .route(
            "/v1/playground/posts/{id}",
            patch(playground::update_post_visibility).delete(playground::delete_post),
        )
        .route(
            "/v1/playground/media/{id}",
            get(playground::serve_private_media),
        )
        .route("/v1/playground/friends", get(playground::list_friends))
        .route(
            "/v1/playground/friends/discover",
            get(playground::discover_users),
        )
        .route(
            "/v1/playground/friends/request",
            post(playground::send_friend_request),
        )
        .route(
            "/v1/playground/friends/{user_id}/accept",
            post(playground::accept_friend_request),
        )
        .route(
            "/v1/playground/friends/{user_id}",
            delete(playground::remove_or_reject_friend),
        )
        .route(
            "/v1/playground/posts/{id}/react",
            post(playground::toggle_reaction),
        )
        .route(
            "/v1/playground/admin/users",
            get(playground::admin_list_users),
        )
        .route(
            "/v1/playground/admin/users/{id}",
            patch(playground::admin_update_user_status),
        )
        .route(
            "/v1/playground/admin/posts",
            get(playground::admin_list_posts),
        )
        .route(
            "/v1/playground/admin/posts/{id}",
            delete(playground::admin_delete_post),
        )
        .route(
            "/v1/playground/admin/comments/{id}",
            delete(playground::admin_delete_comment),
        )
        .route("/v1/admin/vps/status", get(vps::get_vps_status))
        .layer(RequestBodyLimitLayer::new(128 * 1024));

    let no_store_router = Router::new()
        .route("/v1/auth/google/me", get(playground::google_me))
        .route(
            "/v1/playground/settings",
            axum::routing::put(playground::update_settings),
        )
        .route(
            "/v1/playground/posts",
            get(playground::list_posts).post(playground::create_post),
        )
        .route(
            "/v1/playground/users/{id}",
            get(playground::get_playground_user),
        )
        .route(
            "/v1/playground/posts/{id}/comments",
            get(playground::list_comments).post(playground::create_comment),
        )
        .route(
            "/v1/playground/comments/{id}",
            patch(playground::update_comment).delete(playground::delete_comment),
        )
        .layer(RequestBodyLimitLayer::new(128 * 1024))
        .route_layer(middleware::from_fn(no_store_cache));

    Router::new()
        .merge(api_router)
        .merge(no_store_router)
        .merge(proxy_router)
        .merge(upload_router)
        .merge(playground_upload_router)
        .merge(playground_inbox_router)
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

pub async fn serve(state: AppState, port: u16) {
    let app = build_router(state);
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    tracing::info!("idebox-api listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
