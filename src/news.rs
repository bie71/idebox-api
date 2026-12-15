use axum::{extract::State, http::StatusCode, Json};
use chrono::{DateTime, Utc};
use quick_xml::{events::Event, Reader};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use tokio::task::JoinSet;

use crate::AppState;

const CACHE_TTL: Duration = Duration::from_secs(15 * 60);
const MAX_ITEMS_PER_SOURCE: usize = 15;

#[derive(Clone, Copy)]
struct RssSourceDef {
    id: &'static str,
    name: &'static str,
    url: &'static str,
    site_url: &'static str,
    category: &'static str,
    badge_color: &'static str,
}

const RSS_SOURCES: &[RssSourceDef] = &[
    RssSourceDef {
        id: "the-hacker-news",
        name: "The Hacker News",
        url: "https://feeds.feedburner.com/TheHackersNews",
        site_url: "https://thehackernews.com",
        category: "Cybersecurity",
        badge_color: "amber",
    },
    RssSourceDef {
        id: "bleeping-computer",
        name: "BleepingComputer",
        url: "https://www.bleepingcomputer.com/feed/",
        site_url: "https://www.bleepingcomputer.com",
        category: "Cybersecurity",
        badge_color: "amber",
    },
    RssSourceDef {
        id: "ars-technica",
        name: "Ars Technica",
        url: "https://feeds.arstechnica.com/arstechnica/technology-lab",
        site_url: "https://arstechnica.com",
        category: "Tech & Industry",
        badge_color: "cyan",
    },
    RssSourceDef {
        id: "techcrunch",
        name: "TechCrunch",
        url: "https://techcrunch.com/feed/",
        site_url: "https://techcrunch.com",
        category: "Tech & Industry",
        badge_color: "emerald",
    },
    RssSourceDef {
        id: "mit-tech-review",
        name: "MIT Technology Review",
        url: "https://www.technologyreview.com/feed/",
        site_url: "https://www.technologyreview.com",
        category: "AI & Innovation",
        badge_color: "purple",
    },
    RssSourceDef {
        id: "the-verge",
        name: "The Verge",
        url: "https://www.theverge.com/rss/index.xml",
        site_url: "https://www.theverge.com",
        category: "AI & Innovation",
        badge_color: "purple",
    },
];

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

#[derive(Deserialize)]
struct HnStory {
    id: u64,
    title: Option<String>,
    url: Option<String>,
    time: Option<i64>,
    score: Option<u64>,
    by: Option<String>,
    descendants: Option<u64>,
    deleted: Option<bool>,
}

const CATEGORIES: &[&str] = &[
    "Semua",
    "Cybersecurity",
    "AI & Innovation",
    "Tech & Industry",
    "Developer",
];

pub async fn get_news(State(state): State<AppState>) -> Result<Json<NewsResponse>, StatusCode> {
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

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("Bie77-Idebox-NewsAPI/1.0 (+https://www.idebox.my.id)")
        .build()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let mut set = JoinSet::new();

    for src in RSS_SOURCES.iter().copied() {
        let c = client.clone();
        set.spawn(async move {
            let items = fetch_rss_source(&c, src).await;
            (src.id.to_string(), src.name.to_string(), items)
        });
    }

    {
        let c = client.clone();
        set.spawn(async move {
            let items = fetch_hacker_news_yc(&c).await;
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
        *guard = Some(NewsCacheEntry {
            fetched_at: Instant::now(),
            updated_at: updated_at.clone(),
            sources: sources.clone(),
            items: all_items.clone(),
        });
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

async fn fetch_rss_source(client: &reqwest::Client, src: RssSourceDef) -> Vec<NewsItem> {
    let Ok(resp) = client
        .get(src.url)
        .header(
            "Accept",
            "application/rss+xml, application/atom+xml, application/xml, text/xml",
        )
        .send()
        .await
    else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(xml) = resp.text().await else {
        return Vec::new();
    };
    parse_rss(src, &xml, MAX_ITEMS_PER_SOURCE)
}

async fn fetch_hacker_news_yc(client: &reqwest::Client) -> Vec<NewsItem> {
    let Ok(resp) = client
        .get("https://hacker-news.firebaseio.com/v0/topstories.json")
        .send()
        .await
    else {
        return Vec::new();
    };
    let Ok(ids) = resp.json::<Vec<u64>>().await else {
        return Vec::new();
    };

    let mut set = JoinSet::new();
    for id in ids.into_iter().take(18) {
        let c = client.clone();
        set.spawn(async move {
            let url = format!("https://hacker-news.firebaseio.com/v0/item/{id}.json");
            let r = c.get(url).send().await.ok()?;
            r.json::<HnStory>().await.ok()
        });
    }

    let mut items = Vec::new();
    while let Some(res) = set.join_next().await {
        if let Ok(Some(story)) = res {
            if story.deleted.unwrap_or(false) {
                continue;
            }
            let Some(title) = story.title.filter(|t| !t.trim().is_empty()) else {
                continue;
            };
            let discuss_url = format!("https://news.ycombinator.com/item?id={}", story.id);
            let link = story
                .url
                .filter(|u| !u.trim().is_empty())
                .unwrap_or_else(|| discuss_url.clone());
            let published_at = story
                .time
                .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0))
                .unwrap_or_else(Utc::now)
                .to_rfc3339();
            let score = story.score.unwrap_or(0);
            let comments = story.descendants.unwrap_or(0);
            let author = story.by.unwrap_or_else(|| "anon".to_string());
            let summary = format!(
                "{score} poin • {comments} komentar • dibagikan oleh {author} di Hacker News."
            );

            items.push(NewsItem {
                id: format!("hn-{}", story.id),
                title: title.trim().to_string(),
                link,
                summary,
                published_at,
                source_id: "hacker-news-yc".to_string(),
                source: "Hacker News (YC)".to_string(),
                source_url: discuss_url,
                category: "Developer".to_string(),
                badge_color: "cyan".to_string(),
                image: None,
                comments: Some(comments),
            });
            if items.len() >= MAX_ITEMS_PER_SOURCE {
                break;
            }
        }
    }
    items
}

fn parse_rss(src: RssSourceDef, xml: &str, limit: usize) -> Vec<NewsItem> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut items = Vec::new();
    let mut in_item = false;
    let mut current_tag = String::new();
    let mut title = String::new();
    let mut link = String::new();
    let mut desc = String::new();
    let mut pub_date = String::new();
    let mut image: Option<String> = None;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_lowercase();
                if name == "item" || name == "entry" {
                    in_item = true;
                    title.clear();
                    link.clear();
                    desc.clear();
                    pub_date.clear();
                    image = None;
                } else if in_item {
                    if name == "link" && link.is_empty() {
                        if let Some(href) = attr_val(&e, b"href") {
                            link = href;
                        }
                    } else if (name == "enclosure"
                        || name == "media:content"
                        || name == "media:thumbnail")
                        && image.is_none()
                    {
                        if let Some(u) = attr_val(&e, b"url") {
                            if u.starts_with("http://") || u.starts_with("https://") {
                                image = Some(u);
                            }
                        }
                    }
                    current_tag = name;
                }
            }
            Ok(Event::Empty(e)) if in_item => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_lowercase();
                if name == "link" && link.is_empty() {
                    if let Some(href) = attr_val(&e, b"href") {
                        link = href;
                    }
                } else if (name == "enclosure"
                    || name == "media:content"
                    || name == "media:thumbnail")
                    && image.is_none()
                {
                    if let Some(u) = attr_val(&e, b"url") {
                        if u.starts_with("http://") || u.starts_with("https://") {
                            image = Some(u);
                        }
                    }
                }
            }
            Ok(Event::Text(e)) if in_item => {
                if let Ok(txt) = e.unescape() {
                    push_field(&current_tag, &txt, &mut title, &mut link, &mut desc, &mut pub_date);
                }
            }
            Ok(Event::CData(e)) if in_item => {
                let txt = String::from_utf8_lossy(e.as_ref());
                push_field(&current_tag, &txt, &mut title, &mut link, &mut desc, &mut pub_date);
            }
            Ok(Event::End(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_lowercase();
                if (name == "item" || name == "entry") && in_item {
                    in_item = false;
                    let clean_title = clean_html(&title, 200);
                    let clean_link = link.trim().to_string();
                    if !clean_title.is_empty() && !clean_link.is_empty() {
                        if image.is_none() {
                            image = extract_first_img_src(&desc);
                        }
                        let idx = items.len();
                        items.push(NewsItem {
                            id: format!("{}-{}", src.id, idx),
                            title: clean_title,
                            link: clean_link,
                            summary: clean_html(&desc, 220),
                            published_at: normalize_date(&pub_date),
                            source_id: src.id.to_string(),
                            source: src.name.to_string(),
                            source_url: src.site_url.to_string(),
                            category: src.category.to_string(),
                            badge_color: src.badge_color.to_string(),
                            image: image.take(),
                            comments: None,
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

fn attr_val(e: &quick_xml::events::BytesStart<'_>, key: &[u8]) -> Option<String> {
    for attr in e.attributes().flatten() {
        if attr.key.as_ref() == key {
            if let Ok(v) = attr.unescape_value() {
                return Some(v.to_string());
            }
        }
    }
    None
}

fn push_field(
    tag: &str,
    txt: &str,
    title: &mut String,
    link: &mut String,
    desc: &mut String,
    pub_date: &mut String,
) {
    match tag {
        "title" => title.push_str(txt),
        "link" if link.is_empty() => link.push_str(txt),
        "description" | "summary" | "content" | "content:encoded" => {
            if desc.len() < 4000 {
                desc.push_str(txt);
            }
        }
        "pubdate" | "published" | "updated" | "dc:date" => {
            if pub_date.is_empty() {
                pub_date.push_str(txt);
            }
        }
        _ => {}
    }
}

fn normalize_date(raw: &str) -> String {
    let s = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc2822(s) {
        return dt.with_timezone(&Utc).to_rfc3339();
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return dt.with_timezone(&Utc).to_rfc3339();
    }
    Utc::now().to_rfc3339()
}

fn extract_first_img_src(html: &str) -> Option<String> {
    let lower = html.to_lowercase();
    let img_pos = lower.find("<img")?;
    let rest = &html[img_pos..];
    let lower_rest = &lower[img_pos..];
    let src_pos = lower_rest.find("src=")?;
    let after = rest[src_pos + 4..].trim_start();
    let quote = after.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let inner = &after[1..];
    let end = inner.find(quote)?;
    let url = inner[..end].trim();
    if url.starts_with("https://") || url.starts_with("http://") {
        Some(url.to_string())
    } else {
        None
    }
}

fn clean_html(raw: &str, max_len: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_len + 32));
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    let decoded = out
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ");
    let collapsed = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_len {
        collapsed
    } else {
        let mut s: String = collapsed.chars().take(max_len).collect();
        if let Some(pos) = s.rfind(' ') {
            s.truncate(pos);
        }
        s.push('…');
        s
    }
}
