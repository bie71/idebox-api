use serde::{Deserialize, Serialize};

use crate::model::playground::common::PublicAuthor;

#[derive(Deserialize)]
pub struct ListPostsQuery {
    pub cursor: Option<i32>,
    pub limit: Option<i64>,
    pub user_id: Option<i32>,
    pub filter: Option<String>,
}

#[derive(Deserialize)]
pub struct CreatePostRequest {
    pub post_type: String,
    #[serde(default)]
    pub content_text: String,
    #[serde(default)]
    pub style_preset: String,
    #[serde(default)]
    pub text_style: String,
    #[serde(default)]
    pub text_align: String,
    #[serde(default)]
    pub visibility: String,
    #[serde(default)]
    pub media_file_id: String,
}

#[derive(Deserialize)]
pub struct UpdatePostVisibilityRequest {
    pub visibility: String,
}

#[derive(Deserialize)]
pub struct ReactRequest {
    pub reaction_type: String,
}

#[derive(Clone, Serialize)]
pub struct ReactionBreakdown {
    pub like: i64,
    pub love: i64,
    pub haha: i64,
    pub wow: i64,
    pub fire: i64,
}

impl Default for ReactionBreakdown {
    fn default() -> Self {
        Self {
            like: 0,
            love: 0,
            haha: 0,
            wow: 0,
            fire: 0,
        }
    }
}

#[derive(Serialize)]
pub struct PublicPostItem {
    pub id: i32,
    pub post_type: String,
    pub content_text: String,
    pub style_preset: String,
    pub text_style: String,
    pub text_align: String,
    pub visibility: String,
    pub media_file_id: String,
    pub media_url: Option<String>,
    pub created_at: String,
    pub author: PublicAuthor,
    pub reactions_count: i64,
    pub reactions_breakdown: ReactionBreakdown,
    pub comments_count: i64,
    pub viewer_reaction: Option<String>,
    pub can_edit: bool,
    pub can_delete: bool,
}

#[derive(Serialize)]
pub struct ListPostsResponse {
    #[serde(flatten)]
    pub meta: crate::helper::pagination::PageMeta,
    pub items: Vec<PublicPostItem>,
}

#[derive(Serialize)]
pub struct ReactResponse {
    pub ok: bool,
    pub post_id: i32,
    pub viewer_reaction: Option<String>,
    pub reactions_count: i64,
    pub reactions_breakdown: ReactionBreakdown,
}

#[derive(Serialize)]
pub struct UpdatePostVisibilityResponse {
    pub ok: bool,
    pub post_id: i32,
    pub visibility: String,
    pub media_url: Option<String>,
}
