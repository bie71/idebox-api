use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};

use crate::{
    error::{api_err, ApiError},
    helpers::client_ip,
    AppState,
};

#[derive(Serialize)]
pub struct DocSection {
    pub id: i32,
    pub slug: String,
    pub title: String,
    pub category: String,
    pub badge: String,
    pub summary: String,
    pub content_md: String,
    pub sort_order: i32,
    pub published: bool,
    pub updated_by: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize)]
pub struct ListDocsResponse {
    #[serde(flatten)]
    pub meta: crate::pagination::PageMeta,
    pub items: Vec<DocSection>,
}

#[derive(Deserialize)]
pub struct ListDocsQuery {
    pub all: Option<bool>,
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Deserialize)]
pub struct DocSectionPayload {
    pub slug: String,
    pub title: String,
    #[serde(default = "default_category")]
    pub category: String,
    #[serde(default = "default_badge")]
    pub badge: String,
    #[serde(default)]
    pub summary: String,
    pub content_md: String,
    #[serde(default)]
    pub sort_order: i32,
    #[serde(default = "default_published")]
    pub published: bool,
}

fn default_category() -> String {
    "Umum".to_string()
}

fn default_badge() -> String {
    "DOC".to_string()
}

fn default_published() -> bool {
    true
}

fn sanitize_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if (ch == '-' || ch == '_' || ch == ' ') && !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

fn map_row(row: sqlx::postgres::PgRow) -> DocSection {
    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or_else(|_| Utc::now());
    let updated_at: DateTime<Utc> = row.try_get("updated_at").unwrap_or_else(|_| Utc::now());
    DocSection {
        id: row.try_get("id").unwrap_or_default(),
        slug: row.try_get("slug").unwrap_or_default(),
        title: row.try_get("title").unwrap_or_default(),
        category: row.try_get("category").unwrap_or_default(),
        badge: row.try_get("badge").unwrap_or_default(),
        summary: row.try_get("summary").unwrap_or_default(),
        content_md: row.try_get("content_md").unwrap_or_default(),
        sort_order: row.try_get("sort_order").unwrap_or_default(),
        published: row.try_get("published").unwrap_or(true),
        updated_by: row.try_get("updated_by").unwrap_or_default(),
        created_at: created_at.to_rfc3339(),
        updated_at: updated_at.to_rfc3339(),
    }
}

pub async fn list_docs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListDocsQuery>,
) -> Result<Json<ListDocsResponse>, StatusCode> {
    let include_drafts = if query.all.unwrap_or(false) {
        crate::auth::verify_admin_request(&state, &headers)
            .await
            .is_some()
    } else {
        false
    };
    let limit = crate::pagination::clamp_limit(query.limit, 50, 100);
    let cursor = crate::pagination::decode_pair_cursor(query.cursor.as_deref());
    let cursor_sort = cursor.as_ref().map(|(sort, _)| *sort);
    let cursor_id = cursor.as_ref().map(|(_, id)| *id);

    let sql = if include_drafts {
        "SELECT id, slug, title, category, badge, summary, content_md, sort_order, published, updated_by, created_at, updated_at
         FROM docs_sections
         WHERE ($1::bigint IS NULL OR (sort_order, id) > ($1::bigint, $2::bigint))
         ORDER BY sort_order ASC, id ASC
         LIMIT $3"
    } else {
        "SELECT id, slug, title, category, badge, summary, content_md, sort_order, published, updated_by, created_at, updated_at
         FROM docs_sections
         WHERE published = TRUE
           AND ($1::bigint IS NULL OR (sort_order, id) > ($1::bigint, $2::bigint))
         ORDER BY sort_order ASC, id ASC
         LIMIT $3"
    };

    let rows = sqlx::query(sql)
        .bind(cursor_sort)
        .bind(cursor_id)
        .bind(limit + 1)
        .fetch_all(&state.db)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let has_more = rows.len() as i64 > limit;
    let items: Vec<DocSection> = rows
        .into_iter()
        .take(limit as usize)
        .map(map_row)
        .collect();
    let next_cursor = if has_more {
        items
            .last()
            .map(|d| crate::pagination::encode_pair_cursor(d.sort_order as i64, d.id as i64))
    } else {
        None
    };
    let meta = crate::pagination::PageMeta::new(items.len(), limit, has_more, next_cursor);
    Ok(Json(ListDocsResponse { meta, items }))
}

pub async fn create_doc(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<DocSectionPayload>,
) -> Result<(StatusCode, Json<DocSection>), (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let slug = sanitize_slug(&payload.slug);
    let title = payload.title.trim().to_string();
    let category = payload.category.trim().to_string();
    let badge = payload.badge.trim().to_uppercase();
    let summary = payload.summary.trim().to_string();
    let content_md = payload.content_md.trim().to_string();

    if slug.is_empty() || title.is_empty() || content_md.is_empty() {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "Slug, judul, dan konten Markdown wajib diisi.",
        ));
    }

    let now = Utc::now();
    let row = sqlx::query(
        "INSERT INTO docs_sections (slug, title, category, badge, summary, content_md, sort_order, published, updated_by, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $10)
         RETURNING id, slug, title, category, badge, summary, content_md, sort_order, published, updated_by, created_at, updated_at",
    )
    .bind(&slug)
    .bind(&title)
    .bind(if category.is_empty() { "Umum" } else { &category })
    .bind(if badge.is_empty() { "DOC" } else { &badge })
    .bind(&summary)
    .bind(&content_md)
    .bind(payload.sort_order)
    .bind(payload.published)
    .bind(&admin_user)
    .bind(now)
    .fetch_one(&state.db)
    .await
    .map_err(|e| {
        if e.to_string().contains("duplicate key") {
            api_err(StatusCode::CONFLICT, "Slug sudah digunakan section lain.")
        } else {
            tracing::error!("failed to create doc section: {e}");
            api_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal membuat section dokumentasi.")
        }
    })?;

    let ip = client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "docs.created",
        &admin_user,
        &ip,
        &format!("Menambahkan section docs '{}' ({})", title, slug),
    )
    .await;

    Ok((StatusCode::CREATED, Json(map_row(row))))
}

pub async fn update_doc(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    Json(payload): Json<DocSectionPayload>,
) -> Result<Json<DocSection>, (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let slug = sanitize_slug(&payload.slug);
    let title = payload.title.trim().to_string();
    let category = payload.category.trim().to_string();
    let badge = payload.badge.trim().to_uppercase();
    let summary = payload.summary.trim().to_string();
    let content_md = payload.content_md.trim().to_string();

    if slug.is_empty() || title.is_empty() || content_md.is_empty() {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "Slug, judul, dan konten Markdown wajib diisi.",
        ));
    }

    let now = Utc::now();
    let row = sqlx::query(
        "UPDATE docs_sections
         SET slug = $1, title = $2, category = $3, badge = $4, summary = $5,
             content_md = $6, sort_order = $7, published = $8, updated_by = $9, updated_at = $10
         WHERE id = $11
         RETURNING id, slug, title, category, badge, summary, content_md, sort_order, published, updated_by, created_at, updated_at",
    )
    .bind(&slug)
    .bind(&title)
    .bind(if category.is_empty() { "Umum" } else { &category })
    .bind(if badge.is_empty() { "DOC" } else { &badge })
    .bind(&summary)
    .bind(&content_md)
    .bind(payload.sort_order)
    .bind(payload.published)
    .bind(&admin_user)
    .bind(now)
    .bind(id)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| {
        if e.to_string().contains("duplicate key") {
            api_err(StatusCode::CONFLICT, "Slug sudah digunakan section lain.")
        } else {
            tracing::error!("failed to update doc section: {e}");
            api_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memperbarui section dokumentasi.")
        }
    })?;

    let Some(row) = row else {
        return Err(api_err(StatusCode::NOT_FOUND, "Section dokumentasi tidak ditemukan."));
    };

    let ip = client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "docs.updated",
        &admin_user,
        &ip,
        &format!("Memperbarui section docs #{} '{}' ({})", id, title, slug),
    )
    .await;

    Ok(Json(map_row(row)))
}

pub async fn delete_doc(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
) -> Result<StatusCode, (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let res = sqlx::query("DELETE FROM docs_sections WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menghapus section."))?;

    if res.rows_affected() == 0 {
        return Err(api_err(StatusCode::NOT_FOUND, "Section dokumentasi tidak ditemukan."));
    }

    let ip = client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "docs.deleted",
        &admin_user,
        &ip,
        &format!("Menghapus section docs #{}", id),
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn reset_default_docs(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<ListDocsResponse>, (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = crate::auth::verify_admin_request(&state, &headers).await else {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    sqlx::query("DELETE FROM docs_sections")
        .execute(&state.db)
        .await
        .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal mereset tabel docs."))?;

    insert_default_sections(&state.db, &admin_user)
        .await
        .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal mengisi ulang default docs."))?;

    let ip = client_ip(&headers);
    crate::logs::record_log(
        &state.db,
        "docs.reset",
        &admin_user,
        &ip,
        "Reset seluruh dokumentasi ke konten default",
    )
    .await;

    let rows = sqlx::query(
        "SELECT id, slug, title, category, badge, summary, content_md, sort_order, published, updated_by, created_at, updated_at
         FROM docs_sections ORDER BY sort_order ASC, id ASC",
    )
    .fetch_all(&state.db)
    .await
    .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat ulang docs."))?;

    let items: Vec<DocSection> = rows.into_iter().map(map_row).collect();
    let count = items.len();
    let meta = crate::pagination::PageMeta::new(count, count as i64, false, None);
    Ok(Json(ListDocsResponse { meta, items }))
}

/// Seeds initial documentation sections into PostgreSQL (using ON CONFLICT DO NOTHING
/// so existing/custom sections are never overwritten, while newly added default sections are inserted).
pub async fn seed_default_docs_if_empty(pool: &PgPool) {
    if let Err(e) = insert_default_sections(pool, "system").await {
        tracing::error!("failed to seed default docs_sections: {e}");
    } else {
        tracing::info!("ensured default documentation sections in PostgreSQL");
    }
}

struct SeedDoc {
    slug: &'static str,
    title: &'static str,
    category: &'static str,
    badge: &'static str,
    summary: &'static str,
    sort_order: i32,
    content_md: &'static str,
}

async fn insert_default_sections(pool: &PgPool, actor: &str) -> Result<(), sqlx::Error> {
    let seeds = default_seed_docs();
    for s in seeds {
        sqlx::query(
            "INSERT INTO docs_sections (slug, title, category, badge, summary, content_md, sort_order, published, updated_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7, TRUE, $8)
             ON CONFLICT (slug) DO NOTHING",
        )
        .bind(s.slug)
        .bind(s.title)
        .bind(s.category)
        .bind(s.badge)
        .bind(s.summary)
        .bind(s.content_md)
        .bind(s.sort_order)
        .bind(actor)
        .execute(pool)
        .await?;
    }
    Ok(())
}

fn default_seed_docs() -> Vec<SeedDoc> {
    vec![
        SeedDoc {
            slug: "arsitektur-ekosistem",
            title: "Arsitektur & Ekosistem Idebox",
            category: "Arsitektur",
            badge: "ARCH",
            summary: "Gambaran menyeluruh web www.idebox.my.id, backend Rust idebox-api, database PostgreSQL, dan layanan pendukung di VPS.",
            sort_order: 10,
            content_md: r#"Platform **Idebox (`idebox.my.id`)** dirancang dengan pemisahan bersih antara **Frontend statis berkecepatan tinggi** di GitHub Pages dan **Backend API + Infrastruktur kontainer** yang berjalan ringan di VPS Linux menggunakan **Podman Quadlets** di belakang **Caddy** & **Cloudflare**.

### Peta Layanan & Subdomain

| Layanan | Domain | Hosting / Runtime | Fungsi Utama |
|---|---|---|---|
| **Web Portfolio & Tools** | `https://www.idebox.my.id` | GitHub Pages (Static SPA) | Portofolio, 90 Developer Tools, Tech News, Docs, & Admin Dashboard |
| **Idebox Playground** | `https://playground.idebox.my.id` | VPS — Bun + Vue 3 (`idebox-playground`) | Social feed (teks, styled text, foto Google Drive / MinIO), Google Sign-In, reaction, komentar & Inbox chat pribadi (view-once) |
| **Backend API** | `https://api.idebox.my.id` | VPS — Rust (`idebox-api` Quadlet) | REST API CMS, Docs, Playground, Live SSL/DNS/HTTP, Webhook Bin, Shortener, Secret Share, Auth |
| **Analytics** | `https://analytics.idebox.my.id` | VPS — Umami (Podman Quadlet) | Web analytics ramah privasi tanpa cookie tracking |
| **Status & Monitoring** | `https://status.idebox.my.id` | VPS — Uptime Kuma v2 (Podman) | Pemantauan uptime & latency layanan secara real-time |
| **Mock API & UI** | `https://mock.idebox.my.id` | VPS — Mockoon CLI + Node UI | Mock REST API & editor visual (`/_ui/`) dengan auth ke `idebox-api` |

### Alur Komunikasi Sistem

```text
Browser User
   │
   ├──► https://www.idebox.my.id  ──► Cloudflare DNS ──► GitHub Pages (Vue 3 SPA)
   │                                                          │
   └──► https://api.idebox.my.id  ──► Cloudflare DNS ──► VPS Caddy (Auto-HTTPS)
                                                              │
                                                        127.0.0.1:3100
                                                              │
                                                     idebox-api (Rust Axum)
                                                              │
                                                    umami-net (internal)
                                                              │
                                                    umami-db (PostgreSQL 16)
```

> **Prinsip Keamanan:** Seluruh container di VPS hanya di-bind ke `127.0.0.1` (tidak terekspos langsung ke internet). Semua trafik publik wajib melewati **Cloudflare** dan reverse proxy **Caddy** dengan TLS otomatis."#,
        },
        SeedDoc {
            slug: "tech-stack",
            title: "Tech Stack Frontend, Backend & Database",
            category: "Arsitektur",
            badge: "STACK",
            summary: "Daftar lengkap teknologi, library, framework, dan skema tabel PostgreSQL yang digunakan oleh Frontend & Backend.",
            sort_order: 20,
            content_md: r#"### 1. Frontend (`portofolio` — `www.idebox.my.id`)

| Komponen | Teknologi | Kegunaan |
|---|---|---|
| **Framework UI** | Vue 3 (Composition API) | Arsitektur komponen reaktif & ringan |
| **Build Tool** | Vite 6 (`@vitejs/plugin-vue`) | Dev server instan (HMR) & bundle production optimal |
| **State & Routing** | Pinia + Vue Router 4 | Manajemen tema, toast, site config, & SPA routing (`404.html` fallback) |
| **Styling & Motion** | Tailwind CSS 3, CSS Variables, GSAP, AOS | Dark/Light mode adaptif, glassmorphism, & animasi halus |
| **Tools Engine (100% Lokal)** | `js-yaml`, `smol-toml`, `fast-xml-parser`, `xlsx`, `marked`, `dompurify`, `qrcode`, `jsqr`, `exifr`, `zxcvbn`, `spark-md5`, `cronstrue`, `diff`, `js-beautify` | Memproses konversi, enkripsi, parsing, dan media langsung di memori browser tanpa upload ke server |

### 2. Backend (`idebox-api` — `api.idebox.my.id`)

| Komponen | Teknologi | Kegunaan |
|---|---|---|
| **Bahasa & Web Framework** | Rust (Edition 2021), **Axum 0.8**, **Tokio** | API berkinerja tinggi dengan penggunaan RAM sangat rendah (~15–30 MB) |
| **Database Driver** | **SQLx 0.8** (`PgPool`, `tls-rustls-ring`) | Query PostgreSQL asinkron + auto-migration saat startup |
| **HTTP & TLS Inspector** | `reqwest` (`rustls`), `tokio-rustls`, `webpki-roots`, `x509-parser` | Inspeksi sertifikat SSL/TLS asli, redirect chain, & RSS news paralel |
| **Keamanan & Auth** | `argon2` (Argon2id), `tower-http` (CORS, Body Limit 128 KB, Tracing) | Hash password tahan brute-force, session token 7 hari, SSRF guard, & IP rate limiting |
| **Container Runtime** | Multi-stage Dockerfile (`rust:1-slim-bookworm` → `debian:bookworm-slim`, non-root `uid 1001`) | Image container kecil, aman, & siap jalan di Podman Quadlet |

### 3. Database PostgreSQL 16 (`idebox`)

Berjalan di container `umami-db` (`postgres:16-alpine`) pada network internal `umami-net`. Tabel utama yang otomatis dibuat saat startup:

- `site_config` — Menyimpan konfigurasi CMS portofolio (`JSONB`) yang diedit lewat `/_manage-data`
- `docs_sections` — Menyimpan seluruh halaman/section dokumentasi (`/docs`) dalam format Markdown
- `admin_users` & `admin_sessions` — Akun admin (hash Argon2id, role, permissions JSONB) & token sesi 7 hari
- `contact_messages` — Inbox pesan dari formulir kontak + status pengiriman notifikasi Telegram
- `activity_logs` — Audit trail keamanan (login sukses/gagal, perubahan konten, spam honeypot, burn secret)
- `webhook_bins` & `webhook_requests` — Endpoint Request Bin sementara beserta riwayat payload masuk
- `short_links` — Pemendek URL (`/s/{code}`) + penghitung klik atomik
- `burn_secrets` — Penyimpanan ciphertext AES-256-GCM sementara untuk fitur Burn-After-Reading

### 4. Minimum Versi & System Requirements

| Layer / Komponen | Versi Minimum | Rekomendasi Production | Catatan Requirement |
|---|---|---|---|
| **Node.js** | `v20.19+` / `v22.12+` | **Node.js 24 LTS** | Wajib untuk Vite 6 (`^6.0.11`) & `@vitejs/plugin-vue` |
| **npm** | `v10.0+` | `v10+` / `v11+` | Package manager & script runner (`npm run build`) |
| **Vue / Vite / Tailwind** | Vue `3.4+`, Vite `6.0+`, Tailwind `3.4+` | Sesuai `package.json` | Pinia `2.1+`, Vue Router `4.2+`, PostCSS `8.4+` |
| **Browser Client** | Chrome `90+`, Firefox `90+`, Safari `15.4+`, Edge `90+` | Versi terbaru | Dibutuhkan untuk Web Crypto API (`AES-GCM`/`ECDH`), Clipboard API, Canvas & Web Audio |
| **Rust (`rustc` / `cargo`)** | **Rust `1.80+`** (Edition 2021) | **Rust `1.83+` / stable terbaru** | Wajib untuk kompilasi `axum 0.8`, `sqlx 0.8`, dan `rustls 0.23` |
| **PostgreSQL** | **PostgreSQL `14+`** | **PostgreSQL `16` (`16-alpine`)** | Membutuhkan `JSONB`, `TIMESTAMPTZ`, `BIGSERIAL`, & `DELETE ... RETURNING` |
| **OS Server VPS** | Linux + `systemd` (`v245+`) | Ubuntu `24.04 LTS` / Debian `12` | Dibutuhkan untuk integrasi Podman Quadlets & Caddy service |
| **Podman** | **Podman `4.4+`** | **Podman `4.9+` / `5.x`** | Quadlet (`/etc/containers/systemd/`) baru stabil mulai Podman 4.4+ |
| **Caddy Reverse Proxy** | **Caddy `2.7+`** | **Caddy `2.8+`** | Reverse proxy + penerbitan sertifikat TLS otomatis (Let's Encrypt) |
| **Hardware VPS** | 1 vCPU, 1 GB RAM, 15 GB SSD | **2 vCPU, 2 GB RAM, 20+ GB SSD** | Cukup untuk `idebox-api` (~20 MB RAM) + PostgreSQL + Umami + Uptime Kuma + Mockoon |
| **Firewall / Port VPS** | `80/TCP`, `443/TCP`, SSH custom | Hanya port publik via Caddy | Semua port internal (`3001–3102`, `5432`) wajib bind ke `127.0.0.1` / `umami-net` |"#,
        },
        SeedDoc {
            slug: "fitur-dan-penggunaan",
            title: "Daftar Fitur Web & Cara Penggunaan",
            category: "Fitur",
            badge: "FEAT",
            summary: "Penjelasan setiap halaman dan fitur utama di www.idebox.my.id beserta cara menggunakannya.",
            sort_order: 30,
            content_md: r#"### 1. Halaman Utama Portofolio (`/`)
Menampilkan profil, keahlian teknis, galeri proyek (termasuk filter kategori & modal detail), rekomendasi blog, dan formulir kontak. Kontennya bersifat **dinamis** — otomatis mengambil konfigurasi terbaru dari `GET /v1/site/config` di PostgreSQL.

### 2. Developer Tools Suite (`/tools`)
Berisi **60+ utilitas developer** yang terbagi ke dalam 9 kategori, dilengkapi pencarian cepat (nama & keyword). Mayoritas berjalan **100% lokal di browser** (data sensitif tidak pernah keluar dari perangkat), ditambah 4 tools **Live API** yang ditenagai VPS Rust.

### 3. Tech & Security News (`/news`)
Mengagregasi berita teknologi & keamanan siber terbaru dari **7 sumber kredibel** (*The Hacker News, BleepingComputer, Ars Technica, TechCrunch, MIT Technology Review, The Verge, Hacker News YC*) secara paralel melalui `GET /v1/news` dengan cache 15 menit.

### 4. Burn-After-Reading Secret Share (`/tools` → Live API & `/secret/:id`)
Cara berbagi `.env`, API key, atau password secara aman:
1. Buka tool **Burn-After-Reading Secret Share** di `/tools`.
2. Masukkan teks rahasia & pilih masa berlaku (TTL: 1 menit – 7 hari).
3. Browser mengenkripsi teks dengan **AES-256-GCM** (*Zero-Knowledge*). Kunci dekripsi hanya diletakkan di `#fragment` URL (tidak pernah dikirim ke server).
4. Kirim link `/secret/<id>#<key>` ke penerima. Begitu penerima menekan tombol **Buka & Hancurkan**, server mengembalikan ciphertext lalu **langsung menghapusnya permanen** (`DELETE ... RETURNING`).

### 5. Formulir Kontak + Telegram Bot + Anti-Spam
Pesan yang dikirim dari section Kontak dikirim ke `POST /v1/contact`:
- Dilindungi **Honeypot** (menjebak bot) dan **Rate Limit** (maks 5 pesan / 15 menit per IP).
- Tersimpan di PostgreSQL (`contact_messages`) dan langsung memicu notifikasi ke **Telegram Bot**.

### 6. Halaman Dokumentasi (`/docs`)
Menampilkan panduan lengkap arsitektur, fitur, tools, infrastruktur, dan runbook operasional dengan **Daftar Isi (TOC)** interaktif. Seluruh isinya disimpan di PostgreSQL (`docs_sections`) dan bisa dikelola langsung dari Dashboard.

### 7. Admin Dashboard (`/_manage-data`)
Panel manajemen terpusat yang dilindungi autentikasi Argon2id + session token:
- **Inbox Pesan**: Baca & hapus pesan kontak masuk.
- **Activity Logs**: Pantau riwayat login, perubahan konten, & insiden keamanan.
- **Users & Akses**: Kelola akun admin/editor dan hak akses (termasuk integrasi Mockoon UI).
- **Playground Monitor**: Pantau user Google yang login (foto profil, email, status), jumlah & daftar siapa saja yang memberi reaction/like, daftar komentar, blokir/aktifkan user, serta hapus post/komentar.
- **Konten Situs & Menu Dropdown**: Edit Hero, Tentang, Proyek, Blog, Kontak, serta kelompokkan menu navigasi ke dalam grup dropdown (seperti grup **Idebox**: Tools, News, Docs, Playground).
- **Docs Management**: Tambah, edit (dengan preview Markdown), atur urutan, sembunyikan/publish, atau hapus section dokumentasi."#,
        },
        SeedDoc {
            slug: "panduan-tools",
            title: "Panduan 60+ Developer Tools & Kegunaannya",
            category: "Tools",
            badge: "TOOL",
            summary: "Penjelasan 9 kategori tools di /tools, digunakan untuk apa, dan tips penggunaannya sehari-hari.",
            sort_order: 40,
            content_md: r#"Semua tools di halaman **`/tools`** bisa dicari melalui kotak pencarian di bagian atas (mendukung kata kunci seperti `json`, `jwt`, `sql`, `curl`, `qr`, `ssl`, `aes`, dll).

### 1. Format & Konversi (`{}`)
Digunakan untuk merapikan, memvalidasi, dan mengonversi format data konfigurasi atau payload API.
- **JSON Beautifier & Tree**: Format/minify JSON dengan tampilan **JSON Mode** (syntax highlighting + line numbers + validasi live), Tree collapsible, serta konversi `→ YAML`.
- **YAML / Multi-Format / `.env` / INI / `.properties` ↔ JSON**: Konversi cepat antar format config (JSON, YAML, TOML, XML, CSV, `.env`, INI, Java `.properties`).
- **JSON → TS / Go / Rust Struct**: Paste sampel respons API JSON untuk langsung menghasilkan definisi tipe TypeScript, struct Go (`json:"..."`), atau struct Rust (`serde`).
- **JSON Schema Generator & Validator**: Buat JSON Schema (Draft 2020-12) otomatis atau validasi payload JSON terhadap schema.
- **SQL INSERT / Tabular → JSON & SQL CRUD Generator**: Ubah hasil query terminal/INSERT ke JSON, atau generate query `SELECT/INSERT/UPDATE/DELETE` untuk PostgreSQL, MySQL, SQLite, & MSSQL.
- **HTML Viewer & cURL Converter**: Preview HTML sandboxed fullscreen & konversi perintah `cURL` ↔ `fetch`, `axios`, Python `requests`, Go `net/http`, Java `HttpClient`.

### 2. Developer Harian (`>_`)
Utilitas harian untuk debugging, manipulasi string, dan keamanan dev.
- **JSONPath Query Tester**: Uji ekspresi query seperti `$.users[*].name` pada dokumen JSON.
- **Regex Playground & Text Diff**: Uji pola regex beserta capture group/replace preview, dan bandingkan 2 teks per baris atau per kata.
- **Cron Parser & Visual Builder**: Terjemahkan ekspresi cron (mis. `0 9 * * 1-5`) ke Bahasa Indonesia.
- **Codec, Hash, ID & Auth**: Base64/Hex/URL codec, MD5/SHA-1/256/512, generator **UUID v4/v7, ULID, NanoID**, Password Generator + Entropy, **TOTP / 2FA Authenticator**, `.gitignore` & `.editorconfig` generator.

### 3. Web & Network (`NET`)
Untuk analisis protokol web, token, dan uji endpoint API.
- **JWT Inspector, Signer & Verifier**: Decode header/payload JSON, hitung mundur expiry, verifikasi & sign HMAC (`HS256/384/512`) 100% lokal.
- **HTTP Client / Webhook Tester (Import cURL)**: Paste perintah `cURL` langsung terurai menjadi Params, Headers, & Body JSON ala Postman, lalu kirim request langsung dari browser (atau lewat proxy).
- **HTTP Header, User-Agent, URL, Cookie, MIME, IPv4/CIDR & Port Reference**: Bedah header keamanan, hitung subnet CIDR, dan referensi port jaringan.

### 4. Data & Format Data (`DAT`)
- **Data Table Viewer (CSV/JSON/SQL/XLS/XLSX)**: Upload atau paste data tabel untuk melihatnya dalam grid interaktif (sort, filter, fullscreen, export).
- **Timestamp (WIB/WITA/WIT) & Timezone Converter**: Konversi Unix epoch ↔ ISO 8601 ↔ zona waktu Indonesia.
- **Markdown Live Preview (DOMPurify), CSS & SVG Optimizer**: Render Markdown aman, minify CSS, dan optimasi file SVG.

### 5. Gambar & Media (`IMG`)
Semua pemrosesan gambar/audio dilakukan lokal memakai **HTML5 Canvas & Web Audio API**:
- **Base64 ↔ Image + EXIF**, **Compress / Resize / Convert (WebP/JPEG/PNG)**, **Crop / Rotate / Flip**.
- **Favicon & Manifest Generator** (PNG 16/32/180/512px + `site.webmanifest`), **Color Palette (5 Warna Dominan)**, **EXIF Viewer & Privacy Stripper**.
- **QR Code Generator & Reader**, **Audio Trimmer → WAV 16-bit**, dan **GIF Frame Splitter**.

### 6. Generatif & Helper (`GEN`)
- **Random Data Generator (ID)**, **Mock Data dari JSON Schema**, **Dummy JSON API Builder** (siap download `.json`), plus kalkulator Tanggal/Umur, Cicilan/Bunga, Kurs, dan BMI.

### 7. Keamanan Lokal (`SEC`)
- **Crypto Suite**: Enkripsi/Dekripsi **AES-GCM**, **HMAC-SHA256**, dan **Diffie-Hellman (ECDH)** via Web Crypto API.
- **Password Strength (`zxcvbn`)**, **Constant-Time Hash Compare**, **Basic Auth Generator**, **Secret Leak Scanner** (deteksi `AKIA`, `ghp_`, `sk-`, JWT), dan **URL Sanitizer** (hapus `utm_*`, `fbclid`, `gclid`).

### 8. Kalkulator & Referensi (`REF`)
- Referensi HTTP Status Code (ID), Cheatsheet Git / Docker / Regex / Keyboard Shortcut, Chmod Calculator (`755`/`rwxr-xr-x`), WCAG Contrast Checker, dan CSS Generators (Gradient, Box-Shadow, Border-Radius, Flexbox/Grid).

### 9. Live API — Rust VPS (`API`)
Tools yang berinteraksi real-time dengan `https://api.idebox.my.id`:
- **Live SSL / DNS / HTTP Inspector**: Cek validitas sertifikat TLS, DNS A/AAAA, redirect hops, dan security headers (dilindungi SSRF guard).
- **Live Webhook Inspector (Request Bin)**: Buat URL unik untuk menangkap & menginspeksi callback webhook masuk secara real-time.
- **URL Shortener & Click Stats**: Buat shortlink `https://api.idebox.my.id/s/<kode>` + pantau statistik klik.
- **Burn-After-Reading Secret Share**: Berbagi secret terenkripsi sekali baca."#,
        },
        SeedDoc {
            slug: "infrastruktur-vps",
            title: "Infrastruktur VPS, Podman Quadlets & Caddy",
            category: "Infrastruktur",
            badge: "INFRA",
            summary: "Topologi server VPS Linux, isolasi container menggunakan Podman Quadlets (systemd), PostgreSQL 16, dan Caddy reverse proxy.",
            sort_order: 50,
            content_md: r#"Seluruh layanan backend dan pendukung berjalan pada **1 VPS Linux** menggunakan **Podman Quadlets** (integrasi native Podman + `systemd` di `/etc/containers/systemd/`) agar hemat memori, auto-restart saat crash/reboot, dan tanpa daemon root berat.

### Daftar Container & Service di VPS

| Container / Service | Image / Runtime | Port Lokal | Network | Domain |
|---|---|---|---|---|
| `idebox-api` | `ghcr.io/bie71/idebox-api:latest` | `127.0.0.1:3100` | `umami-net` | `api.idebox.my.id` |
| `umami-db` | `postgres:16-alpine` | `5432` (internal) | `umami-net` | Internal DB (`umami` & `idebox`) |
| `umami` | `ghcr.io/umami-software/umami:postgresql-latest` | `127.0.0.1:3102` | `umami-net` | `analytics.idebox.my.id` |
| `uptime-kuma` | `louislam/uptime-kuma:2` | `127.0.0.1:3101` | `podman` | `status.idebox.my.id` |
| `mockoon-myorbit` | `mockoon/cli:latest` | `127.0.0.1:3001` | `podman` | `mock.idebox.my.id` |
| `mockoon-ui.service` | Node.js (`/opt/mockoon-ui/server.mjs`) | `127.0.0.1:3002` | host | `mock.idebox.my.id/_ui/` |

### Contoh Unit Podman Quadlet (`/etc/containers/systemd/idebox-api.container`)

```ini
[Unit]
Description=Idebox Rust Utility API
After=network-online.target umami-db.service
Requires=umami-db.service

[Container]
ContainerName=idebox-api
Image=ghcr.io/bie71/idebox-api:latest
Network=umami.network
PublishPort=127.0.0.1:3100:3100
EnvironmentFile=/opt/containers/idebox-api/.env

[Service]
Restart=always
RestartSec=3

[Install]
WantedBy=multi-user.target
```

### Lokasi File Environment & Secrets (`chmod 600`)
Semua kredensial disimpan terpisah di VPS (tidak pernah di-commit ke Git):
- `/opt/containers/idebox-api/.env` — berisi `DATABASE_URL`, `TELEGRAM_BOT_TOKEN`, `TELEGRAM_CHAT_ID`, `ADMIN_TOKEN`
- `/opt/containers/umami/.env` — kredensial PostgreSQL & secret Umami
- `/opt/mockoon-ui/.env` — `AUTH_API_URL=http://127.0.0.1:3100`

### Contoh Reverse Proxy Caddy (`/etc/caddy/Caddyfile`)

```caddyfile
api.idebox.my.id {
    reverse_proxy 127.0.0.1:3100
}

analytics.idebox.my.id {
    reverse_proxy 127.0.0.1:3102
}

status.idebox.my.id {
    reverse_proxy 127.0.0.1:3101
}

mock.idebox.my.id {
    handle /_ui* {
        reverse_proxy 127.0.0.1:3002
    }
    handle {
        reverse_proxy 127.0.0.1:3001
    }
}
```"#,
        },
        SeedDoc {
            slug: "run-di-lokal",
            title: "Cara Menjalankan di Lokal (Frontend & Backend)",
            category: "Development",
            badge: "LOCAL",
            summary: "Panduan step-by-step menjalankan proyek portofolio (Vue 3) dan idebox-api (Rust + PostgreSQL) di komputer lokal.",
            sort_order: 60,
            content_md: r#"### Prasyarat Lokal (Minimum Requirements)
- **Node.js `v20.19+`** atau **`v22.12+`** (rekomendasi: **Node.js 24 LTS** + **npm `v10+`**) — syarat Vite 6
- **Rust Toolchain (`rustup`, `rustc`, `cargo`) minimal `1.80+`** (rekomendasi: **stable terbaru**) — syarat `axum 0.8` & `sqlx 0.8`
- **PostgreSQL `14+`** (rekomendasi: **PostgreSQL 16**, bisa langsung via Podman/Docker)
- **Podman `4.4+`** (opsional di lokal jika ingin test build & run container; wajib di VPS untuk Quadlets)
- **Git `2.30+`** & browser modern (Chrome/Edge/Firefox `90+`, Safari `15.4+`)

> Cek versi di terminal lokal sebelum mulai:
> ```bash
> node -v && npm -v && rustc --version && cargo --version && podman --version
> ```

---

### A. Menjalankan Frontend (`portofolio`)

```bash
# 1. Clone repository frontend
git clone https://github.com/bie71/portofolio.git
cd portofolio

# 2. Install seluruh dependency
npm install

# 3. (Opsional) Fetch cache berita teknologi lokal
npm run fetch:news

# 4. Jalankan Vite dev server (HMR)
npm run dev
# → Buka http://localhost:5173

# 5. Build production untuk verifikasi
npm run build
npm run preview
```

---

### B. Menjalankan Backend (`idebox-api`)

#### Langkah 1: Siapkan PostgreSQL lokal (via Podman)
```bash
podman run -d --name idebox-pg-local \
  -e POSTGRES_USER=idebox \
  -e POSTGRES_PASSWORD=secretpass \
  -e POSTGRES_DB=idebox \
  -p 127.0.0.1:5432:5432 \
  docker.io/library/postgres:16-alpine
```

#### Langkah 2: Jalankan server Rust (`cargo run`)
```bash
git clone https://github.com/bie71/idebox-api.git
cd idebox-api

DATABASE_URL="postgres://idebox:secretpass@127.0.0.1:5432/idebox" \
PUBLIC_BASE_URL="http://127.0.0.1:3100" \
ADMIN_USERNAME="admin" \
ADMIN_PASSWORD="password-kuat-lokal" \
PORT=3100 \
cargo run
```

Saat pertama kali berjalan, `idebox-api` otomatis:
1. Menjalankan migrasi semua tabel PostgreSQL (`db::init_db`).
2. Melakukan seed akun admin awal (jika `ADMIN_USERNAME` & `ADMIN_PASSWORD` diisi).
3. Melakukan seed konten awal `docs_sections` jika tabel masih kosong.

#### Langkah 3: Verifikasi API lokal
```bash
curl -s http://127.0.0.1:3100/health
curl -s http://127.0.0.1:3100/v1/docs
```

#### (Opsional) Build & Run Container Lokal dengan Podman
```bash
podman build -t localhost/idebox-api:latest .
podman run --rm -p 127.0.0.1:3100:3100 \
  -e DATABASE_URL="postgres://idebox:secretpass@host.containers.internal:5432/idebox" \
  localhost/idebox-api:latest
```"#,
        },
        SeedDoc {
            slug: "deploy-otomatis-dns",
            title: "Flow Deploy Otomatis (CI/CD) & Konfigurasi Domain DNS",
            category: "Deployment",
            badge: "CI/CD",
            summary: "Alur lengkap dari git push di lokal hingga otomatis live di GitHub Pages & VPS dengan custom domain Cloudflare DNS.",
            sort_order: 70,
            content_md: r#"Baik Frontend maupun Backend menggunakan **GitHub Actions** sehingga setiap `git push origin main` otomatis ter-build dan ter-deploy ke production tanpa langkah manual.

---

### 1. Flow CI/CD Frontend (`portofolio` → GitHub Pages)

```text
git push origin main (portofolio)
   │
   ▼
GitHub Actions (.github/workflows/deploy.yml)
   ├── 1. Setup Node 24 & npm install
   ├── 2. npm run fetch:news  (update fallback berita)
   ├── 3. npm run build       (vite build + copy dist/index.html → dist/404.html)
   └── 4. Upload & Deploy artifact ./dist → GitHub Pages
   │
   ▼
Live di https://www.idebox.my.id (SPA routing aman berkat 404.html)
```

---

### 2. Flow CI/CD Backend (`idebox-api` → GHCR → VPS Podman Quadlet)

```text
git push origin main (idebox-api)
   │
   ▼
GitHub Actions (.github/workflows/deploy.yml)
   ├── Job 1: build-and-push
   │     ├── Login ke ghcr.io dengan GITHUB_TOKEN
   │     ├── Build multi-stage Dockerfile (rust:1-slim → debian:bookworm-slim)
   │     └── Push image ghcr.io/bie71/idebox-api:latest & :sha-<commit>
   │
   └── Job 2: deploy-vps (appleboy/ssh-action)
         ├── SSH ke VPS memakai secrets (VPS_HOST, VPS_PORT, VPS_USER, VPS_SSH_KEY)
         ├── podman login ghcr.io
         ├── podman pull ghcr.io/bie71/idebox-api:latest
         ├── systemctl daemon-reload
         ├── systemctl restart idebox-api.service
         └── systemctl is-active idebox-api.service
   │
   ▼
Live di https://api.idebox.my.id
```

**Repository Secrets yang wajib diset di GitHub `idebox-api`:**
- `VPS_HOST` — IP publik VPS
- `VPS_PORT` — Port SSH custom VPS
- `VPS_USER` — User SSH (mis. `root`)
- `VPS_SSH_KEY` — Private key SSH yang public key-nya terdaftar di `~/.ssh/authorized_keys` VPS

---

### 3. Flow Setup Domain & DNS (Cloudflare → GitHub Pages & VPS)

1. **Tambahkan domain `idebox.my.id` di Cloudflare** dan arahkan Nameserver di registrar ke NS Cloudflare.
2. **Atur DNS Records di Cloudflare:**

| Type | Name | Target / Content | Proxy Status | Tujuan |
|---|---|---|---|---|
| `CNAME` | `www` | `bie71.github.io` | DNS Only / Proxied | Frontend GitHub Pages (`www.idebox.my.id`) |
| `A` | `api` | `<IP_VPS>` | Proxied / DNS Only | Backend Rust via Caddy (`api.idebox.my.id`) |
| `A` | `analytics` | `<IP_VPS>` | Proxied / DNS Only | Umami Analytics (`analytics.idebox.my.id`) |
| `A` | `status` | `<IP_VPS>` | Proxied / DNS Only | Uptime Kuma (`status.idebox.my.id`) |
| `A` | `mock` | `<IP_VPS>` | Proxied / DNS Only | Mockoon API & UI (`mock.idebox.my.id`) |

3. **Custom Domain di GitHub Pages:**
   - Masuk ke **Settings → Pages → Custom domain**, isi `www.idebox.my.id` lalu centang **Enforce HTTPS**.
4. **SSL/TLS di Cloudflare & Caddy:**
   - Set mode SSL/TLS Cloudflare ke **Full (strict)**.
   - Di VPS, **Caddy** otomatis menerbitkan & memperbarui sertifikat Let's Encrypt untuk seluruh subdomain yang mengarah ke VPS, lalu meneruskan request ke port lokal container (`127.0.0.1:3100`, `3101`, `3102`, `3001`, `3002`)."#,
        },
        SeedDoc {
            slug: "command-podman-vps",
            title: "Command Penting Podman & Operasional VPS",
            category: "Operasional",
            badge: "PODMAN",
            summary: "Cheatsheet perintah penting Podman, systemd Quadlet, PostgreSQL, Caddy, dan troubleshooting di VPS.",
            sort_order: 80,
            content_md: r#"Kumpulan perintah operasional yang paling sering dipakai saat mengelola VPS Idebox berbasis **Podman Quadlets**.

### 1. Cek Status Container, Service & Resource
```bash
# Daftar semua container berjalan beserta port & network
podman ps --format 'table {{.Names}}\t{{.Status}}\t{{.Ports}}\t{{.Networks}}'

# Cek semua container (termasuk yang berhenti)
podman ps -a

# Pantau penggunaan CPU & RAM secara real-time
podman stats --no-stream

# Cek status systemd Quadlet service
systemctl status idebox-api.service --no-pager
systemctl is-active idebox-api.service umami-db.service umami.service caddy.service
```

### 2. Melihat & Memantau Logs
```bash
# 100 baris log terakhir container idebox-api
podman logs --tail 100 idebox-api

# Follow log secara real-time (live tail)
podman logs -f --tail 50 idebox-api

# Log systemd / Quadlet jika container gagal start
journalctl -u idebox-api.service -n 80 --no-pager
journalctl -u caddy.service -n 50 --no-pager
```

### 3. Deploy Manual / Restart Setelah Edit Quadlet atau `.env`
```bash
# Pull image terbaru dari GHCR
podman pull ghcr.io/bie71/idebox-api:latest

# Reload definisi Quadlet di /etc/containers/systemd/ lalu restart service
systemctl daemon-reload
systemctl restart idebox-api.service
systemctl status idebox-api.service --no-pager

# Verifikasi endpoint health
curl -s https://api.idebox.my.id/health
```

### 4. Manajemen PostgreSQL (`umami-db`) di Dalam Container
```bash
# Daftar seluruh tabel di database idebox
podman exec umami-db psql -U umami -d idebox -c '\dt'

# Masuk ke prompt interaktif psql
podman exec -it umami-db psql -U umami -d idebox

# Backup database idebox ke file SQL terkompresi
podman exec umami-db pg_dump -U umami idebox | gzip > /root/backup-idebox-$(date +%F).sql.gz

# Restore backup jika diperlukan
gunzip -c /root/backup-idebox-YYYY-MM-DD.sql.gz | podman exec -i umami-db psql -U umami -d idebox
```

### 5. Network, Storage & Cleanup Image Lama
```bash
# Cek daftar network Podman
podman network ls
podman network inspect umami-net

# Cek ruang disk yang dipakai image/container/volume
podman system df

# Hapus image lama/dangling yang sudah tidak terpakai (hemat disk VPS)
podman image prune -af
```

### 6. Validasi & Reload Caddy Reverse Proxy
```bash
# Validasi sintaks Caddyfile sebelum reload
caddy validate --config /etc/caddy/Caddyfile

# Reload konfigurasi Caddy tanpa memutus koneksi aktif
systemctl reload caddy

# Cek port lokal yang sedang listening
ss -tlnp | grep -E '3001|3002|3100|3101|3102|80|443'
```"#,
        },
        SeedDoc {
            slug: "google-drive-media",
            title: "Media Storage & CRUD (Google Drive / MinIO)",
            category: "Fitur",
            badge: "MEDIA",
            summary: "Upload dan kelola file umum (gambar, favicon, icon, SVG, PDF, arsip) ke Google Drive atau MinIO melalui idebox-api dan Dashboard Admin.",
            sort_order: 45,
            content_md: r#"Fitur **Media Storage** memungkinkan admin mengunggah, melihat daftar, mengganti nama (*rename*), menyalin URL, dan menghapus file apa saja (batas ukuran configurable via env `MAX_UPLOAD_MB`, default **25 MB**, maksimal **1024 MB / 1 GB**) melalui backend `idebox-api`. Media dapat disimpan di **Google Drive** (default) atau **MinIO / S3-compatible** (opsional, untuk development maupun production) dan selalu disajikan lewat proxy streaming agar hemat RAM VPS.

File aset lokal bawaan (`public/img/*`) tetap dipertahankan apa adanya. Fitur ini dipakai sebagai cara modern saat ingin mengganti gambar Hero, thumbnail Proyek, cover Blog, **Favicon**, icon, maupun menyimpan file umum lainnya tanpa perlu commit ulang ke Git.

### Pemilihan Backend Storage

| Backend | Aktif Jika | Catatan |
|---|---|---|
| **Google Drive** | `GDRIVE_CLIENT_ID`, `GDRIVE_CLIENT_SECRET`, `GDRIVE_REFRESH_TOKEN` terisi dan MinIO tidak lengkap | Folder opsional `GDRIVE_FOLDER_ID`, `GDRIVE_PLAYGROUND_FOLDER_ID` & `GDRIVE_INBOX_FOLDER_ID` (fallback `GDRIVE_FOLDER_ID`) |
| **MinIO / S3-compatible** | `MINIO_ENDPOINT`, `MINIO_ACCESS_KEY`, `MINIO_SECRET_KEY` terisi | Bucket dibuat otomatis saat startup; prefix khusus Inbox via `MINIO_INBOX_PREFIX` (default `inbox/`); kredensial MinIO tidak pernah dikirim ke browser |

- Jika **keduanya** dikonfigurasi, **MinIO diprioritaskan** untuk upload, daftar file, dan streaming media. Jika env MinIO hanya terisi sebagian, startup mencatat warning dan MinIO dinonaktifkan.
- `GET /v1/media/status` mengembalikan detail konfigurasi aktif: `configured`, `storage` (`google_drive`, `minio`, atau `null`), `source` (`env`/`dashboard`/`none`), `folder_id`, `max_upload_mb`, `updated_by`, `updated_at`, status MinIO (endpoint/bucket/region/`inbox_prefix`/flag kredensial), dan status Google Drive (client_id/folder/`playground_folder_id`/`inbox_folder_id`/flag secret). Secret tidak pernah dikembalikan.
- Konfigurasi juga dapat diubah dari Dashboard Admin tab **Media Storage** lewat `PUT /v1/media/config` (langsung aktif tanpa restart) atau dikembalikan ke env lewat `DELETE /v1/media/config`. Config dashboard disimpan terenkripsi AES-256-GCM di tabel `media_config`; kunci diturunkan dari env `MEDIA_CONFIG_KEY` (fallback `ADMIN_TOKEN`). Form dashboard juga mencakup `inbox_prefix` (MinIO) dan `inbox_folder_id` (Google Drive) untuk folder media Inbox Playground.
- **Keamanan config dashboard:** hanya role admin; endpoint status/config `Cache-Control: no-store`; secret write-only dan tidak pernah tampil di API/log; `MINIO_ENDPOINT` divalidasi (`http`/`https`, tanpa kredensial/query/fragment, menolak link-local/metadata IP); nama bucket, region, dan folder ID divalidasi; perubahan dicatat di activity log.
- `MAX_UPLOAD_MB` tetap env-only dan butuh restart.
- Backend berlaku global. Saat pindah backend, file lama di backend sebelumnya tidak otomatis muncul di daftar dan URL `/v1/media/{id}` lama tidak dilayani. Upload ulang file yang masih dipakai dan perbarui URL di konten. Metadata MinIO ada di tabel PostgreSQL `media_objects`, sedangkan file fisik ada di bucket MinIO—backup keduanya bersamaan.

### Endpoint REST API (`api.idebox.my.id`)

| Method | Endpoint | Akses | Fungsi |
|---|---|---|---|
| `GET` | `/v1/media/status` | Admin | Status detail storage aktif, backend (`storage`), sumber (`source`), kredensial (tanpa secret), & batas upload |
| `PUT` | `/v1/media/config` | Admin | Simpan konfigurasi MinIO/Google Drive dari dashboard (terenkripsi di PostgreSQL, langsung aktif) |
| `DELETE` | `/v1/media/config` | Admin | Reset konfigurasi media ke env |
| `GET` | `/v1/media?q=...&limit=50&page_token=...` | Admin | Daftar file dari backend aktif (folder Drive atau `media_objects`) + pencarian & pagination |
| `POST` | `/v1/media/upload` | Admin | Upload file umum (`multipart/form-data`: `file`, `name`, `public`; streaming ke disk lalu streaming ke Drive/MinIO) |
| `GET` | `/v1/media/{id}` | Publik | Proxy stream file dengan `Content-Type` asli & `Cache-Control: 1 hari` (bebas CORS/hotlink) |
| `PATCH` | `/v1/media/{id}` | Admin | Rename atau ubah deskripsi file di backend aktif |
| `DELETE` | `/v1/media/{id}` | Admin | Hapus permanen file dari backend aktif |

### Panduan Konfigurasi Google Drive

Karena akun Google Drive pribadi (`@gmail.com`) tidak mendukung kuota storage via Service Account, backend Google Drive memakai **OAuth2 Refresh Token** yang aman di sisi server.

1. **Buat Project & Aktifkan Google Drive API**
   - Buka [Google Cloud Console](https://console.cloud.google.com/), buat project baru (misal `idebox-media`).
   - Masuk ke **APIs & Services → Library**, cari **Google Drive API**, lalu klik **Enable**.
2. **Konfigurasi OAuth Consent Screen**
   - Masuk ke **APIs & Services → OAuth consent screen** (atau **Google Auth Platform → Audience**).
   - Pilih **External**, isi App Name (`Idebox Media`) & email Anda.
   - Di bagian **Test Users**, tambahkan alamat email Gmail pemilik Google Drive Anda.
   - *(Opsional tapi sangat disarankan)*: klik **Publish App** ke status *In Production* agar Refresh Token tidak kadaluarsa setiap 7 hari (tidak perlu verifikasi Google karena hanya dipakai akun sendiri; saat login cukup klik *Advanced → Go to Idebox Media*).
3. **Buat OAuth 2.0 Client ID**
   - Masuk ke **APIs & Services → Credentials → + Create Credentials → OAuth client ID**.
   - Pilih **Web application**, beri nama `Idebox API`.
   - Tambahkan **Authorized redirect URI**: `https://developers.google.com/oauthplayground`
   - Klik **Create**, lalu simpan **`Client ID`** dan **`Client Secret`**.
4. **Ambil Refresh Token via OAuth 2.0 Playground**
   - Buka [OAuth 2.0 Playground](https://developers.google.com/oauthplayground/).
   - Klik ikon **Gear (Settings)** di kanan atas → centang **Use your own OAuth credentials** → masukkan `OAuth Client ID` & `OAuth Client secret`.
   - Di panel kiri (**Step 1**), pilih scope `https://www.googleapis.com/auth/drive.file` (atau `https://www.googleapis.com/auth/drive` jika ingin melihat semua file di folder tersebut).
   - Klik **Authorize APIs**, login dengan akun Google Anda, lalu izinkan akses.
   - Di **Step 2**, klik **Exchange authorization code for tokens**, lalu salin nilai **`Refresh token`**.
5. **Buat Folder Khusus di Google Drive**
   - Buat folder baru di Google Drive (misal `idebox-media`), buka foldernya, lalu salin **Folder ID** dari URL browser: `https://drive.google.com/drive/folders/<GDRIVE_FOLDER_ID>`.
6. **Pasang Environment Variables di VPS**
   Tambahkan ke file environment Quadlet `idebox-api` di VPS lalu restart service:

```bash
GDRIVE_CLIENT_ID=xxxx.apps.googleusercontent.com
GDRIVE_CLIENT_SECRET=GOCSPX-xxxx
GDRIVE_REFRESH_TOKEN=1//04xxxx
GDRIVE_FOLDER_ID=1AbCdEfGhIjKlMnOpQrStUvWxYz
# Opsional: folder khusus Playground & Inbox chat pribadi
GDRIVE_PLAYGROUND_FOLDER_ID=
GDRIVE_INBOX_FOLDER_ID=
MAX_UPLOAD_MB=1024
```

### Panduan Konfigurasi MinIO (Lokal & Production)

MinIO adalah opsi self-hosted yang cocok untuk lokal (Podman) maupun production tanpa bergantung kuota Google Drive. `idebox-api` berbicara ke MinIO lewat API S3 bertanda tangan SigV4; **MinIO tidak perlu diekspos ke publik**, cukup dapat dijangkau oleh container `idebox-api`.

**Lokal (Podman):**

```bash
podman network create idebox-local 2>/dev/null || true
podman run -d --name minio-local --network idebox-local \
  -p 127.0.0.1:9000:9000 -p 127.0.0.1:9001:9001 \
  -e MINIO_ROOT_USER=admin -e MINIO_ROOT_PASSWORD=password123 \
  -v idebox-minio-data:/data \
  docker.io/minio/minio server /data --console-address ":9001"
```

Jalankan `idebox-api` di network yang sama (`--network idebox-local`) dengan env:

```bash
MINIO_ENDPOINT=http://minio-local:9000
MINIO_ACCESS_KEY=admin
MINIO_SECRET_KEY=password123
MINIO_BUCKET=idebox-media
MINIO_REGION=us-east-1
# Opsional: prefix objek khusus Inbox chat pribadi (default inbox/)
MINIO_INBOX_PREFIX=inbox/
```

**Production (Podman Quadlet):**

1. Jalankan service MinIO dengan volume persisten (misal `/etc/containers/systemd/idebox-minio.container`) pada network yang sama dengan `idebox-api`:

```ini
[Container]
ContainerName=idebox-minio
Image=docker.io/minio/minio:latest
Network=idebox-net
Volume=idebox-minio-data:/data
Environment=MINIO_ROOT_USER=admin
Environment=MINIO_ROOT_PASSWORD=ganti-dengan-secret-kuat
Exec=server /data --console-address ":9001"
```

2. Tambahkan env berikut ke Quadlet `/etc/containers/systemd/idebox-api.container` (pastikan `Network=idebox-net` sama):

```ini
Environment=MINIO_ENDPOINT=http://idebox-minio:9000
Environment=MINIO_ACCESS_KEY=admin
Environment=MINIO_SECRET_KEY=ganti-dengan-secret-kuat
Environment=MINIO_BUCKET=idebox-media
Environment=MINIO_REGION=us-east-1
# Opsional: prefix objek khusus Inbox chat pribadi (default inbox/)
Environment=MINIO_INBOX_PREFIX=inbox/
```

3. Reload systemd, restart `idebox-minio.service` lalu `idebox-api.service`. Bucket `idebox-media` dibuat otomatis saat startup jika belum ada. Cek log `MinIO media storage enabled` dan pastikan `GET /v1/media/status` mengembalikan `configured: true` dengan `storage: "minio"`.
4. Jika memakai endpoint HTTPS, gunakan hostname dengan sertifikat valid (root CA bawaan); untuk jaringan internal Podman, `http://idebox-minio:9000` cukup. Tidak perlu menambahkan route Caddy untuk MinIO.
5. Backup volume `idebox-minio-data` dan tabel PostgreSQL `media_objects` secara berkala.

> **Catatan Reverse Proxy:** Jika domain `api.idebox.my.id` melewati **Cloudflare Proxy (Orange Cloud)** paket Free, Cloudflare membatasi ukuran 1 HTTP request body maksimal **100 MB**. Untuk upload di atas 100 MB hingga **1 GB**, pastikan subdomain API menggunakan mode **DNS Only (Grey Cloud)** atau langsung ke Caddy VPS.

```bash
systemctl --user restart idebox-api
# atau jika system quadlet:
systemctl restart idebox-api
```

### Cara Pakai di Dashboard (`/_manage-data`)
- Buka tab **Media Storage** untuk melihat status konfigurasi aktif (backend, sumber env/dashboard, endpoint/bucket/folder/prefix Inbox, status kredensial tanpa secret), mengubah konfigurasi MinIO/Google Drive lewat form termasuk **Inbox Prefix** & **Inbox Folder ID** (langsung aktif tanpa restart), atau **Reset ke ENV**. Perubahan backend tidak memindahkan file lama—upload ulang dan perbarui URL.
- Di tab yang sama, unggah file umum, cari, *rename*, salin URL proxy (`https://api.idebox.my.id/v1/media/<id>`), atau hapus file. Label backend mengikuti `storage` dari `/v1/media/status`.
- Gunakan tombol **Upload** langsung di sebelah field **Gambar Hero**, **Gambar Proyek**, **Gambar Blog**, atau **Favicon URL** (di tab **Kontak, Menu & Footer**), lalu klik **Simpan Perubahan**."#,
        },
        SeedDoc {
            slug: "idebox-playground",
            title: "Idebox Playground (Social Feed, Google Sign-In & Moderasi)",
            category: "Fitur",
            badge: "SOCIAL",
            summary: "Ruang sosial media di https://playground.idebox.my.id yang berjalan dengan Bun, login akun Google, foto ke Google Drive atau MinIO, reaction, komentar editable, proteksi anti-spam/anti-injection, dan monitoring di Admin Dashboard.",
            sort_order: 48,
            content_md: r#"**Idebox Playground** ([`https://playground.idebox.my.id`](https://playground.idebox.my.id)) adalah aplikasi web terpisah berbasis **Bun + Vue 3 + Vite + Tailwind CSS** yang mewarisi sistem desain *dark/light mode* serta konfigurasi navigasi grup dropdown dari portofolio (`GET /v1/site/config`).

### Fitur Utama

1. **Akses Publik Read-Only + Wajib Login Google untuk Interaksi**
   - Pengunjung tanpa login dapat membaca seluruh feed dan komentar secara publik (*read-only*).
   - Untuk membuat postingan, memberi reaction, atau berkomentar, pengguna wajib login menggunakan **akun Google** (`POST /v1/auth/google` via Google Identity Services).
   - Data akun user sosial disimpan terpisah di tabel `playground_users` & `playground_sessions` sehingga **terisolasi total** dari tabel `admin_users`.
2. **Tiga Mode Postingan + Gaya Teks**
   - **Teks:** Status teks biasa hingga 2.000 karakter.
   - **Styled Text (ala Facebook):** Kartu status berwarna (maks 220 karakter) dengan 6 preset tema (`ocean`, `sunset`, `emerald`, `violet`, `midnight`, `coral`), 5 gaya font (`classic`, `serif`, `mono`, `script`, `neon`), serta perataan teks (`center` / `left`).
   - **Foto / Gambar:** Upload gambar (JPG, PNG, WebP, atau GIF, maks 5 MB) melalui `POST /v1/playground/media/upload` yang langsung tersimpan ke storage aktif: **Google Drive** (`GDRIVE_PLAYGROUND_FOLDER_ID` atau fallback `GDRIVE_FOLDER_ID`) atau **MinIO** (bucket `MINIO_BUCKET`). Saat post dihapus, file media ikut dihapus.
   - **Inbox Chat Pribadi (Khusus Teman Mutual):** Chat teks, foto, dan **foto sekali lihat (view-once)** hanya antar teman mutual aktif. Media Inbox disimpan ke folder/prefix khusus: Google Drive `GDRIVE_INBOX_FOLDER_ID` (fallback `GDRIVE_FOLDER_ID`) atau MinIO `MINIO_INBOX_PREFIX` (default `inbox/`). Foto view-once dibuka atomik sekali (`POST /v1/playground/inbox/messages/{id}/open`), dikirim dengan `Cache-Control: no-store`, lalu objeknya dihapus best-effort setelah dibuka. Daftar percakapan & pesan memakai cursor pagination, plus ringkasan unread untuk badge/notifikasi Playground.
3. **Privasi Postingan (`public` / `friends` / `private`) & Pertemanan Mutual**
   - **Publik:** Terbaca oleh siapa saja termasuk pengunjung *read-only*.
   - **Teman Mutual:** Hanya penulis dan pengguna yang saling terhubung sebagai teman mutual (request + accept) yang dapat melihat, memberi reaction, atau berkomentar.
   - **Hanya Saya (`private`):** Hanya terlihat oleh pemilik postingan (dan moderasi Admin Dashboard). Gambar berstatus `private` tidak dibuat publik di Google Drive, diblokir di `/v1/media/{id}`, dan hanya dilayani lewat endpoint berhak akses khusus `GET /v1/playground/media/{id}` (berlaku sama untuk MinIO).
   - Pemilik post juga dapat mengubah privasi postingan kapan saja lewat `PATCH /v1/playground/posts/{id}`.
   - **Privasi Email (`email_visibility`):** default `private` (hanya pemilik). Nilai `friends` menampilkan email author di feed/komentar hanya kepada teman mutual, `public` kepada semua pengunjung; diubah lewat `PUT /v1/playground/settings`.
4. **Reaction & Komentar (Bisa Edit & Hapus)**
   - 5 tipe reaction (`like`, `love`, `haha`, `wow`, `fire`) — 1 user per post, dapat di-toggle atau diganti.
   - Komentar dapat ditambah (`POST`), **diedit inline** oleh penulisnya (`PATCH /v1/playground/comments/{id}` dengan penanda `(diedit)`), dan dihapus oleh penulis komentar atau pemilik post (`DELETE`).
5. **Proteksi Anti-Spam & Anti-Injection**
   - **Rate Limiting:** Pembatasan per `user_id` dan IP (cooldown post 20 detik / maks 10 per jam; cooldown komentar 5 detik / maks 30 per jam; cooldown edit 3 detik; permintaan teman maks 30 per jam; upload maks 12 per jam & 20 gambar per hari).
   - **Deteksi Duplikat:** Menolak teks post atau komentar yang persis sama dalam rentang waktu singkat.
   - **Anti-Injection:** Seluruh teks disanitasi (`sanitize_plain_text`, menolak null-byte & kontrol karakter) dan dirender tanpa `v-html`; upload media memeriksa **magic bytes** file asli (menolak SVG/HTML); preset tema, gaya font, perataan teks, dan privasi divalidasi terhadap allowlist; `media_file_id` divalidasi kepemilikannya (anti-IDOR).
6. **Monitoring & Moderasi di Admin Dashboard (`/_manage-data` → tab `Playground`)**
   - Melihat daftar seluruh user Google yang login (foto profil, nama, email, status aktif/diblokir, jumlah post, like diterima/diberikan, jumlah komentar).
   - Memfilter post berdasarkan user atau kata kunci, melihat badge privasi (`public`/`friends`/`private`), **siapa saja yang memberi like/reaction** beserta foto profil & email-nya, melihat seluruh isi komentar, memblokir/mengaktifkan akun user, serta menghapus post/komentar.

### Endpoint API Playground (`api.idebox.my.id`)

| Method | Endpoint | Akses | Fungsi |
|---|---|---|---|
| `GET` | `/v1/auth/google/config` | Publik | Cek status & `client_id` Google Sign-In |
| `POST` | `/v1/auth/google` | Publik | Verifikasi `id_token` Google & terbitkan session token |
| `GET` | `/v1/auth/google/me` | Google User | Info profil user yang sedang login |
| `POST` | `/v1/auth/google/logout` | Google User | Hapus sesi login Google aktif |
| `PATCH` | `/v1/playground/profile` | Google User | Ubah nama tampilan profil (email mengikuti Google, privasi diatur terpisah) |
| `PUT` | `/v1/playground/settings` | Google User | Ubah privasi email (`email_visibility`: `public` / `friends` / `private`, default `private`) |
| `POST` | `/v1/playground/profile/avatar` | Google User | Upload foto profil baru (maks 5 MB, Google Drive / MinIO) |
| `DELETE` | `/v1/playground/account` | Google User | Tutup akun Playground permanen & hapus media terkait |
| `GET` | `/v1/playground/posts` | Publik / Auth | Daftar feed terfilter privasi (`filter=all\|friends\|mine`, cursor pagination) |
| `POST` | `/v1/playground/media/upload` | Google User | Upload gambar (maks 5 MB, magic bytes check, opsi `visibility`) ke Google Drive / MinIO |
| `GET` | `/v1/playground/media/{id}` | Pemilik / Admin | Stream media `private` berhak akses khusus |
| `POST` | `/v1/playground/posts` | Google User | Buat post baru (`text`, `styled_text` + font/align, `image`) dengan privasi |
| `PATCH` | `/v1/playground/posts/{id}` | Pemilik Post | Ubah privasi post (`public` / `friends` / `private`) & sinkron izin media |
| `DELETE` | `/v1/playground/posts/{id}` | Pemilik Post | Hapus post & file media terkait |
| `GET` | `/v1/playground/friends` | Google User | Daftar teman mutual, permintaan masuk & keluar |
| `GET` | `/v1/playground/friends/discover` | Google User | Cari pengguna Playground untuk diajak berteman |
| `POST` | `/v1/playground/friends/request` | Google User | Kirim permintaan teman mutual |
| `POST` | `/v1/playground/friends/{user_id}/accept` | Google User | Terima permintaan teman masuk |
| `DELETE` | `/v1/playground/friends/{user_id}` | Google User | Tolak, batalkan permintaan, atau putus pertemanan |
| `GET` | `/v1/playground/inbox/conversations` | Google User | Daftar percakapan Inbox (cursor pagination, unread per peer) |
| `POST` | `/v1/playground/inbox/conversations` | Google User | Buka / buat percakapan pribadi dengan teman mutual (`user_id`) |
| `GET` | `/v1/playground/inbox/conversations/{id}/messages` | Google User | Daftar pesan (`cursor` untuk pesan lama, `after_id` untuk polling pesan baru) |
| `POST` | `/v1/playground/inbox/conversations/{id}/messages` | Google User | Kirim pesan `text`, `image`, atau `view_once` (multipart `file`, maks 5 MB, magic bytes) |
| `POST` | `/v1/playground/inbox/conversations/{id}/read` | Google User | Tandai percakapan sudah dibaca |
| `GET` | `/v1/playground/inbox/unread` | Google User | Ringkasan total pesan belum dibaca & pesan terbaru untuk notifikasi |
| `GET` | `/v1/playground/inbox/media/{id}` | Google User | Stream gambar Inbox biasa (`private, no-store`) |
| `POST` | `/v1/playground/inbox/messages/{id}/open` | Google User | Buka foto view-once secara atomik (sekali saja, lalu objek dihapus) |
| `POST` | `/v1/playground/posts/{id}/react` | Google User | Toggle / ganti reaction pada post (cek visibilitas) |
| `GET` | `/v1/playground/posts/{id}/comments` | Publik / Auth | Daftar komentar pada suatu post (cek visibilitas) |
| `POST` | `/v1/playground/posts/{id}/comments` | Google User | Tambah komentar baru (cek visibilitas) |
| `PATCH` | `/v1/playground/comments/{id}` | Pemilik Komentar | Perbarui isi komentar |
| `DELETE` | `/v1/playground/comments/{id}` | Pemilik Komentar / Post | Hapus komentar |
| `GET` | `/v1/playground/admin/users` | Admin | Daftar user Google + statistik aktivitas |
| `PATCH` | `/v1/playground/admin/users/{id}` | Admin | Ubah status user (`active` / `banned`) |
| `GET` | `/v1/playground/admin/posts` | Admin | Daftar post lengkap + badge privasi + daftar user yang react & komentar |
| `DELETE` | `/v1/playground/admin/posts/{id}` | Admin | Moderasi hapus post |
| `DELETE` | `/v1/playground/admin/comments/{id}` | Admin | Moderasi hapus komentar |"#,
        },
    ]
}
