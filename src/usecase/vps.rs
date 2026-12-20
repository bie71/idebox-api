use axum::{
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use chrono::Utc;

use crate::{
    constant::vps::{
        CACHE_CONTROL_NO_STORE, VPS_RATE_LIMIT_MAX_REQUESTS, VPS_RATE_LIMIT_WINDOW,
    },
    helper::client_ip,
    model::{
        error::action_error_response,
        vps::VpsStatusResponse,
    },
    repository::vps as vps_repo,
    service::vps as vps_service,
    AppState,
};

fn extract_origin_from_referer(referer: &str) -> Option<String> {
    let parsed = url::Url::parse(referer.trim()).ok()?;
    let scheme = parsed.scheme();
    let host = parsed.host_str()?;
    let mut origin = format!("{scheme}://{host}");
    if let Some(port) = parsed.port() {
        origin.push_str(&format!(":{port}"));
    }
    Some(origin)
}

fn is_allowed_admin_origin(origin: &str, allowed: &[String]) -> bool {
    let normalized = origin.trim().trim_end_matches('/').to_ascii_lowercase();
    allowed
        .iter()
        .any(|a| a.trim().trim_end_matches('/').to_ascii_lowercase() == normalized)
}

pub async fn get_vps_status(state: &AppState, headers: &HeaderMap) -> Response {
    let ip = client_ip(headers);

    // 1. Strict Origin / Referer enforcement so untrusted web origins are rejected server-side
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        if !is_allowed_admin_origin(origin, &state.admin_allowed_origins) {
            crate::service::audit::record_log(
                &state.db,
                "vps.status.forbidden_origin",
                "unknown",
                &ip,
                &format!("Ditolak Origin tidak sah: {origin}"),
            )
            .await;
            return action_error_response(
                StatusCode::FORBIDDEN,
                "Origin tidak diizinkan mengakses status VPS.",
            );
        }
    } else if let Some(referer) = headers.get(header::REFERER).and_then(|v| v.to_str().ok()) {
        if let Some(ref_origin) = extract_origin_from_referer(referer) {
            if !is_allowed_admin_origin(&ref_origin, &state.admin_allowed_origins) {
                crate::service::audit::record_log(
                    &state.db,
                    "vps.status.forbidden_origin",
                    "unknown",
                    &ip,
                    &format!("Ditolak Referer tidak sah: {ref_origin}"),
                )
                .await;
                return action_error_response(
                    StatusCode::FORBIDDEN,
                    "Referer origin tidak diizinkan mengakses status VPS.",
                );
            }
        }
    }

    // 2. Strict Admin authentication (only role == 'admin' or ADMIN_TOKEN)
    let Some(admin_user) = crate::usecase::auth::verify_admin_request(state, headers).await else {
        crate::service::audit::record_log(
            &state.db,
            "vps.status.unauthorized",
            "anonymous",
            &ip,
            "Percobaan akses /v1/admin/vps/status tanpa token admin valid",
        )
        .await;
        return action_error_response(StatusCode::UNAUTHORIZED, "Unauthorized");
    };

    // 3. Rate limit per admin + IP
    if !crate::infrastructure::rate_limit::allow(
        &state.vps_rate_limiter,
        &format!("{admin_user}:{ip}"),
        VPS_RATE_LIMIT_WINDOW,
        VPS_RATE_LIMIT_MAX_REQUESTS,
    )
    .await
    {
        return action_error_response(
            StatusCode::TOO_MANY_REQUESTS,
            "Terlalu sering memuat status VPS. Tunggu sebentar.",
        );
    }

    let api_uptime_seconds = state.started_at.elapsed().as_secs();
    let host_uptime_seconds = vps_service::parse_proc_uptime_secs();
    let memory = vps_service::parse_proc_meminfo();

    let (cpu, disk, database) = tokio::join!(
        vps_service::read_cpu_stats(),
        vps_service::read_root_disk_stats(),
        vps_repo::fetch_database_stats(&state.db)
    );
    let probes =
        vps_service::run_service_probes(database.status == "ok", api_uptime_seconds).await;
    let snapshot = vps_service::read_host_snapshot(&state.vps_snapshot_path);

    let (snapshot_available, snapshot_generated_at, systemd_services, containers) = match snapshot {
        Some(snap) => (
            true,
            Some(snap.generated_at),
            snap.systemd_services,
            snap.containers,
        ),
        None => (false, None, Vec::new(), Vec::new()),
    };

    let body = VpsStatusResponse {
        ok: true,
        checked_at: Utc::now().to_rfc3339(),
        host_uptime_seconds,
        api_uptime_seconds,
        cpu,
        memory,
        disk,
        database,
        probes,
        snapshot_available,
        snapshot_generated_at,
        systemd_services,
        containers,
    };

    (
        StatusCode::OK,
        [(
            header::CACHE_CONTROL,
            HeaderValue::from_static(CACHE_CONTROL_NO_STORE),
        )],
        Json(body),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_allowed_admin_origins_strictly() {
        let allowed = vec![
            "https://www.idebox.my.id".to_string(),
            "https://idebox.my.id".to_string(),
        ];
        assert!(is_allowed_admin_origin("https://www.idebox.my.id", &allowed));
        assert!(is_allowed_admin_origin("https://idebox.my.id/", &allowed));
        assert!(!is_allowed_admin_origin("https://evil.com", &allowed));
        assert!(!is_allowed_admin_origin("https://www.idebox.my.id.evil.com", &allowed));
        assert!(!is_allowed_admin_origin("https://playground.idebox.my.id", &allowed));
    }

    #[test]
    fn extracts_origin_from_referer() {
        assert_eq!(
            extract_origin_from_referer("https://www.idebox.my.id/_manage-data"),
            Some("https://www.idebox.my.id".to_string())
        );
        assert_eq!(
            extract_origin_from_referer("http://localhost:5173/_manage-data"),
            Some("http://localhost:5173".to_string())
        );
        assert_eq!(extract_origin_from_referer("not-a-url"), None);
    }
}
