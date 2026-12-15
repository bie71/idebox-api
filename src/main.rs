mod bins;
mod db;
mod inspect;
mod news;
mod short;
mod ssrf;

use axum::{
    extract::State,
    http::{header, Method},
    routing::{any, get, post},
    Json, Router,
};
use serde::Serialize;
use std::{net::SocketAddr, sync::Arc, time::Instant};
use tokio::sync::RwLock;
use tower_http::{
    cors::{Any, CorsLayer},
    limit::RequestBodyLimitLayer,
    trace::TraceLayer,
};

#[derive(Clone)]
pub struct AppState {
    pub db: db::DbPool,
    pub started_at: Instant,
    pub public_base_url: String,
    pub news_cache: Arc<RwLock<Option<news::NewsCacheEntry>>>,
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    service: &'static str,
    version: &'static str,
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
            "POST /v1/bins",
            "ANY  /v1/hook/{bin_id}",
            "GET  /v1/bins/{bin_id}/requests",
            "DELETE /v1/bins/{bin_id}/requests",
            "POST /v1/short",
            "GET  /s/{code}",
            "GET  /v1/short/{code}/stats",
            "GET  /v1/news",
        ],
    })
}

async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        service: "idebox-api",
        version: env!("CARGO_PKG_VERSION"),
        uptime_seconds: state.started_at.elapsed().as_secs(),
    })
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
    let db_path = std::env::var("DB_PATH").unwrap_or_else(|_| "/data/idebox.db".to_string());
    let public_base_url = std::env::var("PUBLIC_BASE_URL")
        .unwrap_or_else(|_| "https://api.idebox.my.id".to_string())
        .trim_end_matches('/')
        .to_string();

    let db = db::init_db(&db_path).expect("failed to initialize SQLite database");

    let state = AppState {
        db,
        started_at: Instant::now(),
        public_base_url,
        news_cache: Arc::new(RwLock::new(None)),
    };

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([Method::GET, Method::POST, Method::DELETE, Method::OPTIONS])
        .allow_headers([header::CONTENT_TYPE, header::AUTHORIZATION]);

    let app = Router::new()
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
        .layer(RequestBodyLimitLayer::new(128 * 1024))
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    tracing::info!("idebox-api listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
