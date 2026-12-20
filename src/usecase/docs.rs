use axum::{
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::Utc;
use sqlx::PgPool;

use crate::{
    constant::docs::{
        default_seed_docs, DEFAULT_BADGE, DEFAULT_CATEGORY, LIST_DOCS_DEFAULT_LIMIT,
        LIST_DOCS_MAX_LIMIT,
    },
    helper::{
        client_ip,
        pagination::{clamp_limit, decode_pair_cursor, encode_pair_cursor, PageMeta},
    },
    model::{
        docs::{
            DocSection, DocSectionPayload, ListDocsQuery, ListDocsResponse,
        },
        error::{api_err, ApiError},
    },
    repository::docs::{self as docs_repo, DocRow, NewDoc},
    service::audit::record_log,
    usecase::auth::verify_admin_request,
    AppState,
};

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

fn map_row(row: DocRow) -> DocSection {
    DocSection {
        id: row.id,
        slug: row.slug,
        title: row.title,
        category: row.category,
        badge: row.badge,
        summary: row.summary,
        content_md: row.content_md,
        sort_order: row.sort_order,
        published: row.published,
        updated_by: row.updated_by,
        created_at: row.created_at.to_rfc3339(),
        updated_at: row.updated_at.to_rfc3339(),
    }
}

pub async fn list_docs(
    state: &AppState,
    headers: &HeaderMap,
    query: ListDocsQuery,
) -> Result<Json<ListDocsResponse>, StatusCode> {
    let include_drafts = if query.all.unwrap_or(false) {
        verify_admin_request(state, headers).await.is_some()
    } else {
        false
    };
    let limit = clamp_limit(
        query.limit,
        LIST_DOCS_DEFAULT_LIMIT,
        LIST_DOCS_MAX_LIMIT,
    );
    let cursor = decode_pair_cursor(query.cursor.as_deref());
    let cursor_sort = cursor.as_ref().map(|(sort, _)| *sort);
    let cursor_id = cursor.as_ref().map(|(_, id)| *id);

    let rows = docs_repo::list_docs(
        &state.db,
        include_drafts,
        cursor_sort,
        cursor_id,
        limit + 1,
    )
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
            .map(|d| encode_pair_cursor(d.sort_order as i64, d.id as i64))
    } else {
        None
    };
    let meta = PageMeta::new(items.len(), limit, has_more, next_cursor);
    Ok(Json(ListDocsResponse { meta, items }))
}

pub async fn create_doc(
    state: &AppState,
    headers: &HeaderMap,
    payload: DocSectionPayload,
) -> Result<(StatusCode, Json<DocSection>), (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = verify_admin_request(state, headers).await else {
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
    let category_value = if category.is_empty() {
        DEFAULT_CATEGORY
    } else {
        category.as_str()
    };
    let badge_value = if badge.is_empty() {
        DEFAULT_BADGE
    } else {
        badge.as_str()
    };
    let new_doc = NewDoc {
        slug: &slug,
        title: &title,
        category: category_value,
        badge: badge_value,
        summary: &summary,
        content_md: &content_md,
        sort_order: payload.sort_order,
        published: payload.published,
        updated_by: &admin_user,
        now,
    };
    let row = docs_repo::insert_doc(&state.db, &new_doc)
        .await
        .map_err(|e| {
            if e.to_string().contains("duplicate key") {
                api_err(StatusCode::CONFLICT, "Slug sudah digunakan section lain.")
            } else {
                tracing::error!("failed to create doc section: {e}");
                api_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Gagal membuat section dokumentasi.",
                )
            }
        })?;

    let ip = client_ip(headers);
    record_log(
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
    state: &AppState,
    headers: &HeaderMap,
    id: i32,
    payload: DocSectionPayload,
) -> Result<Json<DocSection>, (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = verify_admin_request(state, headers).await else {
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
    let category_value = if category.is_empty() {
        DEFAULT_CATEGORY
    } else {
        category.as_str()
    };
    let badge_value = if badge.is_empty() {
        DEFAULT_BADGE
    } else {
        badge.as_str()
    };
    let new_doc = NewDoc {
        slug: &slug,
        title: &title,
        category: category_value,
        badge: badge_value,
        summary: &summary,
        content_md: &content_md,
        sort_order: payload.sort_order,
        published: payload.published,
        updated_by: &admin_user,
        now,
    };
    let row = docs_repo::update_doc(&state.db, id, &new_doc)
        .await
        .map_err(|e| {
            if e.to_string().contains("duplicate key") {
                api_err(StatusCode::CONFLICT, "Slug sudah digunakan section lain.")
            } else {
                tracing::error!("failed to update doc section: {e}");
                api_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Gagal memperbarui section dokumentasi.",
                )
            }
        })?;

    let Some(row) = row else {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            "Section dokumentasi tidak ditemukan.",
        ));
    };

    let ip = client_ip(headers);
    record_log(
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
    state: &AppState,
    headers: &HeaderMap,
    id: i32,
) -> Result<StatusCode, (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = verify_admin_request(state, headers).await else {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    let rows_affected = docs_repo::delete_doc(&state.db, id)
        .await
        .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal menghapus section."))?;

    if rows_affected == 0 {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            "Section dokumentasi tidak ditemukan.",
        ));
    }

    let ip = client_ip(headers);
    record_log(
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
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Json<ListDocsResponse>, (StatusCode, Json<ApiError>)> {
    let Some(admin_user) = verify_admin_request(state, headers).await else {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Unauthorized"));
    };

    docs_repo::delete_all_docs(&state.db)
        .await
        .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal mereset tabel docs."))?;

    let seeds = default_seed_docs();
    docs_repo::insert_default_sections(&state.db, &seeds, &admin_user)
        .await
        .map_err(|_| {
            api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Gagal mengisi ulang default docs.",
            )
        })?;

    let ip = client_ip(headers);
    record_log(
        &state.db,
        "docs.reset",
        &admin_user,
        &ip,
        "Reset seluruh dokumentasi ke konten default",
    )
    .await;

    let rows = docs_repo::list_all_docs(&state.db)
        .await
        .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "Gagal memuat ulang docs."))?;

    let items: Vec<DocSection> = rows.into_iter().map(map_row).collect();
    let count = items.len();
    let meta = PageMeta::new(count, count as i64, false, None);
    Ok(Json(ListDocsResponse { meta, items }))
}

/// Seeds initial documentation sections into PostgreSQL (using ON CONFLICT DO NOTHING
/// so existing/custom sections are never overwritten, while newly added default sections are inserted).
pub async fn seed_default_docs_if_empty(pool: &PgPool) {
    let seeds = default_seed_docs();
    if let Err(e) = docs_repo::insert_default_sections(pool, &seeds, "system").await {
        tracing::error!("failed to seed default docs_sections: {e}");
    } else {
        tracing::info!("ensured default documentation sections in PostgreSQL");
    }
}
