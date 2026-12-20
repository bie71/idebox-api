use std::time::Duration;

pub const CACHE_TTL: Duration = Duration::from_secs(15 * 60);
pub const MAX_ITEMS_PER_SOURCE: usize = 15;
pub const NEWS_CLIENT_TIMEOUT: Duration = Duration::from_secs(10);
pub const NEWS_USER_AGENT: &str = "Bie77-Idebox-NewsAPI/1.0 (+https://www.idebox.my.id)";
pub const RSS_ACCEPT_HEADER: &str =
    "application/rss+xml, application/atom+xml, application/xml, text/xml";
pub const HN_TOP_STORIES_URL: &str = "https://hacker-news.firebaseio.com/v0/topstories.json";
pub const HN_ITEM_URL_PREFIX: &str = "https://hacker-news.firebaseio.com/v0/item/";
pub const HN_MAX_STORIES: usize = 18;
pub const TITLE_MAX_CHARS: usize = 200;
pub const SUMMARY_MAX_CHARS: usize = 220;
pub const DESCRIPTION_RAW_CAP: usize = 4000;

#[derive(Clone, Copy)]
pub struct RssSourceDef {
    pub id: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    pub site_url: &'static str,
    pub category: &'static str,
    pub badge_color: &'static str,
}

pub const RSS_SOURCES: &[RssSourceDef] = &[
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

pub const CATEGORIES: &[&str] = &[
    "Semua",
    "Cybersecurity",
    "AI & Innovation",
    "Tech & Industry",
    "Developer",
];
