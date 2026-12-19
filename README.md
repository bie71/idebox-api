# ⚡ idebox-api

Lightweight, ultra-low-memory **Rust (Axum + PostgreSQL + rustls)** utility API powering [`https://api.idebox.my.id`](https://api.idebox.my.id) and live tools on [`https://www.idebox.my.id`](https://www.idebox.my.id).

Runs isolated inside a **Podman Quadlet** container behind **Caddy** auto-HTTPS and stores persistent data in **PostgreSQL** (`sqlx` async connection pool with automatic table migrations on startup).

---

## 🎯 Kegunaan Setiap Fitur

| Fitur | Gunanya Untuk Apa? |
|---|---|
| **Live SSL / DNS / HTTP Inspector** | Mengecek sertifikat TLS/HTTPS (validitas & sisa masa aktif), DNS record (`A`/`AAAA`), redirect chain, dan security headers suatu website secara real-time tanpa perlu terminal. |
| **Webhook Inspector / Request Bin** | Membuat URL endpoint sementara untuk menangkap & menginspeksi payload webhook (header, body, query, IP) saat debugging integrasi payment gateway, GitHub webhook, atau callback API. |
| **URL Shortener & Click Stats** | Memendekkan URL panjang ke `https://api.idebox.my.id/s/{code}` (bisa custom slug) lengkap dengan penghitung klik & timestamp klik terakhir di PostgreSQL. |
| **Live Tech & Security News** | Mengagregasi berita teknologi & keamanan siber terbaru dari 7 media kredibel secara paralel dengan cache 15 menit agar cepat dan hemat request. |
| **Contact Form + Telegram + Anti-Spam** | Backend resmi untuk formulir kontak di `www.idebox.my.id`: memvalidasi input, menahan bot spam (**honeypot + IP rate limit 5 req / 15 menit**), menyimpan pesan ke PostgreSQL, dan langsung mengirim notifikasi real-time ke **Telegram Bot**. |
| **Admin Auth (PostgreSQL + Argon2id)** | Sistem login username & password untuk `/_manage-data` di `www.idebox.my.id` dengan hash Argon2id, session token 7 hari di PostgreSQL, dan proteksi brute-force (10 percobaan / 15 menit) untuk membaca & menghapus inbox pesan kontak. |
| **Activity & Security Logs** | Mencatat riwayat aktivitas & keamanan (login sukses/gagal/rate-limit, pesan masuk, spam honeypot, penghapusan pesan, pembuatan & penghancuran burn secret) ke PostgreSQL (maks 500 log terbaru) untuk dipantau dari `/_manage-data`. |
| **Burn-After-Reading Secret Share** | Berbagi data sensitif (`.env`, API key, password server/DB) lewat **link sekali baca**. Teks dienkripsi **AES-256-GCM di browser** (Zero-Knowledge, kunci hanya ada di `#fragment` URL), server hanya menyimpan ciphertext di PostgreSQL dan **langsung menghapusnya secara atomik** (`DELETE ... RETURNING`) begitu dibuka 1 kali atau saat TTL habis. |
| **Media Storage & CRUD (Google Drive / MinIO)** | Upload, list, cari, rename, hapus, dan proxy-stream file umum apa saja (gambar, favicon, icon, SVG, PDF, arsip — configurable via `MAX_UPLOAD_MB` hingga **1024 MB / 1 GB** dengan streaming upload agar hemat RAM). Storage dapat memakai **Google Drive** (OAuth2 Refresh Token) atau **MinIO / S3-compatible** (opt-in via env, cocok untuk lokal maupun production), lalu disajikan lewat `https://api.idebox.my.id/v1/media/{id}` (bebas CORS/hotlink). |
| **Idebox Playground API (Google Sign-In + Social Feed + Inbox)** | Backend sosial media untuk [`https://playground.idebox.my.id`](https://playground.idebox.my.id): login akun Google (`id_token`), posting `text` / `styled_text` / `image` (tersimpan di Google Drive atau MinIO dengan validasi magic bytes), 5 reaction, komentar (create, edit `PATCH`, delete), **Inbox chat pribadi khusus teman mutual** (teks, gambar, foto view-once atomik) dengan folder/prefix media khusus, cursor pagination, proteksi anti-spam (rate limit + deteksi duplikat) & anti-injection, serta endpoint monitoring/moderasi untuk Admin Dashboard. |
| **CMS Config & Docs Management** | Menyimpan konfigurasi konten situs & menu dropdown (`site_config` JSONB) serta dokumentasi Markdown (`/v1/docs`) di PostgreSQL agar dapat dikelola penuh dari `/_manage-data`. |

---

## 🚀 Production Endpoints

Base URL: **`https://api.idebox.my.id`**

### 1. Service Info & Health
- `GET /` — Minimal service status (`service`, `status`) without exposing endpoint list
- `GET /health` — Service status, PostgreSQL connectivity (`postgres:ok`), version, and uptime in seconds

### 2. Live Network / SSL / DNS / HTTP Inspector
Protected with built-in **SSRF guard** (blocks loopback, RFC1918 private networks, link-local/metadata `169.254.169.254`, CGNAT, and IPv6 ULA).

- `GET /v1/inspect/dns?host=www.idebox.my.id`
  - Resolves public IPv4 (`A`) and IPv6 (`AAAA`) records + lookup latency.
- `GET /v1/inspect/ssl?host=www.idebox.my.id&port=443`
  - Performs a real TLS handshake via `rustls` + `webpki-roots` and parses the X.509 certificate (`valid`, `subject`, `issuer`, `san`, `not_before`, `not_after`, `days_remaining`, `chain_length`, `latency_ms`).
- `GET /v1/inspect/http?url=https://www.idebox.my.id/`
  - Traces redirect hops (up to 6 hops), response headers, latency, and security headers (`HSTS`, `CSP`, `X-Content-Type-Options`, `X-Frame-Options`, `Referrer-Policy`, `Permissions-Policy`).

### 3. Webhook Inspector / Request Bin (PostgreSQL)
Captures incoming requests (max 64 KB body, retains latest 100 requests per bin).

- `POST /v1/bins` — Creates a new bin and returns `hook_url` & `inspect_url`
- `ANY /v1/hook/{bin_id}` & `ANY /v1/hook/{bin_id}/{*subpath}` — Captures method, path, query, headers, body, and timestamp
- `GET /v1/bins/{bin_id}/requests` — Lists captured requests (newest first)
- `DELETE /v1/bins/{bin_id}/requests` — Clears captured requests for a bin

### 4. URL Shortener & Click Stats (PostgreSQL)
- `POST /v1/short` — Creates a shortlink (`{"url": "https://www.idebox.my.id/", "code": "optional"}`)
- `GET /s/{code}` — Atomically increments click counter and redirects (`307`) to target URL
- `GET /v1/short/{code}/stats` — Returns `{ code, target_url, clicks, created_at, last_clicked_at }`

### 5. Live Tech & Security News Aggregator
- `GET /v1/news` — Concurrently fetches **7 sources** (The Hacker News, BleepingComputer, Ars Technica, TechCrunch, MIT Technology Review, The Verge, Hacker News YC) via `tokio::JoinSet` with a **15-minute in-memory cache**.

### 6. Contact Form + Telegram Notification + Anti-Spam (PostgreSQL)
- `POST /v1/contact`
  - Body JSON: `{"nama": "...", "email": "...", "telepon": "...", "pesan": "...", "website": ""}`
  - **Anti-Spam:**
    - **Honeypot (`website`)**: Jika terisi (bot), request dijawab `200 OK` palsu tanpa disimpan & tanpa kirim Telegram.
    - **IP Rate Limit**: Maksimal **5 request per 15 menit** per IP (`429 Too Many Requests`).
  - Menyimpan pesan ke tabel `contact_messages` di PostgreSQL dan mengirim notifikasi asinkron ke Telegram Bot jika `TELEGRAM_BOT_TOKEN` & `TELEGRAM_CHAT_ID` diset.
- `GET /v1/contact/messages`
  - Mengambil 50 pesan terbaru (membutuhkan `Authorization: Bearer <session_token>` dari `/v1/auth/login` atau `<ADMIN_TOKEN>`).
- `DELETE /v1/contact/messages/{id}`
  - Menghapus pesan kontak berdasarkan ID (membutuhkan autentikasi admin).

### 8. Admin Authentication (PostgreSQL + Argon2id)
- `POST /v1/auth/login` — Login dengan `{"username": "...", "password": "..."}` (rate limit 10x / 15 menit per IP), mengembalikan session token 7 hari.
- `GET /v1/auth/me` — Validasi session token aktif (`Authorization: Bearer <token>`).
- `POST /v1/auth/logout` — Menghapus session token aktif dari PostgreSQL.

### 9. Activity & Security Logs (PostgreSQL)
- `GET /v1/logs?prefix=auth.&limit=100` — Mengambil log aktivitas & keamanan terbaru (membutuhkan autentikasi admin).
- `DELETE /v1/logs` — Membersihkan seluruh riwayat log (membutuhkan autentikasi admin).

### 10. Media Storage & CRUD (Google Drive / MinIO)
Backend storage dipilih otomatis: **MinIO** jika `MINIO_ENDPOINT` + `MINIO_ACCESS_KEY` + `MINIO_SECRET_KEY` terisi; jika tidak, **Google Drive** dipakai saat kredensial `GDRIVE_*` lengkap. Jika keduanya aktif, MinIO diprioritaskan.
- `GET /v1/media/status` — Status detail storage aktif (admin): `configured`, `storage` (`google_drive` | `minio` | `null`), `source` (`env` | `dashboard` | `none`), `folder_id`, `max_upload_mb`, `updated_by`, `updated_at`, status non-rahasia MinIO (endpoint/bucket/region/`inbox_prefix`/flag kredensial) & Google Drive (client_id/folder/`playground_folder_id`/`inbox_folder_id`/flag secret). Secret tidak pernah dikembalikan.
- `PUT /v1/media/config` — Simpan konfigurasi media dari Dashboard Admin ke PostgreSQL (terenkripsi AES-256-GCM) dan langsung aktif tanpa restart. Body berisi `minio` (termasuk `inbox_prefix`) & `google_drive` (termasuk `playground_folder_id`, `inbox_folder_id`) plus field non-rahasia; field secret kosong mempertahankan nilai tersimpan. Hanya admin.
- `DELETE /v1/media/config` — Hapus override dashboard dan kembali memakai konfigurasi env (`source: "env"`). Hanya admin.
- `GET /v1/media?q=...&limit=50&page_token=...` — Menampilkan daftar file dari backend aktif (folder `GDRIVE_FOLDER_ID` untuk Drive, tabel `media_objects` untuk MinIO) dengan pencarian nama & pagination (admin).
- `POST /v1/media/upload` — Upload file umum (`multipart/form-data`: `file`, `name`, `public`, batas configurable lewat `MAX_UPLOAD_MB` sampai 1024 MB / 1 GB; streaming ke disk lalu streaming ke Drive/MinIO) dan mengembalikan `proxy_url`, `direct_url`, dan `web_view_link` (khusus Drive) (admin).
- `GET /v1/media/{id}` — Proxy publik untuk menyajikan file dari backend aktif dengan `Content-Type` asli dan `Cache-Control: public, max-age=86400` (ideal untuk gambar, favicon, dan icon).
- `PATCH /v1/media/{id}` — Mengubah nama (`name`) atau deskripsi (`description`) file di backend aktif (admin).
- `DELETE /v1/media/{id}` — Menghapus permanen file dari backend aktif (admin).

### 11. Idebox Playground (Google Sign-In, Privasi Mutual, Gaya Teks & Admin Moderation)
- `GET /v1/auth/google/config` — Status konfigurasi & `client_id` Google Sign-In.
- `POST /v1/auth/google` — Verifikasi Google `id_token` (`email_verified`), upsert `playground_users`, & kembalikan session token `pg_*`.
- `GET /v1/auth/google/me` & `POST /v1/auth/google/logout` — Profil & logout sesi user Playground.
- `PATCH /v1/playground/profile`, `POST /v1/playground/profile/avatar`, `DELETE /v1/playground/account` — Pengaturan ubah nama tampilan, upload foto profil baru ke storage aktif (Google Drive / MinIO), dan tutup akun permanen (beserta pembersihan media terkait).
- `GET /v1/playground/posts` — Feed berprivasi (`filter=all|friends|mine`, cursor pagination, breakdown reaction; post `public` terbaca publik, `friends` hanya teman mutual, `private` hanya pemilik).
- `POST /v1/playground/media/upload` — Upload foto Playground (maks 5 MB, cek magic bytes JPG/PNG/WebP/GIF, kuota 20/hari) ke storage aktif (Google Drive `GDRIVE_PLAYGROUND_FOLDER_ID` atau bucket MinIO) dengan opsi `visibility` (`private` tidak dibuat publik di Drive / hanya dilayani lewat endpoint terautentikasi).
- `GET /v1/playground/media/{id}` — Akses hak khusus untuk media `private` (verifikasi sesi pemilik `pg_*` atau Admin).
- `POST /v1/playground/posts`, `PATCH /v1/playground/posts/{id}`, `DELETE /v1/playground/posts/{id}` — Buat post (`text`, `styled_text` dengan `text_style` & `text_align`, `image`) berprivasi, ubah privasi post + sinkronisasi izin media Drive (no-op untuk MinIO karena selalu lewat proxy API), atau hapus post beserta file medianya.
- `GET /v1/playground/friends`, `GET /v1/playground/friends/discover`, `POST /v1/playground/friends/request`, `POST /v1/playground/friends/{user_id}/accept`, `DELETE /v1/playground/friends/{user_id}` — Sistem pertemanan mutual ala Facebook (cari user, kirim/terima/tolak permintaan teman, unfriend).
- `POST /v1/playground/posts/{id}/react` — Toggle / ganti reaction (`like`, `love`, `haha`, `wow`, `fire`) dengan pengecekan visibilitas post.
- `GET /v1/playground/posts/{id}/comments`, `POST /v1/playground/posts/{id}/comments`, `PATCH /v1/playground/comments/{id}`, `DELETE /v1/playground/comments/{id}` — Baca, tambah, edit komentar pemilik, dan hapus komentar (memeriksa hak lihat post `public`/`friends`/`private`).
- `GET /v1/playground/admin/users`, `PATCH /v1/playground/admin/users/{id}`, `GET /v1/playground/admin/posts`, `DELETE /v1/playground/admin/posts/{id}`, `DELETE /v1/playground/admin/comments/{id}` — Monitoring user (avatar, email, statistik like/komentar, siapa saja yang react/comment) & moderasi (admin).
- `GET/POST /v1/playground/inbox/conversations`, `GET/POST /v1/playground/inbox/conversations/{id}/messages`, `POST /v1/playground/inbox/conversations/{id}/read`, `GET /v1/playground/inbox/unread`, `GET /v1/playground/inbox/media/{id}`, `POST /v1/playground/inbox/messages/{id}/open` — Inbox chat pribadi khusus teman mutual: teks, gambar, foto view-once atomik (`no-store`, objek media dihapus setelah dibuka), cursor pagination & unread summary.

### 12. Site Config CMS & Dokumentasi
- `GET /v1/site/config`, `PUT /v1/site/config`, `DELETE /v1/site/config` — Baca/simpan/reset konfigurasi situs & grup menu navigasi (`JSONB`).
- `GET /v1/docs`, `POST /v1/docs`, `PUT /v1/docs/{id}`, `DELETE /v1/docs/{id}`, `POST /v1/docs/reset-defaults` — Manajemen konten halaman `/docs`.

### 7. Burn-After-Reading Secret Share (PostgreSQL, Zero-Knowledge)
- `POST /v1/secret`
  - Body JSON: `{"ciphertext": "<base64url>", "iv": "<base64url>", "ttl_seconds": 3600}` (TTL 60 detik – 7 hari, max 96 KB).
  - Menyimpan ciphertext ke tabel `burn_secrets` dan mengembalikan `{ id, expires_at, ttl_seconds, created_at }`.
- `GET /v1/secret/{id}/meta`
  - Mengecek apakah secret masih ada & belum kadaluarsa **tanpa menghapusnya** (aman dari link preview crawler WhatsApp/Telegram/Slack).
- `POST /v1/secret/{id}/burn`
  - Menghapus dan mengembalikan ciphertext secara atomik (`DELETE ... RETURNING`). Request kedua otomatis mendapat `404 Not Found`.
- Background worker membersihkan secret yang sudah kadaluarsa setiap 10 menit.

---

## 🛠️ Tech Stack

| Layer | Technology |
|---|---|
| **Runtime & Web** | Rust, `axum` 0.8, `tokio`, `tower-http` (CORS, body limit, tracing) |
| **TLS & HTTP** | `reqwest` (rustls), `tokio-rustls`, `webpki-roots`, `x509-parser` |
| **Storage** | **PostgreSQL** via `sqlx` 0.8 (`PgPool`, `tls-rustls-ring`, auto-migrations); media via **Google Drive** (default) atau **MinIO / S3-compatible** (opt-in) |
| **Container** | Multi-stage Dockerfile (`rust:1-slim-bookworm` → `debian:bookworm-slim`, non-root `uid 1001`) |
| **Deployment** | GitHub Actions → GHCR (`ghcr.io/bie71/idebox-api:latest`) → Podman Quadlet (`systemd`) |

---

## ⚙️ Environment Variables

| Variable | Wajib | Default | Deskripsi |
|---|---|---|---|
| `DATABASE_URL` | **Ya** | - | Connection string PostgreSQL, misal `postgres://idebox:secret@127.0.0.1:5432/idebox` |
| `PORT` | Tidak | `3100` | Port HTTP server |
| `PUBLIC_BASE_URL` | Tidak | `https://api.idebox.my.id` | Base URL publik untuk membentuk `hook_url`, `short_url`, dan `proxy_url` media (`/v1/media/{id}`) |
| `TELEGRAM_BOT_TOKEN` | Tidak | - | Token bot dari `@BotFather` untuk notifikasi form kontak |
| `TELEGRAM_CHAT_ID` | Tidak | - | Chat ID / User ID tujuan notifikasi Telegram |
| `ADMIN_USERNAME` | Tidak | - | Username akun admin awal yang otomatis di-seed ke tabel `admin_users` saat startup |
| `ADMIN_PASSWORD` | Tidak | - | Password akun admin awal (otomatis di-hash Argon2id ke PostgreSQL saat startup) |
| `ADMIN_TOKEN` | Tidak | - | Bearer token statis opsional (fallback) untuk akses admin/API; juga fallback kunci enkripsi config media jika `MEDIA_CONFIG_KEY` kosong |
| `MEDIA_CONFIG_KEY` | Tidak | fallback `ADMIN_TOKEN` | Kunci untuk menurunkan kunci enkripsi AES-256-GCM konfigurasi media yang disimpan dari Dashboard Admin. Disarankan di production; jangan dirotasi sembarangan karena config dashboard lama tidak bisa didekripsi (reset lewat dashboard untuk menimpa) |
| `GDRIVE_CLIENT_ID` | Tidak | - | Google Cloud OAuth 2.0 Client ID untuk media storage Google Drive (fallback jika MinIO tidak aktif) |
| `GDRIVE_CLIENT_SECRET` | Tidak | - | Google Cloud OAuth 2.0 Client Secret |
| `GDRIVE_REFRESH_TOKEN` | Tidak | - | OAuth 2.0 Refresh Token akun Google Drive tujuan |
| `GDRIVE_FOLDER_ID` | Tidak | - | ID folder Google Drive tujuan penyimpanan file upload media admin (opsional) |
| `GDRIVE_PLAYGROUND_FOLDER_ID` | Tidak | - | ID folder Google Drive khusus upload foto Idebox Playground (fallback ke `GDRIVE_FOLDER_ID`) |
| `GDRIVE_INBOX_FOLDER_ID` | Tidak | fallback `GDRIVE_FOLDER_ID` | ID folder Google Drive khusus media Inbox chat pribadi Playground (fallback ke `GDRIVE_FOLDER_ID`) |
| `GOOGLE_OAUTH_CLIENT_ID` | Tidak | `GDRIVE_CLIENT_ID` | Google Cloud OAuth 2.0 Web Client ID untuk verifikasi Google Sign-In Playground |
| `LOCAL_AUTH_ENABLED` | Tidak | `false` | Aktifkan registrasi/login email+password lokal tanpa Google (`/v1/auth/local/*`). **Hanya untuk development**, jangan aktifkan di production |
| `MINIO_ENDPOINT` | Tidak | - | Endpoint S3 MinIO (misal lokal `http://minio-local:9000`, production `http://minio:9000` pada network Podman yang sama atau `https://...` dengan sertifikat valid). Diisi bersama access key & secret key untuk memakai MinIO di development maupun production; MinIO diprioritaskan di atas Google Drive |
| `MINIO_ACCESS_KEY` | Tidak | - | Access key MinIO (misal root user / kredensial S3) |
| `MINIO_SECRET_KEY` | Tidak | - | Secret key MinIO |
| `MINIO_BUCKET` | Tidak | `idebox-media` | Nama bucket MinIO (dibuat otomatis saat startup jika belum ada) |
| `MINIO_REGION` | Tidak | `us-east-1` | Region signing SigV4 untuk MinIO / S3-compatible |
| `MINIO_INBOX_PREFIX` | Tidak | `inbox/` | Prefix key objek MinIO khusus media Inbox chat pribadi Playground (harus berakhiran `/`) |
| `MAX_UPLOAD_MB` | Tidak | `25` | Batas maksimal ukuran file upload dalam MB (`1` s/d `1024` = 1 GB); env-only, butuh restart |
| `MAX_IMAGE_BYTES` | Tidak | `5242880` (5 MB) | Batas ukuran gambar Playground & Inbox (byte); env-only, butuh restart |
| `MAX_DAILY_UPLOADS_PER_USER` | Tidak | `20` | Batas upload gambar per user per 24 jam di Playground & Inbox; env-only, butuh restart |

---

## 🗄️ Media Storage: Google Drive vs MinIO

`idebox-api` mendukung dua backend media untuk **Media Admin** (`/v1/media/*`) dan **Idebox Playground** (foto post, avatar, media private, serta media Inbox chat pribadi):

| Backend | Aktif Jika | Kelebihan | Catatan |
|---|---|---|---|
| **Google Drive** (default lama) | `GDRIVE_CLIENT_ID` + `GDRIVE_CLIENT_SECRET` + `GDRIVE_REFRESH_TOKEN` terisi dan MinIO tidak lengkap | Tanpa server storage tambahan, kuota mengikuti akun Google | Upload admin memakai Resumable Upload streaming; folder opsional `GDRIVE_FOLDER_ID` / `GDRIVE_PLAYGROUND_FOLDER_ID` / `GDRIVE_INBOX_FOLDER_ID` |
| **MinIO / S3-compatible** | `MINIO_ENDPOINT` + `MINIO_ACCESS_KEY` + `MINIO_SECRET_KEY` terisi | Self-hosted, cocok untuk production tanpa ketergantungan kuota Google, bisa di jaringan internal Podman | Upload admin di-stream ke MinIO (hemat RAM); bucket dibuat otomatis saat startup; prefix Inbox via `MINIO_INBOX_PREFIX` (default `inbox/`); file selalu disajikan lewat proxy API |

**Aturan prioritas:** jika ketiga env wajib MinIO terisi, MinIO dipakai dan Google Drive diabaikan untuk upload, daftar file, dan streaming media baru. Jika env MinIO hanya terisi sebagian, startup mencatat warning dan MinIO dinonaktifkan. Cek backend aktif lewat `GET /v1/media/status` (field `storage`: `minio` / `google_drive` / `null`).

### Konfigurasi Media dari Dashboard Admin

Tab **Media Storage** di Dashboard Admin menampilkan status konfigurasi aktif (backend, sumber `env`/`dashboard`, endpoint/bucket/prefix Inbox MinIO, folder Drive termasuk folder Playground & Inbox, status kredensial tanpa membocorkan secret) dan form untuk mengubah konfigurasi MinIO/Google Drive tanpa restart. Konfigurasi dashboard disimpan di tabel PostgreSQL `media_config` dan mengoverride env; tombol **Reset ke ENV** menghapus override tersebut. `MAX_UPLOAD_MB` tetap env-only (butuh restart karena body limit route dihitung saat startup).

Guardrail keamanan:
- Hanya user role `admin` (Bearer session/token) yang boleh membaca status atau mengubah config; endpoint `status`/`config` mengirim `Cache-Control: no-store`.
- Secret (`MINIO_ACCESS_KEY`, `MINIO_SECRET_KEY`, `GDRIVE_CLIENT_SECRET`, `GDRIVE_REFRESH_TOKEN`) dienkripsi at-rest dengan AES-256-GCM (key diturunkan dari `MEDIA_CONFIG_KEY`, fallback `ADMIN_TOKEN`) dan tidak pernah dikembalikan API; field secret kosong mempertahankan nilai lama.
- Validasi input: `MINIO_ENDPOINT` hanya `http`/`https`, tanpa username/password/query/fragment, menolak host/IP link-local, multicast, unspecified, dan cloud metadata (`169.254.169.254`, `metadata.google.internal`, dll); nama bucket/region/ID folder divalidasi; ukuran body dibatasi.
- Perubahan langsung diterapkan ke runtime, cache token Google Drive di-reset, verifikasi bucket MinIO dijalankan dengan timeout, dan setiap perubahan tercatat di activity log (`media.config.updated` / `media.config.reset`) tanpa mencatat secret.

> **Penting saat pindah backend:** backend berlaku global. File lama yang tersimpan di Google Drive tidak otomatis muncul di daftar MinIO dan URL `/v1/media/{id}` lama tidak dilayani saat MinIO aktif (begitu juga sebaliknya). Upload ulang file yang masih dipakai dan perbarui URL di konten sebelum/selangsanya pindah backend. Metadata MinIO tersimpan di tabel PostgreSQL `media_objects`, sedangkan objek file ada di bucket MinIO—backup keduanya bersamaan.

### MinIO di Lokal (Podman)

```bash
podman network create idebox-local 2>/dev/null || true
podman run -d --name minio-local --network idebox-local \
  -p 127.0.0.1:9000:9000 -p 127.0.0.1:9001:9001 \
  -e MINIO_ROOT_USER=admin -e MINIO_ROOT_PASSWORD=password123 \
  -v idebox-minio-data:/data \
  docker.io/minio/minio server /data --console-address ":9001"

# Jalankan idebox-api di network yang sama
MINIO_ENDPOINT=http://minio-local:9000 \
MINIO_ACCESS_KEY=admin \
MINIO_SECRET_KEY=password123 \
MINIO_BUCKET=idebox-media \
MINIO_REGION=us-east-1 \
cargo run
```

### Pindah ke MinIO di Production (Podman Quadlet + Caddy)

MinIO tidak perlu dibuka ke publik. Browser cukup mengakses `https://api.idebox.my.id/v1/media/{id}`; `idebox-api` yang melakukan request bertanda tangan SigV4 ke MinIO.

1. **Siapkan container MinIO dengan volume persisten** di network Podman yang sama dengan `idebox-api` (misal `idebox-net`), buka port hanya ke localhost bila perlu console/administrasi:

```ini
# /etc/containers/systemd/idebox-minio.container
[Unit]
Description=Idebox MinIO media storage
After=network-online.target

[Container]
ContainerName=idebox-minio
Image=docker.io/minio/minio:latest
Network=idebox-net
Volume=idebox-minio-data:/data
Environment=MINIO_ROOT_USER=admin
Environment=MINIO_ROOT_PASSWORD=ganti-dengan-secret-kuat
Exec=server /data --console-address ":9001"

[Install]
WantedBy=multi-user.target
```

2. **Tambahkan env MinIO ke Quadlet `idebox-api`** (`/etc/containers/systemd/idebox-api.container`). Pastikan `Network=idebox-net` sama dengan MinIO, lalu reload systemd dan restart:

```ini
Environment=MINIO_ENDPOINT=http://idebox-minio:9000
Environment=MINIO_ACCESS_KEY=admin
Environment=MINIO_SECRET_KEY=ganti-dengan-secret-kuat
Environment=MINIO_BUCKET=idebox-media
Environment=MINIO_REGION=us-east-1
# Opsional: prefix khusus media Inbox chat pribadi Playground
Environment=MINIO_INBOX_PREFIX=inbox/
# Opsional: hapus/comment GDRIVE_* jika sepenuhnya pindah ke MinIO.
# Jika GDRIVE_* masih ada, MinIO tetap diprioritaskan.
```

```bash
systemctl daemon-reload
systemctl restart idebox-minio.service
systemctl restart idebox-api.service
```

3. **Verifikasi:** cek log startup `MinIO media storage enabled`, lalu panggil `GET /v1/media/status` dengan token admin dan pastikan respons berisi `"configured": true, "storage": "minio"`. Bucket `idebox-media` dibuat otomatis saat startup jika belum ada. Untuk endpoint HTTPS, gunakan hostname dengan sertifikat yang valid (reqwest memakai root CA bawaan); untuk jaringan internal Podman, `http://idebox-minio:9000` cukup.

4. **Reverse proxy & backup:** tidak perlu route Caddy untuk MinIO. Backup volume `idebox-minio-data` dan tabel `media_objects` di PostgreSQL secara berkala.

## 📁 Struktur Proyek

```text
idebox-api/
├── .github/
│   └── workflows/
│       └── deploy.yml          # Build image GHCR & deploy SSH ke Podman Quadlet VPS
├── src/
│   ├── auth/
│   │   ├── mod.rs              # Modul auth admin
│   │   ├── session.rs          # Session token admin 7 hari di PostgreSQL
│   │   └── users.rs            # User admin, hash Argon2id & proteksi brute-force
│   ├── media/
│   │   ├── mod.rs              # Modul media storage & proxy streaming
│   │   ├── drive.rs            # Backend Google Drive (OAuth2 refresh token)
│   │   ├── minio.rs            # Backend MinIO / S3-compatible (SigV4)
│   │   └── settings.rs         # Config media dari dashboard & enkripsi secret
│   ├── playground/
│   │   ├── mod.rs              # Modul Idebox Playground
│   │   ├── admin.rs            # Monitoring & moderasi Playground untuk admin
│   │   ├── auth.rs             # Login Google (id_token) & akun lokal
│   │   ├── comments.rs         # CRUD komentar
│   │   ├── common.rs           # Struct, helper & auth extractor Playground
│   │   ├── friends.rs          # Pertemanan mutual, request & discover
│   │   ├── inbox.rs            # Inbox chat pribadi (mutual, view-once atomik, pagination)
│   │   ├── media.rs            # Upload media Playground (magic bytes, anti-IDOR)
│   │   ├── posts.rs            # Postingan, styled text, reaction & pagination
│   │   └── users.rs            # Profil, pengaturan & tutup akun
│   ├── bins.rs                 # Webhook inspector / request bin
│   ├── config.rs               # Konfigurasi env
│   ├── contact.rs              # Contact form + Telegram + anti-spam
│   ├── db.rs                   # Koneksi PostgreSQL & migrasi tabel
│   ├── docs.rs                 # CMS dokumentasi Markdown
│   ├── error.rs                # Error response & handling
│   ├── grpc.rs                 # Handler gRPC health
│   ├── helpers.rs              # Helper umum
│   ├── inspect.rs              # Live SSL / DNS / HTTP inspector
│   ├── logs.rs                 # Activity & security logs
│   ├── main.rs                 # Entrypoint server Axum
│   ├── news.rs                 # Agregator berita teknologi & keamanan
│   ├── pagination.rs           # Helper paginasi
│   ├── proxy.rs                # Proxy streaming media
│   ├── rate_limit.rs           # Rate limiter in-memory
│   ├── routes.rs               # Registrasi seluruh route HTTP
│   ├── secret.rs               # Burn-after-reading secret share
│   ├── short.rs                # URL shortener & click stats
│   ├── site.rs                 # CMS config situs & menu dropdown
│   ├── ssrf.rs                 # SSRF guard (blok IP privat/metadata)
│   ├── state.rs                # Shared AppState
│   └── vps.rs                  # Monitoring VPS
├── Cargo.toml                  # Dependencies Rust & profil build
├── Cargo.lock                  # Lockfile dependensi
├── Dockerfile                  # Multi-stage build container
└── .env.example                # Contoh variabel lingkungan
```

---

## 💻 Local Development

```bash
DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/idebox \
PUBLIC_BASE_URL=http://127.0.0.1:3100 \
TELEGRAM_BOT_TOKEN=123456:ABC... \
TELEGRAM_CHAT_ID=987654321 \
ADMIN_TOKEN=rahasia-admin \
cargo run
```

### Build Container with Podman

```bash
podman build -t localhost/idebox-api:latest .
podman run --rm -p 127.0.0.1:3100:3100 \
  -e DATABASE_URL="postgres://idebox:password@host.containers.internal:5432/idebox" \
  -e TELEGRAM_BOT_TOKEN="..." \
  -e TELEGRAM_CHAT_ID="..." \
  localhost/idebox-api:latest
```

---

## 🚢 Auto-Deploy CI/CD

Configured in [`.github/workflows/deploy.yml`](.github/workflows/deploy.yml):
1. On push to `main`, GitHub Actions builds the multi-stage container image and pushes to `ghcr.io/bie71/idebox-api:latest`.
2. Connects to VPS via SSH (`VPS_HOST`, `VPS_PORT`, `VPS_USER`, `VPS_SSH_KEY` repository secrets), logs in to GHCR using `GITHUB_TOKEN`, runs `podman pull`, and restarts `idebox-api.service`.
3. Pastikan file Quadlet `/etc/containers/systemd/idebox-api.container` di VPS sudah menyertakan `Environment=DATABASE_URL=...` (dan opsional `TELEGRAM_BOT_TOKEN`, `TELEGRAM_CHAT_ID`, `ADMIN_TOKEN`, env `GDRIVE_*` atau `MINIO_*`). Jangan menambahkan `LOCAL_AUTH_ENABLED=true` di production.
