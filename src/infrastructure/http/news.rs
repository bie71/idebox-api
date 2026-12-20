use chrono::{DateTime, Utc};
use quick_xml::{events::Event, Reader};
use serde::Deserialize;
use tokio::task::JoinSet;

use crate::{
    constant::news::{
        DESCRIPTION_RAW_CAP, HN_ITEM_URL_PREFIX, HN_MAX_STORIES, HN_TOP_STORIES_URL,
        MAX_ITEMS_PER_SOURCE, NEWS_CLIENT_TIMEOUT, NEWS_USER_AGENT, RSS_ACCEPT_HEADER,
        RssSourceDef, SUMMARY_MAX_CHARS, TITLE_MAX_CHARS,
    },
    model::news::NewsItem,
};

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

pub fn build_news_client() -> Result<reqwest::Client, ()> {
    reqwest::Client::builder()
        .timeout(NEWS_CLIENT_TIMEOUT)
        .user_agent(NEWS_USER_AGENT)
        .build()
        .map_err(|_| ())
}

pub async fn fetch_rss_source(client: &reqwest::Client, src: RssSourceDef) -> Vec<NewsItem> {
    let Ok(resp) = client
        .get(src.url)
        .header("Accept", RSS_ACCEPT_HEADER)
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

pub async fn fetch_hacker_news_yc(client: &reqwest::Client) -> Vec<NewsItem> {
    let Ok(resp) = client.get(HN_TOP_STORIES_URL).send().await else {
        return Vec::new();
    };
    let Ok(ids) = resp.json::<Vec<u64>>().await else {
        return Vec::new();
    };

    let mut set = JoinSet::new();
    for id in ids.into_iter().take(HN_MAX_STORIES) {
        let c = client.clone();
        set.spawn(async move {
            let url = format!("{HN_ITEM_URL_PREFIX}{id}.json");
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
                    let clean_title = clean_html(&title, TITLE_MAX_CHARS);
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
                            summary: clean_html(&desc, SUMMARY_MAX_CHARS),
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
            if desc.len() < DESCRIPTION_RAW_CAP {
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
