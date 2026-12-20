/// Reads an environment variable and trims its value, returning `None` when
/// the variable is missing or blank.
pub(crate) fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Parses a comma-separated origin list from an environment variable and
/// merges it with the provided defaults (deduplicated, case-insensitive).
pub(crate) fn parse_origin_list(env_key: &str, defaults: &[&str]) -> Vec<String> {
    let mut items: Vec<String> = defaults.iter().map(|s| (*s).to_string()).collect();
    if let Some(extra) = non_empty_env(env_key) {
        for raw in extra.split(',') {
            let trimmed = raw.trim().trim_end_matches('/').to_string();
            if !trimmed.is_empty() && !items.iter().any(|x| x.eq_ignore_ascii_case(&trimmed)) {
                items.push(trimmed);
            }
        }
    }
    items
}
