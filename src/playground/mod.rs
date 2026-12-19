mod admin;
mod auth;
mod comments;
mod common;
mod friends;
mod media;
mod posts;
mod users;

pub use admin::*;
pub use auth::*;
pub use comments::*;
pub use common::*;
pub use friends::*;
pub use media::*;
pub use posts::*;
pub use users::*;

const SESSION_TTL_DAYS: i64 = 14;
const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
const MAX_TEXT_CHARS: usize = 2000;
const MAX_STYLED_TEXT_CHARS: usize = 220;
const MAX_COMMENT_CHARS: usize = 500;
const MAX_DAILY_UPLOADS_PER_USER: i64 = 20;

const ALLOWED_STYLE_PRESETS: &[&str] = &[
    "ocean",
    "sunset",
    "emerald",
    "violet",
    "midnight",
    "coral",
];

const ALLOWED_TEXT_STYLES: &[&str] = &["classic", "serif", "mono", "script", "neon"];
const ALLOWED_TEXT_ALIGNS: &[&str] = &["center", "left"];
const ALLOWED_VISIBILITIES: &[&str] = &["public", "friends", "private"];

const ALLOWED_REACTIONS: &[&str] = &["like", "love", "haha", "wow", "fire"];

#[cfg(test)]
mod tests {
    use super::*;
    use super::common::*;
    use super::users::*;
    use std::collections::HashSet;

    #[test]
    fn rejects_null_bytes_and_excess_length() {
        assert!(sanitize_plain_text("hello\0world", 100, false).is_err());
        assert!(sanitize_plain_text("   \n\t  ", 100, false).is_err());
        assert!(sanitize_plain_text("abcdef", 5, false).is_err());
        let cleaned = sanitize_plain_text("Halo\r\n\r\n\r\n\r\nDunia\x07!", 100, false).unwrap();
        assert_eq!(cleaned, "Halo\n\nDunia!");
    }

    #[test]
    fn validates_magic_bytes_strictly() {
        assert_eq!(detect_image_magic_mime(&[0xFF, 0xD8, 0xFF, 0xE0]), Some(("image/jpeg", "jpg")));
        assert_eq!(
            detect_image_magic_mime(b"\x89PNG\r\n\x1a\nxxxx"),
            Some(("image/png", "png"))
        );
        assert_eq!(detect_image_magic_mime(b"GIF89a..."), Some(("image/gif", "gif")));
        assert_eq!(detect_image_magic_mime(b"RIFF1234WEBP"), Some(("image/webp", "webp")));
        assert_eq!(detect_image_magic_mime(b"<svg><script>alert(1)</script></svg>"), None);
    }

    #[test]
    fn sanitizes_avatar_urls() {
        assert_eq!(
            sanitize_avatar_url("https://lh3.googleusercontent.com/a/abc"),
            "https://lh3.googleusercontent.com/a/abc"
        );
        assert_eq!(sanitize_avatar_url("javascript:alert(1)"), "");
        assert_eq!(sanitize_avatar_url("http://insecure.example.com/a.png"), "");
    }

    #[test]
    fn normalizes_visibility_and_typography_allowlists() {
        assert_eq!(normalize_visibility(""), Some("public"));
        assert_eq!(normalize_visibility(" FRIENDS "), Some("friends"));
        assert_eq!(normalize_visibility("private"), Some("private"));
        assert_eq!(normalize_visibility("unlisted"), None);

        assert_eq!(normalize_email_visibility(" PUBLIC "), Some("public"));
        assert_eq!(normalize_email_visibility("friends"), Some("friends"));
        assert_eq!(normalize_email_visibility(""), None);
        assert_eq!(normalize_email_visibility("unlisted"), None);

        let author_is_viewer_friend: HashSet<i32> = [5].into_iter().collect();
        let not_friend = HashSet::new();
        assert!(can_view_email(5, "public", None, &not_friend));
        assert!(can_view_email(5, "private", Some(5), &not_friend));
        assert!(!can_view_email(5, "private", Some(9), &not_friend));
        assert!(!can_view_email(5, "private", None, &not_friend));
        assert!(can_view_email(5, "friends", Some(5), &not_friend));
        assert!(can_view_email(5, "friends", Some(7), &author_is_viewer_friend));
        assert!(!can_view_email(5, "friends", Some(9), &not_friend));
        assert!(!can_view_email(5, "friends", None, &author_is_viewer_friend));
        assert!(!can_view_email(5, "unlisted", Some(5), &author_is_viewer_friend));

        assert_eq!(normalize_text_style(""), Some("classic"));
        assert_eq!(normalize_text_style("script"), Some("script"));
        assert_eq!(normalize_text_style("neon"), Some("neon"));
        assert_eq!(normalize_text_style("<script>"), None);

        assert_eq!(normalize_text_align(""), Some("center"));
        assert_eq!(normalize_text_align("left"), Some("left"));
        assert_eq!(normalize_text_align("justify"), None);

        assert_eq!(
            build_playground_media_url("https://api.idebox.my.id", "abc123", "public").as_deref(),
            Some("https://api.idebox.my.id/v1/media/abc123")
        );
        assert_eq!(
            build_playground_media_url("https://api.idebox.my.id", "abc123", "friends").as_deref(),
            Some("https://api.idebox.my.id/v1/media/abc123")
        );
        assert_eq!(
            build_playground_media_url("https://api.idebox.my.id", "abc123", "private").as_deref(),
            Some("https://api.idebox.my.id/v1/playground/media/abc123")
        );

        assert_eq!(
            normalize_display_name("  Bie   Developer \n ").unwrap(),
            "Bie Developer"
        );
        assert!(normalize_display_name("   ").is_err());
        assert!(normalize_display_name(&"a".repeat(81)).is_err());
    }
}
