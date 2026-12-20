use std::time::Duration;

pub const CPU_SAMPLE_DELAY: Duration = Duration::from_millis(180);
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
pub const PROBE_REDIRECT_LIMIT: usize = 2;
pub const VPS_RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);
pub const VPS_RATE_LIMIT_MAX_REQUESTS: usize = 30;

pub const PROC_MEMINFO_PATH: &str = "/proc/meminfo";
pub const PROC_UPTIME_PATH: &str = "/proc/uptime";
pub const PROC_LOADAVG_PATH: &str = "/proc/loadavg";
pub const PROC_STAT_PATH: &str = "/proc/stat";
pub const PROC_CPUINFO_PATH: &str = "/proc/cpuinfo";
pub const ROOT_DISK_PATH: &str = "/";
pub const DF_COMMAND: &str = "df";
pub const CACHE_CONTROL_NO_STORE: &str = "no-store";

pub struct ProbeTarget {
    pub name: &'static str,
    pub url: &'static str,
    pub label: &'static str,
}

pub const PROBE_TARGETS: &[ProbeTarget] = &[
    ProbeTarget {
        name: "idebox-playground (internal)",
        url: "http://idebox-playground:4174/health",
        label: "idebox-playground:4174",
    },
    ProbeTarget {
        name: "umami (internal)",
        url: "http://umami:3000/api/heartbeat",
        label: "umami:3000",
    },
    ProbeTarget {
        name: "playground.idebox.my.id",
        url: "https://playground.idebox.my.id/health",
        label: "Caddy HTTPS",
    },
    ProbeTarget {
        name: "mock.idebox.my.id",
        url: "https://mock.idebox.my.id/health",
        label: "Caddy HTTPS",
    },
    ProbeTarget {
        name: "mock.idebox.my.id/_ui",
        url: "https://mock.idebox.my.id/_ui/",
        label: "Caddy HTTPS",
    },
    ProbeTarget {
        name: "status.idebox.my.id",
        url: "https://status.idebox.my.id/",
        label: "Caddy HTTPS",
    },
    ProbeTarget {
        name: "www.idebox.my.id",
        url: "https://www.idebox.my.id/",
        label: "GitHub Pages",
    },
];
