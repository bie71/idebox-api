use std::{
    collections::HashMap,
    time::Instant,
};
use tokio::{process::Command, task::JoinSet};

use crate::{
    constant::vps::{
        CPU_SAMPLE_DELAY, DF_COMMAND, PROC_CPUINFO_PATH, PROC_LOADAVG_PATH, PROC_MEMINFO_PATH,
        PROC_STAT_PATH, PROC_UPTIME_PATH, PROBE_REDIRECT_LIMIT, PROBE_TARGETS, PROBE_TIMEOUT,
        ROOT_DISK_PATH,
    },
    model::vps::{
        CpuStats, DiskStats, HostSnapshot, MemoryStats, ServiceProbe,
    },
};

pub fn parse_proc_meminfo() -> MemoryStats {
    let content = std::fs::read_to_string(PROC_MEMINFO_PATH).unwrap_or_default();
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

pub fn parse_proc_uptime_secs() -> u64 {
    std::fs::read_to_string(PROC_UPTIME_PATH)
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
        .map(|f| f.max(0.0) as u64)
        .unwrap_or(0)
}

fn parse_proc_loadavg() -> (f64, f64, f64) {
    let content = std::fs::read_to_string(PROC_LOADAVG_PATH).unwrap_or_default();
    let mut parts = content.split_whitespace();
    let l1 = parts.next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    let l5 = parts.next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    let l15 = parts.next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    (l1, l5, l15)
}

fn read_cpu_jiffies() -> Option<(u64, u64)> {
    let content = std::fs::read_to_string(PROC_STAT_PATH).ok()?;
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
    std::fs::read_to_string(PROC_CPUINFO_PATH)
        .map(|s| s.lines().filter(|l| l.starts_with("processor")).count())
        .ok()
        .filter(|&n| n > 0)
        .unwrap_or(1)
}

pub async fn read_cpu_stats() -> CpuStats {
    let cores = count_cpu_cores();
    let (load_1m, load_5m, load_15m) = parse_proc_loadavg();
    let first = read_cpu_jiffies();
    tokio::time::sleep(CPU_SAMPLE_DELAY).await;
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

pub async fn read_root_disk_stats() -> DiskStats {
    let output = Command::new(DF_COMMAND)
        .args(["-k", ROOT_DISK_PATH])
        .output()
        .await;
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

pub async fn run_service_probes(db_ok: bool, api_uptime_secs: u64) -> Vec<ServiceProbe> {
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
        .timeout(PROBE_TIMEOUT)
        .redirect(reqwest::redirect::Policy::limited(PROBE_REDIRECT_LIMIT))
        .build()
    else {
        return results;
    };

    let mut set = JoinSet::new();
    for (idx, target) in PROBE_TARGETS.iter().enumerate() {
        let c = client.clone();
        let name = target.name;
        let url = target.url;
        let label = target.label;
        set.spawn(async move {
            (
                idx,
                probe_http_service(&c, name, url, label).await,
            )
        });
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

pub fn read_host_snapshot(path: &str) -> Option<HostSnapshot> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<HostSnapshot>(&raw).ok()
}
