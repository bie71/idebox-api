use crate::{model::system::{HealthResponse, IndexResponse}, repository::system, AppState};

pub fn index() -> IndexResponse {
    IndexResponse {
        service: "idebox-api",
        status: "ok",
    }
}

pub async fn health(state: &AppState) -> HealthResponse {
    let db_ok = system::ping(&state.db).await;
    HealthResponse {
        status: if db_ok { "ok" } else { "degraded" },
        service: "idebox-api",
        version: env!("CARGO_PKG_VERSION"),
        database: if db_ok { "postgres:ok" } else { "postgres:error" },
        uptime_seconds: state.started_at.elapsed().as_secs(),
    }
}
