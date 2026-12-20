use axum::{http::StatusCode, Json};
use chrono::Utc;
use std::time::Instant;
use tokio::task::JoinSet;

use crate::{
    constant::news::{CACHE_TTL, CATEGORIES, RSS_SOURCES},
    infrastructure::http::news as news_http,
    model::news::{NewsCacheEntry, NewsResponse, SourceSummary},
    AppState,
};

pub async fn get_news(state: &AppState) -> Result<Json<NewsResponse>, StatusCode> {
    {
        let guard = state.news_cache.read().await;
        if let Some(entry) = guard.as_ref() {
            if entry.fetched_at.elapsed() < CACHE_TTL {
                return Ok(Json(NewsResponse {
                    updated_at: entry.updated_at.clone(),
                    cached: true,
                    categories: CATEGORIES,
                    sources: entry.sources.clone(),
                    count: entry.items.len(),
                    items: entry.items.clone(),
                }));
            }
        }
    }

    let client = news_http::build_news_client().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let mut set = JoinSet::new();

    for src in RSS_SOURCES.iter().copied() {
        let c = client.clone();
        set.spawn(async move {
            let items = news_http::fetch_rss_source(&c, src).await;
            (src.id.to_string(), src.name.to_string(), items)
        });
    }

    {
        let c = client.clone();
        set.spawn(async move {
            let items = news_http::fetch_hacker_news_yc(&c).await;
            (
                "hacker-news-yc".to_string(),
                "Hacker News (YC)".to_string(),
                items,
            )
        });
    }

    let mut all_items = Vec::new();
    let mut sources = Vec::new();

    while let Some(res) = set.join_next().await {
        if let Ok((id, name, items)) = res {
            sources.push(SourceSummary {
                id,
                name,
                count: items.len(),
            });
            all_items.extend(items);
        }
    }

    sources.sort_by(|a, b| a.name.cmp(&b.name));
    all_items.sort_by(|a, b| b.published_at.cmp(&a.published_at));

    let updated_at = Utc::now().to_rfc3339();
    {
        let mut guard = state.news_cache.write().await;
        let new_entry = NewsCacheEntry {
            fetched_at: Instant::now(),
            updated_at: updated_at.clone(),
            sources: sources.clone(),
            items: all_items.clone(),
        };
        *guard = Some(new_entry);
    }

    Ok(Json(NewsResponse {
        updated_at,
        cached: false,
        categories: CATEGORIES,
        sources,
        count: all_items.len(),
        items: all_items,
    }))
}
