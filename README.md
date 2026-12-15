# idebox-api

Lightweight Rust (Axum + SQLite + rustls) utility API powering `https://api.idebox.my.id`.

## Endpoints

- `GET /health` — Service health & uptime
- `GET /v1/inspect/dns?host=example.com` — Public DNS A/AAAA resolver
- `GET /v1/inspect/ssl?host=example.com&port=443` — TLS certificate inspector (subject, issuer, SAN, expiry)
- `GET /v1/inspect/http?url=https://example.com` — HTTP redirect chain & security headers inspector
- `POST /v1/bins` — Create a Webhook Request Bin
- `ANY /v1/hook/{bin_id}` — Capture incoming webhook requests
- `GET /v1/bins/{bin_id}/requests` — List captured webhook requests
- `DELETE /v1/bins/{bin_id}/requests` — Clear captured requests
- `POST /v1/short` — Create a short URL (`{"url": "https://...", "code": "optional"}`)
- `GET /s/{code}` — Redirect short URL & track clicks
- `GET /v1/short/{code}/stats` — Short URL click stats
- `GET /v1/news` — Cached tech & security RSS news feed

## Local Run

```bash
DB_PATH=./idebox.db cargo run
```

## Container Build (Podman)

```bash
podman build -t localhost/idebox-api:latest .
```
