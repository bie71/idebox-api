use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

use crate::constant::docs::SeedDoc;

pub struct DocRow {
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
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

fn map_row(row: sqlx::postgres::PgRow) -> DocRow {
    let created_at: DateTime<Utc> = row.try_get("created_at").unwrap_or_else(|_| Utc::now());
    let updated_at: DateTime<Utc> = row.try_get("updated_at").unwrap_or_else(|_| Utc::now());
    DocRow {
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
        created_at,
        updated_at,
    }
}

pub struct NewDoc<'a> {
    pub slug: &'a str,
    pub title: &'a str,
    pub category: &'a str,
    pub badge: &'a str,
    pub summary: &'a str,
    pub content_md: &'a str,
    pub sort_order: i32,
    pub published: bool,
    pub updated_by: &'a str,
    pub now: DateTime<Utc>,
}

pub async fn list_docs(
    pool: &PgPool,
    include_drafts: bool,
    cursor_sort: Option<i64>,
    cursor_id: Option<i64>,
    limit_plus_one: i64,
) -> Result<Vec<DocRow>, sqlx::Error> {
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
        .bind(limit_plus_one)
        .fetch_all(pool)
        .await?;

    Ok(rows.into_iter().map(map_row).collect())
}

pub async fn insert_doc(pool: &PgPool, doc: &NewDoc<'_>) -> Result<DocRow, sqlx::Error> {
    let row = sqlx::query(
        "INSERT INTO docs_sections (slug, title, category, badge, summary, content_md, sort_order, published, updated_by, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $10)
         RETURNING id, slug, title, category, badge, summary, content_md, sort_order, published, updated_by, created_at, updated_at",
    )
    .bind(doc.slug)
    .bind(doc.title)
    .bind(doc.category)
    .bind(doc.badge)
    .bind(doc.summary)
    .bind(doc.content_md)
    .bind(doc.sort_order)
    .bind(doc.published)
    .bind(doc.updated_by)
    .bind(doc.now)
    .fetch_one(pool)
    .await?;

    Ok(map_row(row))
}

pub async fn update_doc(
    pool: &PgPool,
    id: i32,
    doc: &NewDoc<'_>,
) -> Result<Option<DocRow>, sqlx::Error> {
    let row = sqlx::query(
        "UPDATE docs_sections
         SET slug = $1, title = $2, category = $3, badge = $4, summary = $5,
             content_md = $6, sort_order = $7, published = $8, updated_by = $9, updated_at = $10
         WHERE id = $11
         RETURNING id, slug, title, category, badge, summary, content_md, sort_order, published, updated_by, created_at, updated_at",
    )
    .bind(doc.slug)
    .bind(doc.title)
    .bind(doc.category)
    .bind(doc.badge)
    .bind(doc.summary)
    .bind(doc.content_md)
    .bind(doc.sort_order)
    .bind(doc.published)
    .bind(doc.updated_by)
    .bind(doc.now)
    .bind(id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(map_row))
}

pub async fn delete_doc(pool: &PgPool, id: i32) -> Result<u64, sqlx::Error> {
    let res = sqlx::query("DELETE FROM docs_sections WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(res.rows_affected())
}

pub async fn delete_all_docs(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM docs_sections")
        .execute(pool)
        .await
        .map(|_| ())
}

pub async fn list_all_docs(pool: &PgPool) -> Result<Vec<DocRow>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, slug, title, category, badge, summary, content_md, sort_order, published, updated_by, created_at, updated_at
         FROM docs_sections ORDER BY sort_order ASC, id ASC",
    )
    .fetch_all(pool)
    .await?;

    Ok(rows.into_iter().map(map_row).collect())
}

pub async fn insert_default_sections(
    pool: &PgPool,
    seeds: &[SeedDoc],
    actor: &str,
) -> Result<(), sqlx::Error> {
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
