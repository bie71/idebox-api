use serde::Serialize;
use std::time::Instant;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewsItem {
    pub id: String,
    pub title: String,
    pub link: String,
    pub summary: String,
    pub published_at: String,
    pub source_id: String,
    pub source: String,
    pub source_url: String,
    pub category: String,
    pub badge_color: String,
    pub image: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comments: Option<u64>,
}

#[derive(Clone, Serialize)]
pub struct SourceSummary {
    pub id: String,
    pub name: String,
    pub count: usize,
}

#[derive(Clone)]
pub struct NewsCacheEntry {
    pub fetched_at: Instant,
    pub updated_at: String,
    pub sources: Vec<SourceSummary>,
    pub items: Vec<NewsItem>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewsResponse {
    pub updated_at: String,
    pub cached: bool,
    pub categories: &'static [&'static str],
    pub sources: Vec<SourceSummary>,
    pub count: usize,
    pub items: Vec<NewsItem>,
}
