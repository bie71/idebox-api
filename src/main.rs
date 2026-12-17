mod auth;
mod bins;
mod contact;
mod db;
mod docs;
mod grpc;
mod inspect;
mod logs;
mod media;
mod news;
mod playground;
mod proxy;
mod secret;
mod short;
mod site;
mod ssrf;
mod vps;

use axum::{
    extract::{DefaultBodyLimit, State},
    http::{header, HeaderValue, Method},
    routing::{any, delete, get, patch, post},
    Json, Router,
};
use serde::Serialize;
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, RwLock};
use tower_http::{
    cors::{AllowOrigin, CorsLayer},
    limit::RequestBodyLimitLayer,
    trace::TraceLayer,
};

#[derive(Clone)]
pub struct AppState {
    pub db: db::DbPool,
    pub started_at: Instant,
    pub public_base_url: String,
    pub news_cache: Arc<RwLock<Option<news::NewsCacheEntry>>>,
    pub contact_rate_limiter: contact::RateLimiter,
    pub login_rate_limiter: auth::LoginRateLimiter,
    pub proxy_rate_limiter: proxy::ProxyRateLimiter,
    pub playground_rate_limiter: playground::PlaygroundRateLimiter,
    pub vps_rate_limiter: vps::VpsRateLimiter,
    pub telegram_bot_token: Option<String>,
    pub telegram_chat_id: Option<String>,
    pub admin_token: Option<String>,
    pub admin_allowed_origins: Vec<String>,
    pub google_oauth_client_id: Option<String>,
    pub drive_config: Option<media::DriveConfig>,
    pub drive_token_cache: Arc<RwLock<Option<media::CachedAccessToken>>>,
}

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
    endpoints: &'static [&'static str],
}

async fn index() -> Json<IndexResponse> {
    Json(IndexResponse {
        service: "idebox-api",
        endpoints: &[
            "GET  /health",
            "GET  /v1/inspect/dns?host=example.com",
            "GET  /v1/inspect/ssl?host=example.com&port=443",
            "GET  /v1/inspect/http?url=https://example.com",
            "POST /v1/proxy",
            "POST /v1/grpc/reflect",
            "POST /v1/grpc/invoke",
            "POST /v1/bins",
            "ANY  /v1/hook/{bin_id}",
            "GET  /v1/bins/{bin_id}/requests",
            "DELETE /v1/bins/{bin_id}/requests",
            "POST /v1/short",
            "GET  /s/{code}",
            "GET  /v1/short/{code}/stats",
            "GET  /v1/news",
            "POST /v1/auth/login",
            "GET  /v1/auth/me",
            "POST /v1/auth/logout",
            "GET  /v1/users",
            "POST /v1/users",
            "PUT  /v1/users/{id}",
            "DELETE /v1/users/{id}",
            "POST /v1/contact",
            "GET  /v1/contact/messages",
            "DELETE /v1/contact/messages/{id}",
            "POST /v1/secret",
            "GET  /v1/secret/{id}/meta",
            "POST /v1/secret/{id}/burn",
            "GET  /v1/logs",
            "DELETE /v1/logs",
            "GET  /v1/site/config",
            "PUT  /v1/site/config",
            "DELETE /v1/site/config",
            "GET  /v1/docs",
            "POST /v1/docs",
            "PUT  /v1/docs/{id}",
            "DELETE /v1/docs/{id}",
            "POST /v1/docs/reset-defaults",
            "GET  /v1/media/status",
            "GET  /v1/media",
            "POST /v1/media/upload",
            "GET  /v1/media/{id}",
            "PATCH /v1/media/{id}",
            "DELETE /v1/media/{id}",
        ],
    })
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

fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn parse_origin_list(env_key: &str, defaults: &[&str]) -> Vec<String> {
    let mut items: Vec<String> = defaults.iter().map(|s| (*s).to_string()).collect();
    if let Some(extra) = non_empty_env(env_key) {
        for raw in extra.split(',') {
            let trimmed = raw.trim().trim_end_matches('/').to_string();
            if !trimmed.is_empty() && !items.iter().any(|x| x.eq_ignore_ascii_case(&trimmed)) {
                items.push(trimmed);
            }
        }
    }
    items
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "idebox_api=info,tower_http=info".into()),
        )
        .init();

    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3100);
    let database_url = std::env::var("DATABASE_URL")
        .expect("DATABASE_URL environment variable must be set (e.g. postgres://user:pass@host:5432/idebox)");
    let public_base_url = std::env::var("PUBLIC_BASE_URL")
        .unwrap_or_else(|_| "https://api.idebox.my.id".to_string())
        .trim_end_matches('/')
        .to_string();

    let db = db::init_db(&database_url)
        .await
        .expect("failed to initialize PostgreSQL database");

    if let (Some(admin_user), Some(admin_pass)) = (
        non_empty_env("ADMIN_USERNAME"),
        non_empty_env("ADMIN_PASSWORD"),
    ) {
        auth::seed_admin_user(&db, &admin_user, &admin_pass).await;
    }

    docs::seed_default_docs_if_empty(&db).await;

    // Periodic cleanup of expired burn-after-reading secrets & admin sessions (every 10 minutes)
    let cleanup_pool = db.clone();
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(600));
        loop {
            ticker.tick().await;
            secret::cleanup_expired_secrets(&cleanup_pool).await;
            auth::cleanup_expired_sessions(&cleanup_pool).await;
            playground::cleanup_expired_sessions(&cleanup_pool).await;
        }
    });

    let max_upload_mb: usize = non_empty_env("MAX_UPLOAD_MB")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(25)
        .clamp(1, 1024);
    let max_upload_bytes = max_upload_mb * 1024 * 1024;

    let drive_config = match (
        non_empty_env("GDRIVE_CLIENT_ID"),
        non_empty_env("GDRIVE_CLIENT_SECRET"),
        non_empty_env("GDRIVE_REFRESH_TOKEN"),
    ) {
        (Some(client_id), Some(client_secret), Some(refresh_token)) => {
            tracing::info!(
                "Google Drive media storage enabled (max upload: {} MB)",
                max_upload_mb
            );
            Some(media::DriveConfig {
                client_id,
                client_secret,
                refresh_token,
                folder_id: non_empty_env("GDRIVE_FOLDER_ID"),
                playground_folder_id: non_empty_env("GDRIVE_PLAYGROUND_FOLDER_ID"),
                max_upload_bytes,
            })
        }
        _ => None,
    };

    let admin_allowed_origins = parse_origin_list(
        "ADMIN_ALLOWED_ORIGINS",
        &["https://www.idebox.my.id", "https://idebox.my.id"],
    );
    let app_allowed_origins = parse_origin_list(
        "ALLOWED_ORIGINS",
        &[
            "https://www.idebox.my.id",
            "https://idebox.my.id",
            "https://playground.idebox.my.id",
            "https://mock.idebox.my.id",
        ],
    );
    let cors_origins: Vec<HeaderValue> = app_allowed_origins
        .iter()
        .chain(admin_allowed_origins.iter())
        .filter_map(|o| HeaderValue::from_str(o).ok())
        .collect();

    let state = AppState {
        db,
        started_at: Instant::now(),
        public_base_url,
        news_cache: Arc::new(RwLock::new(None)),
        contact_rate_limiter: Arc::new(Mutex::new(HashMap::new())),
        login_rate_limiter: Arc::new(Mutex::new(HashMap::new())),
        proxy_rate_limiter: Arc::new(Mutex::new(HashMap::new())),
        playground_rate_limiter: Arc::new(Mutex::new(HashMap::new())),
        vps_rate_limiter: Arc::new(Mutex::new(HashMap::new())),
        telegram_bot_token: non_empty_env("TELEGRAM_BOT_TOKEN"),
        telegram_chat_id: non_empty_env("TELEGRAM_CHAT_ID"),
        admin_token: non_empty_env("ADMIN_TOKEN"),
        admin_allowed_origins,
        google_oauth_client_id: non_empty_env("GOOGLE_OAUTH_CLIENT_ID")
            .or_else(|| non_empty_env("GDRIVE_CLIENT_ID")),
        drive_config,
        drive_token_cache: Arc::new(RwLock::new(None)),
    };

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
        .route("/v1/media", get(media::list_media))
        .route(
            "/v1/media/{id}",
            get(media::serve_media)
                .patch(media::update_media)
                .delete(media::delete_media),
        )
        .route("/v1/auth/google/config", get(playground::google_auth_config))
        .route("/v1/auth/google", post(playground::google_login))
        .route("/v1/auth/google/me", get(playground::google_me))
        .route("/v1/auth/google/logout", post(playground::google_logout))
        .route("/v1/playground/profile", patch(playground::update_profile))
        .route("/v1/playground/account", delete(playground::close_account))
        .route(
            "/v1/playground/posts",
            get(playground::list_posts).post(playground::create_post),
        )
        .route(
            "/v1/playground/posts/{id}",
            patch(playground::update_post_visibility).delete(playground::delete_post),
        )
        .route(
            "/v1/playground/media/{id}",
            get(playground::serve_private_media),
        )
        .route(
            "/v1/playground/friends",
            get(playground::list_friends),
        )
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
            "/v1/playground/posts/{id}/comments",
            get(playground::list_comments).post(playground::create_comment),
        )
        .route(
            "/v1/playground/comments/{id}",
            patch(playground::update_comment).delete(playground::delete_comment),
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

    let app = Router::new()
        .merge(api_router)
        .merge(proxy_router)
        .merge(upload_router)
        .merge(playground_upload_router)
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    tracing::info!("idebox-api listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
