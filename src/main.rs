mod config;
mod constant;
mod delivery;
mod helper;
mod infrastructure;
mod model;
mod repository;
mod service;
mod state;
mod usecase;

pub use state::AppState;

use std::time::Duration;

use crate::config::AppConfig;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "idebox_api=info,tower_http=info".into()),
        )
        .init();

    let config = AppConfig::from_env();

    let db = infrastructure::database::init_db(&config.database_url)
        .await
        .expect("failed to initialize PostgreSQL database");

    if let (Some(admin_user), Some(admin_pass)) = (
        config.admin_username.as_deref(),
        config.admin_password.as_deref(),
    ) {
        usecase::auth::seed_admin_user(&db, admin_user, admin_pass).await;
    }

    usecase::docs::seed_default_docs_if_empty(&db).await;

    // Periodic cleanup of expired burn-after-reading secrets & sessions (every 10 minutes)
    let cleanup_pool = db.clone();
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(600));
        loop {
            ticker.tick().await;
            usecase::secret::cleanup_expired_secrets(&cleanup_pool).await;
            usecase::auth::cleanup_expired_sessions(&cleanup_pool).await;
            usecase::playground::common::cleanup_expired_sessions(&cleanup_pool).await;
        }
    });

    let port = config.port;
    let state = AppState::from_config(db, config);
    infrastructure::storage::settings::init_runtime(&state).await;
    let active_minio = state.media_config.read().await.storage.minio.clone();
    if let Some(minio_cfg) = active_minio {
        if let Err(e) = infrastructure::storage::minio::ensure_bucket(&minio_cfg).await {
            tracing::warn!("{e}");
        }
    }
    delivery::http::routes::serve(state, port).await;
}
