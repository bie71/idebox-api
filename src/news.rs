use axum::{extract::State, http::StatusCode, Json};
use chrono::Utc;
use quick_xml::{events::Event, Reader};
use serde::Serialize;
use std::time::{Duration, Instant};

use crate::AppState;

const CACHE_TTL: Duration = Duration::from_secs(15 * 60);

const FEEDS: &[(&str, &str)] = &[
    ("Hacker News", "https://hnrss.org/frontpage?count=12"),
    ("Lobsters", "https://lobste.rs/rss"),
    ("The Hacker News", "https://feeds.feedburner.com/TheHackersNews"),
];

#[derive(Clone, Serialize)]
pub struct NewsItem {
    pub source: String,
    pub title: String,
    pub link: String,
    pub published_at: String,
}

#[derive(Clone)]
pub struct NewsCacheEntry {
    pub fetched_at: Instant,
    pub updated_at: String,
    pub items: Vec<NewsItem>,
}

#[derive(Serialize)]
pub struct NewsResponse {
    pub updated_at: String,
    pub cached: bool,
    pub count: usize,
    pub items: Vec<NewsItem>,
}

pub async fn get_news(State(state): State<AppState>) -> Result<Json<NewsResponse>, StatusCode> {
    {
        let guard = state.news_cache.read().await;
        if let Some(entry) = guard.as_ref() {
            if entry.fetched_at.elapsed() < CACHE_TTL {
                return Ok(Json(NewsResponse {
                    updated_at: entry.updated_at.clone(),
                    cached: true,
                    count: entry.items.len(),
                    items: entry.items.clone(),
                }));
            }
        }
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent("idebox-api-news/0.1")
        .build()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let mut all_items = Vec::new();
    for (source, url) in FEEDS {
        if let Ok(resp) = client.get(*url).send().await {
            if let Ok(xml) = resp.text().await {
                all_items.extend(parse_rss(source, &xml, 10));
            }
        }
    }

    let updated_at = Utc::now().to_rfc3339();
    {
        let mut guard = state.news_cache.write().await;
        *guard = Some(NewsCacheEntry {
            fetched_at: Instant::now(),
            updated_at: updated_at.clone(),
            items: all_items.clone(),
        });
    }

    Ok(Json(NewsResponse {
        updated_at,
        cached: false,
        count: all_items.len(),
        items: all_items,
    }))
}

fn parse_rss(source: &str, xml: &str, limit: usize) -> Vec<NewsItem> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut items = Vec::new();
    let mut in_item = false;
    let mut current_tag = String::new();
    let mut title = String::new();
    let mut link = String::new();
    let mut pub_date = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_lowercase();
                if name == "item" || name == "entry" {
                    in_item = true;
                    title.clear();
                    link.clear();
                    pub_date.clear();
                } else if in_item {
                    current_tag = name;
                }
            }
            Ok(Event::Text(e)) if in_item => {
                if let Ok(txt) = e.unescape() {
                    match current_tag.as_str() {
                        "title" => title.push_str(&txt),
                        "link" => link.push_str(&txt),
                        "pubdate" | "published" | "updated" => pub_date.push_str(&txt),
                        _ => {}
                    }
                }
            }
            Ok(Event::CData(e)) if in_item => {
                let txt = String::from_utf8_lossy(e.as_ref());
                match current_tag.as_str() {
                    "title" => title.push_str(&txt),
                    "link" => link.push_str(&txt),
                    "pubdate" | "published" | "updated" => pub_date.push_str(&txt),
                    _ => {}
                }
            }
            Ok(Event::End(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_lowercase();
                if (name == "item" || name == "entry") && in_item {
                    in_item = false;
                    if !title.is_empty() && !link.is_empty() {
                        items.push(NewsItem {
                            source: source.to_string(),
                            title: title.trim().to_string(),
                            link: link.trim().to_string(),
                            published_at: pub_date.trim().to_string(),
                        });
                        if items.len() >= limit {
                            break;
                        }
                    }
                }
                current_tag.clear();
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    items
}
