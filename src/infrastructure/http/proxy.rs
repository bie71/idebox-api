use reqwest::header::{HeaderName, HeaderValue};
use std::{collections::HashMap, net::SocketAddr};

use crate::constant::proxy::{
    BLOCKED_REQ_HEADERS, DEFAULT_USER_AGENT, MAX_REQUEST_BODY_BYTES, REQUEST_TIMEOUT,
};

pub fn parse_method(raw: &str) -> Result<reqwest::Method, String> {
    match raw.trim().to_uppercase().as_str() {
        "GET" => Ok(reqwest::Method::GET),
        "POST" => Ok(reqwest::Method::POST),
        "PUT" => Ok(reqwest::Method::PUT),
        "PATCH" => Ok(reqwest::Method::PATCH),
        "DELETE" => Ok(reqwest::Method::DELETE),
        "HEAD" => Ok(reqwest::Method::HEAD),
        "OPTIONS" => Ok(reqwest::Method::OPTIONS),
        other => Err(format!("Unsupported HTTP method: {other}")),
    }
}

pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }

    let cleaned: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();

    if cleaned.is_empty() {
        return Ok(Vec::new());
    }
    if cleaned.len() % 4 != 0 {
        return Err("Invalid base64 length".to_string());
    }

    let estimated = (cleaned.len() / 4) * 3;
    if estimated > MAX_REQUEST_BODY_BYTES + 3 {
        return Err(format!(
            "Request body too large (max {} MB)",
            MAX_REQUEST_BODY_BYTES / (1024 * 1024)
        ));
    }

    let mut out = Vec::with_capacity(estimated);
    for (chunk_idx, chunk) in cleaned.chunks_exact(4).enumerate() {
        let is_last = (chunk_idx + 1) * 4 == cleaned.len();
        let a = val(chunk[0]).ok_or_else(|| "Invalid base64 character".to_string())?;
        let b = val(chunk[1]).ok_or_else(|| "Invalid base64 character".to_string())?;

        if chunk[2] == b'=' {
            if !is_last || chunk[3] != b'=' {
                return Err("Invalid base64 padding".to_string());
            }
            out.push((a << 2) | (b >> 4));
        } else if chunk[3] == b'=' {
            if !is_last {
                return Err("Invalid base64 padding".to_string());
            }
            let c = val(chunk[2]).ok_or_else(|| "Invalid base64 character".to_string())?;
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        } else {
            let c = val(chunk[2]).ok_or_else(|| "Invalid base64 character".to_string())?;
            let d = val(chunk[3]).ok_or_else(|| "Invalid base64 character".to_string())?;
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
            out.push((c << 6) | d);
        }
    }

    if out.len() > MAX_REQUEST_BODY_BYTES {
        return Err(format!(
            "Request body too large (max {} MB)",
            MAX_REQUEST_BODY_BYTES / (1024 * 1024)
        ));
    }

    Ok(out)
}

pub fn sanitize_headers(
    headers: &HashMap<String, String>,
) -> Result<(Vec<(HeaderName, HeaderValue)>, bool), String> {
    let mut custom_headers: Vec<(HeaderName, HeaderValue)> = Vec::new();
    let mut has_user_agent = false;
    for (k, v) in headers {
        let key_trimmed = k.trim();
        if key_trimmed.is_empty() {
            continue;
        }
        let lower = key_trimmed.to_ascii_lowercase();
        if BLOCKED_REQ_HEADERS.contains(&lower.as_str()) {
            continue;
        }
        if lower == "user-agent" {
            has_user_agent = true;
        }
        let name = HeaderName::from_bytes(key_trimmed.as_bytes())
            .map_err(|e| format!("Invalid header name '{key_trimmed}': {e}"))?;
        let val = HeaderValue::from_str(v.trim())
            .map_err(|e| format!("Invalid header value for '{key_trimmed}': {e}"))?;
        custom_headers.push((name, val));
    }
    Ok((custom_headers, has_user_agent))
}

pub fn build_client(
    host: &str,
    pinned_addr: SocketAddr,
    has_user_agent: bool,
) -> Result<reqwest::Client, String> {
    let mut client_builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(REQUEST_TIMEOUT)
        .resolve(host, pinned_addr);

    if !has_user_agent {
        client_builder = client_builder.user_agent(DEFAULT_USER_AGENT);
    }

    client_builder
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))
}

pub async fn send_upstream(
    client: &reqwest::Client,
    method: &reqwest::Method,
    url: &str,
    custom_headers: &[(HeaderName, HeaderValue)],
    same_origin: bool,
    body: Option<&[u8]>,
) -> Result<reqwest::Response, String> {
    let mut req_builder = client.request(method.clone(), url);

    for (name, val) in custom_headers {
        // Strip sensitive auth/cookie headers if redirected cross-origin
        if !same_origin {
            let n = name.as_str();
            if n.eq_ignore_ascii_case("authorization")
                || n.eq_ignore_ascii_case("cookie")
                || n.eq_ignore_ascii_case("x-api-key")
            {
                continue;
            }
        }
        req_builder = req_builder.header(name, val);
    }

    if method.as_str() != "GET" && method.as_str() != "HEAD" {
        if let Some(b) = body {
            if !b.is_empty() {
                req_builder = req_builder.body(b.to_vec());
            }
        }
    }

    req_builder
        .send()
        .await
        .map_err(|e| format!("Upstream request failed: {e}"))
}

pub async fn read_body_capped(
    mut resp: reqwest::Response,
) -> Result<(Vec<u8>, bool), String> {
    let mut buf: Vec<u8> = Vec::new();
    let mut truncated = false;
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Failed reading response body: {e}"))?
    {
        if buf.len() + chunk.len() > crate::constant::proxy::MAX_RESPONSE_BYTES {
            let remaining =
                crate::constant::proxy::MAX_RESPONSE_BYTES.saturating_sub(buf.len());
            buf.extend_from_slice(&chunk[..remaining]);
            truncated = true;
            break;
        }
        buf.extend_from_slice(&chunk);
    }
    Ok((buf, truncated))
}

#[cfg(test)]
mod tests {
    use super::decode_base64;

    #[test]
    fn decodes_standard_and_binary_base64() {
        assert_eq!(decode_base64("").unwrap(), b"");
        assert_eq!(decode_base64("SGVsbG8=").unwrap(), b"Hello");
        assert_eq!(decode_base64("SGVsbG8gV29ybGQh").unwrap(), b"Hello World!");
        assert_eq!(decode_base64("AAEC/f7/").unwrap(), vec![0, 1, 2, 253, 254, 255]);
        assert!(decode_base64("not!valid").is_err());
        assert!(decode_base64("abc").is_err());
    }
}
