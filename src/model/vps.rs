use serde::{Deserialize, Serialize};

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
