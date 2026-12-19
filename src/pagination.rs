use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct PageMeta {
    pub count: usize,
    pub limit: usize,
    pub has_more: bool,
    pub next_cursor: Option<String>,
}

impl PageMeta {
    pub fn new(count: usize, limit: i64, has_more: bool, next_cursor: Option<String>) -> Self {
        Self {
            count,
            limit: limit.max(1) as usize,
            has_more,
            next_cursor,
        }
    }
}

pub fn clamp_limit(raw: Option<i64>, default: i64, max: i64) -> i64 {
    raw.unwrap_or(default).clamp(1, max)
}

/// Cursor for rows ordered by a timestamp + id tie-breaker, encoded as `<micros>|<id>`.
pub fn encode_ts_cursor(ts_micros: i64, id: &str) -> String {
    format!("{ts_micros}|{id}")
}

pub fn decode_ts_cursor(raw: Option<&str>) -> Option<(i64, String)> {
    let raw = raw?.trim();
    let (ts, id) = raw.split_once('|')?;
    let ts_micros = ts.parse::<i64>().ok()?;
    if id.is_empty() {
        return None;
    }
    Some((ts_micros, id.to_string()))
}

pub fn encode_pair_cursor(a: i64, b: i64) -> String {
    format!("{a}:{b}")
}

pub fn decode_pair_cursor(raw: Option<&str>) -> Option<(i64, i64)> {
    let raw = raw?.trim();
    let (a, b) = raw.split_once(':')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

pub fn parse_i64_cursor(raw: Option<&str>) -> Option<i64> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<i64>().ok())
}

pub fn parse_i32_cursor(raw: Option<&str>) -> Option<i32> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<i32>().ok())
}
