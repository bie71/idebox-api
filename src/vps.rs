use axum::{
    extract::State,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{process::Command, sync::Mutex, task::JoinSet};

use crate::AppState;

const SNAPSHOT_DEFAULT_PATH: &str = "/etc/idebox-metrics/vps-snapshot.json";
const VPS_RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);
const VPS_RATE_LIMIT_MAX: usize = 30;

pub type VpsRateLimiter = Arc<Mutex<HashMap<String, Vec<Instant>>>>;

#[derive(Serialize)]
pub struct VpsError {
    pub ok: bool,
    pub error: String,
}

#[derive(Serialize)]
pub struct MemoryStats {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub free_bytes: u64,
    pub used_percent: f64,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub swap_free_bytes: u64,
}

#[derive(Serialize)]
pub struct DiskStats {
    pub mount: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub used_percent: f64,
}

#[derive(Serialize)]
pub struct CpuStats {
    pub cores: usize,
    pub usage_percent: f64,
    pub load_1m: f64,
    pub load_5m: f64,
    pub load_15m: f64,
}

#[derive(Serialize)]
pub struct DatabaseStats {
    pub status: String,
    pub version: String,
    pub idebox_db_bytes: i64,
    pub umami_db_bytes: i64,
    pub active_connections: i64,
}

#[derive(Serialize)]
pub struct ServiceProbe {
    pub name: String,
    pub target: String,
    pub healthy: bool,
    pub status_code: Option<u16>,
    pub latency_ms: u64,
    pub detail: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct HostSystemdService {
    pub name: String,
    pub status: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct HostContainerInfo {
    pub name: String,
    pub image: String,
    pub status: String,
    #[serde(default)]
    pub cpu_percent: String,
    #[serde(default)]
    pub mem_usage: String,
    #[serde(default)]
    pub mem_percent: String,
    #[serde(default)]
    pub net_io: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct HostSnapshot {
    pub generated_at: String,
    #[serde(default)]
    pub hostname: String,
    #[serde(default)]
    pub systemd_services: Vec<HostSystemdService>,
    #[serde(default)]
    pub containers: Vec<HostContainerInfo>,
}

#[derive(Serialize)]
pub struct VpsStatusResponse {
    pub ok: bool,
    pub checked_at: String,
    pub host_uptime_seconds: u64,
    pub api_uptime_seconds: u64,
    pub cpu: CpuStats,
    pub memory: MemoryStats,
    pub disk: DiskStats,
    pub database: DatabaseStats,
    pub probes: Vec<ServiceProbe>,
    pub snapshot_available: bool,
    pub snapshot_generated_at: Option<String>,
    pub systemd_services: Vec<HostSystemdService>,
    pub containers: Vec<HostContainerInfo>,
}

fn err_response(status: StatusCode, msg: &str) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(VpsError {
            ok: false,
            error: msg.to_string(),
        }),
    )
        .into_response()
}

fn extract_client_ip(headers: &HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            headers
                .get("x-real-ip")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "unknown".to_string())
}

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

async fn check_rate_limit(limiter: &VpsRateLimiter, key: &str) -> bool {
    let mut map = limiter.lock().await;
    let now = Instant::now();
    if map.len() > 1000 {
        map.retain(|_, ts| {
            ts.retain(|t| now.duration_since(*t) < VPS_RATE_LIMIT_WINDOW);
            !ts.is_empty()
        });
    }
    let entry = map.entry(key.to_string()).or_default();
    entry.retain(|t| now.duration_since(*t) < VPS_RATE_LIMIT_WINDOW);
    if entry.len() >= VPS_RATE_LIMIT_MAX {
        return false;
    }
    entry.push(now);
    true
}

fn parse_proc_meminfo() -> MemoryStats {
    let content = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let mut kv: HashMap<&str, u64> = HashMap::new();
    for line in content.lines() {
        let mut parts = line.split_whitespace();
        if let (Some(k), Some(val_str)) = (parts.next(), parts.next()) {
            let key = k.trim_end_matches(':');
            if let Ok(kb) = val_str.parse::<u64>() {
                kv.insert(key, kb * 1024);
            }
        }
    }

    let total_bytes = *kv.get("MemTotal").unwrap_or(&0);
    let free_bytes = *kv.get("MemFree").unwrap_or(&0);
    let available_bytes = *kv.get("MemAvailable").unwrap_or(&free_bytes);
    let used_bytes = total_bytes.saturating_sub(available_bytes);
    let used_percent = if total_bytes > 0 {
        ((used_bytes as f64 / total_bytes as f64) * 1000.0).round() / 10.0
    } else {
        0.0
    };

    let swap_total_bytes = *kv.get("SwapTotal").unwrap_or(&0);
    let swap_free_bytes = *kv.get("SwapFree").unwrap_or(&0);
    let swap_used_bytes = swap_total_bytes.saturating_sub(swap_free_bytes);

    MemoryStats {
        total_bytes,
        used_bytes,
        available_bytes,
        free_bytes,
        used_percent,
        swap_total_bytes,
        swap_used_bytes,
        swap_free_bytes,
    }
}

fn parse_proc_uptime_secs() -> u64 {
    std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
        .map(|f| f.max(0.0) as u64)
        .unwrap_or(0)
}

fn parse_proc_loadavg() -> (f64, f64, f64) {
    let content = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    let mut parts = content.split_whitespace();
    let l1 = parts.next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    let l5 = parts.next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    let l15 = parts.next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    (l1, l5, l15)
}

fn read_cpu_jiffies() -> Option<(u64, u64)> {
    let content = std::fs::read_to_string("/proc/stat").ok()?;
    let line = content.lines().next()?;
    if !line.starts_with("cpu ") {
        return None;
    }
    let vals: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|v| v.parse::<u64>().ok())
        .collect();
    if vals.len() < 4 {
        return None;
    }
    let idle = vals[3] + vals.get(4).copied().unwrap_or(0);
    let total: u64 = vals.iter().sum();
    Some((idle, total))
}

fn count_cpu_cores() -> usize {
    std::fs::read_to_string("/proc/cpuinfo")
        .map(|s| s.lines().filter(|l| l.starts_with("processor")).count())
        .ok()
        .filter(|&n| n > 0)
        .unwrap_or(1)
}

async fn read_cpu_stats() -> CpuStats {
    let cores = count_cpu_cores();
    let (load_1m, load_5m, load_15m) = parse_proc_loadavg();
    let first = read_cpu_jiffies();
    tokio::time::sleep(Duration::from_millis(180)).await;
    let second = read_cpu_jiffies();

    let usage_percent = match (first, second) {
        (Some((idle1, tot1)), Some((idle2, tot2))) if tot2 > tot1 => {
            let d_tot = (tot2 - tot1) as f64;
            let d_idle = idle2.saturating_sub(idle1) as f64;
            let busy = ((d_tot - d_idle) / d_tot) * 100.0;
            (busy.clamp(0.0, 100.0) * 10.0).round() / 10.0
        }
        _ => 0.0,
    };

    CpuStats {
        cores,
        usage_percent,
        load_1m,
        load_5m,
        load_15m,
    }
}

async fn read_root_disk_stats() -> DiskStats {
    let output = Command::new("df").args(["-k", "/"]).output().await;
    if let Ok(out) = output {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(line) = text.lines().nth(1) {
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() >= 6 {
                    let total_kb = cols[1].parse::<u64>().unwrap_or(0);
                    let used_kb = cols[2].parse::<u64>().unwrap_or(0);
                    let avail_kb = cols[3].parse::<u64>().unwrap_or(0);
                    let total_bytes = total_kb * 1024;
                    let used_bytes = used_kb * 1024;
                    let available_bytes = avail_kb * 1024;
                    let denom = used_bytes + available_bytes;
                    let used_percent = if denom > 0 {
                        ((used_bytes as f64 / denom as f64) * 1000.0).round() / 10.0
                    } else {
                        0.0
                    };
                    return DiskStats {
                        mount: cols[5].to_string(),
                        total_bytes,
                        used_bytes,
                        available_bytes,
                        used_percent,
                    };
                }
            }
        }
    }

    DiskStats {
        mount: "/".to_string(),
        total_bytes: 0,
        used_bytes: 0,
        available_bytes: 0,
        used_percent: 0.0,
    }
}

async fn read_database_stats(state: &AppState) -> DatabaseStats {
    let version: String = sqlx::query_scalar("SELECT split_part(version(), ' ', 1) || ' ' || split_part(version(), ' ', 2)")
        .fetch_one(&state.db)
        .await
        .unwrap_or_else(|_| "PostgreSQL".to_string());

    let row = sqlx::query(
        "SELECT
            COALESCE((SELECT pg_database_size('idebox')), 0)::bigint AS idebox_size,
            COALESCE((SELECT pg_database_size('umami')), 0)::bigint AS umami_size,
            COALESCE((SELECT COUNT(*) FROM pg_stat_activity), 0)::bigint AS conns",
    )
    .fetch_optional(&state.db)
    .await;

    match row {
        Ok(Some(r)) => DatabaseStats {
            status: "ok".to_string(),
            version,
            idebox_db_bytes: r.try_get("idebox_size").unwrap_or(0),
            umami_db_bytes: r.try_get("umami_size").unwrap_or(0),
            active_connections: r.try_get("conns").unwrap_or(0),
        },
        _ => DatabaseStats {
            status: "error".to_string(),
            version,
            idebox_db_bytes: 0,
            umami_db_bytes: 0,
            active_connections: 0,
        },
    }
}

async fn probe_http_service(
    client: &reqwest::Client,
    name: &'static str,
    url: &'static str,
    target_label: &'static str,
) -> ServiceProbe {
    let start = Instant::now();
    match client.get(url).send().await {
        Ok(resp) => {
            let code = resp.status().as_u16();
            let healthy = code < 500;
            ServiceProbe {
                name: name.to_string(),
                target: target_label.to_string(),
                healthy,
                status_code: Some(code),
                latency_ms: start.elapsed().as_millis() as u64,
                detail: if healthy {
                    format!("HTTP {code}")
                } else {
                    format!("Server error HTTP {code}")
                },
            }
        }
        Err(e) => ServiceProbe {
            name: name.to_string(),
            target: target_label.to_string(),
            healthy: false,
            status_code: None,
            latency_ms: start.elapsed().as_millis() as u64,
            detail: if e.is_timeout() {
                "Timeout".to_string()
            } else {
                "Tidak terjangkau".to_string()
            },
        },
    }
}

async fn run_service_probes(db_ok: bool, api_uptime_secs: u64) -> Vec<ServiceProbe> {
    let mut results = vec![
        ServiceProbe {
            name: "idebox-api".to_string(),
            target: "127.0.0.1:3100".to_string(),
            healthy: true,
            status_code: Some(200),
            latency_ms: 0,
            detail: format!("Active (uptime {}s)", api_uptime_secs),
        },
        ServiceProbe {
            name: "umami-db (PostgreSQL)".to_string(),
            target: "umami-db:5432".to_string(),
            healthy: db_ok,
            status_code: None,
            latency_ms: 1,
            detail: if db_ok {
                "Connected".to_string()
            } else {
                "Connection error".to_string()
            },
        },
    ];

    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::limited(2))
        .build()
    else {
        return results;
    };

    let targets: Vec<(usize, &'static str, &'static str, &'static str)> = vec![
        (0, "idebox-playground (internal)", "http://idebox-playground:4174/health", "idebox-playground:4174"),
        (1, "umami (internal)", "http://umami:3000/api/heartbeat", "umami:3000"),
        (2, "playground.idebox.my.id", "https://playground.idebox.my.id/health", "Caddy HTTPS"),
        (3, "mock.idebox.my.id", "https://mock.idebox.my.id/health", "Caddy HTTPS"),
        (4, "mock.idebox.my.id/_ui", "https://mock.idebox.my.id/_ui/", "Caddy HTTPS"),
        (5, "status.idebox.my.id", "https://status.idebox.my.id/", "Caddy HTTPS"),
        (6, "www.idebox.my.id", "https://www.idebox.my.id/", "GitHub Pages"),
    ];

    let mut set = JoinSet::new();
    for (idx, name, url, label) in targets {
        let c = client.clone();
        set.spawn(async move { (idx, probe_http_service(&c, name, url, label).await) });
    }

    let mut probed: Vec<(usize, ServiceProbe)> = Vec::new();
    while let Some(joined) = set.join_next().await {
        if let Ok(item) = joined {
            probed.push(item);
        }
    }
    probed.sort_by_key(|(idx, _)| *idx);
    results.extend(probed.into_iter().map(|(_, p)| p));
    results
}

fn read_host_snapshot() -> Option<HostSnapshot> {
    let path = std::env::var("VPS_SNAPSHOT_PATH")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| SNAPSHOT_DEFAULT_PATH.to_string());
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<HostSnapshot>(&raw).ok()
}

pub async fn get_vps_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let ip = extract_client_ip(&headers);

    // 1. Strict Origin / Referer enforcement so untrusted web origins are rejected server-side
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        if !is_allowed_admin_origin(origin, &state.admin_allowed_origins) {
            crate::logs::record_log(
                &state.db,
                "vps.status.forbidden_origin",
                "unknown",
                &ip,
                &format!("Ditolak Origin tidak sah: {origin}"),
            )
            .await;
            return err_response(StatusCode::FORBIDDEN, "Origin tidak diizinkan mengakses status VPS.");
        }
    } else if let Some(referer) = headers.get(header::REFERER).and_then(|v| v.to_str().ok()) {
        if let Some(ref_origin) = extract_origin_from_referer(referer) {
            if !is_allowed_admin_origin(&ref_origin, &state.admin_allowed_origins) {
                crate::logs::record_log(
                    &state.db,
                    "vps.status.forbidden_origin",
                    "unknown",
                    &ip,
                    &format!("Ditolak Referer tidak sah: {ref_origin}"),
                )
                .await;
                return err_response(
                    StatusCode::FORBIDDEN,
                    "Referer origin tidak diizinkan mengakses status VPS.",
                );
            }
        }
    }

    // 2. Strict Admin authentication (only role == 'admin' or ADMIN_TOKEN)
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
        crate::logs::record_log(
            &state.db,
            "vps.status.unauthorized",
            "anonymous",
            &ip,
            "Percobaan akses /v1/admin/vps/status tanpa token admin valid",
        )
        .await;
        return err_response(StatusCode::UNAUTHORIZED, "Unauthorized");
    };

    // 3. Rate limit per admin + IP
    if !check_rate_limit(&state.vps_rate_limiter, &format!("{admin_user}:{ip}")).await {
        return err_response(
            StatusCode::TOO_MANY_REQUESTS,
            "Terlalu sering memuat status VPS. Tunggu sebentar.",
        );
    }

    let api_uptime_seconds = state.started_at.elapsed().as_secs();
    let host_uptime_seconds = parse_proc_uptime_secs();
    let memory = parse_proc_meminfo();

    let (cpu, disk, database) = tokio::join!(
        read_cpu_stats(),
        read_root_disk_stats(),
        read_database_stats(&state)
    );
    let probes = run_service_probes(database.status == "ok", api_uptime_seconds).await;
    let snapshot = read_host_snapshot();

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
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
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
