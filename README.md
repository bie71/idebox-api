# ⚡ idebox-api

Lightweight, ultra-low-memory **Rust (Axum + SQLite + rustls)** utility API powering [`https://api.idebox.my.id`](https://api.idebox.my.id) and live tools on [`https://www.idebox.my.id`](https://www.idebox.my.id).

Runs isolated inside a **Podman Quadlet** container (`~1 MB` RAM idle) behind **Caddy** auto-HTTPS.

---

## 🚀 Production Endpoints

Base URL: **`https://api.idebox.my.id`**

### 1. Service Info & Health
- `GET /` — Lists available endpoints
- `GET /health` — Service status, version, and uptime in seconds

### 2. Live Network / SSL / DNS / HTTP Inspector
Protected with built-in **SSRF guard** (blocks loopback, RFC1918 private networks, link-local/metadata `169.254.169.254`, CGNAT, and IPv6 ULA).

- `GET /v1/inspect/dns?host=www.idebox.my.id`
  - Resolves public IPv4 (`A`) and IPv6 (`AAAA`) records + lookup latency.
- `GET /v1/inspect/ssl?host=www.idebox.my.id&port=443`
  - Performs a real TLS handshake via `rustls` + `webpki-roots` and parses the X.509 certificate (`valid`, `subject`, `issuer`, `san`, `not_before`, `not_after`, `days_remaining`, `chain_length`, `latency_ms`).
- `GET /v1/inspect/http?url=https://www.idebox.my.id/`
  - Traces redirect hops (up to 6 hops), response headers, latency, and security headers (`HSTS`, `CSP`, `X-Content-Type-Options`, `X-Frame-Options`, `Referrer-Policy`, `Permissions-Policy`).

### 3. Webhook Inspector / Request Bin (SQLite)
Captures incoming requests (max 64 KB body, retains latest 100 requests per bin).

- `POST /v1/bins` — Creates a new bin and returns `hook_url` & `inspect_url`
- `ANY /v1/hook/{bin_id}` & `ANY /v1/hook/{bin_id}/{*subpath}` — Captures method, path, query, headers, body, and timestamp
- `GET /v1/bins/{bin_id}/requests` — Lists captured requests (newest first)
- `DELETE /v1/bins/{bin_id}/requests` — Clears captured requests for a bin

### 4. URL Shortener & Click Stats (SQLite)
- `POST /v1/short` — Creates a shortlink (`{"url": "https://www.idebox.my.id/", "code": "optional"}`)
- `GET /s/{code}` — Redirects (`307`) to target URL and increments click counter
- `GET /v1/short/{code}/stats` — Returns `{ code, target_url, clicks, created_at, last_clicked_at }`

### 5. Live Tech & Security News Aggregator
- `GET /v1/news` — Concurrently fetches **7 sources** (The Hacker News, BleepingComputer, Ars Technica, TechCrunch, MIT Technology Review, The Verge, Hacker News YC) via `tokio::JoinSet` with a **15-minute in-memory cache**.

---

## 🛠️ Tech Stack

| Layer | Technology |
|---|---|
| **Runtime & Web** | Rust, `axum` 0.8, `tokio`, `tower-http` (CORS, body limit, tracing) |
| **TLS & HTTP** | `reqwest` (rustls), `tokio-rustls`, `webpki-roots`, `x509-parser` |
| **Storage** | Bundled SQLite (`rusqlite`, WAL mode) |
| **Container** | Multi-stage Dockerfile (`rust:1-slim-bookworm` → `debian:bookworm-slim`, non-root `uid 1001`) |
| **Deployment** | GitHub Actions → GHCR (`ghcr.io/bie71/idebox-api:latest`) → Podman Quadlet (`systemd`) |

---

## 💻 Local Development

```bash
DB_PATH=./idebox.db PUBLIC_BASE_URL=http://127.0.0.1:3100 cargo run
```

### Build Container with Podman

```bash
podman build -t localhost/idebox-api:latest .
podman run --rm -p 127.0.0.1:3100:3100 localhost/idebox-api:latest
```

---

## 🚢 Auto-Deploy CI/CD

Configured in [`.github/workflows/deploy.yml`](.github/workflows/deploy.yml):
1. On push to `main`, GitHub Actions builds the multi-stage container image and pushes to `ghcr.io/bie71/idebox-api:latest`.
2. Connects to VPS via SSH (`VPS_HOST`, `VPS_PORT`, `VPS_USER`, `VPS_SSH_KEY` repository secrets), logs in to GHCR using `GITHUB_TOKEN`, runs `podman pull`, and restarts `idebox-api.service`.
