use serde::{Deserialize, Serialize};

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
    pub meta: crate::helper::pagination::PageMeta,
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
    crate::constant::docs::DEFAULT_CATEGORY.to_string()
}

fn default_badge() -> String {
    crate::constant::docs::DEFAULT_BADGE.to_string()
}

fn default_published() -> bool {
    true
}
