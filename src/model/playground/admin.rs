use serde::{Deserialize, Serialize};

#[derive(Serialize)]
pub struct AdminPlaygroundUserItem {
    pub id: i32,
    pub email: String,
    pub name: String,
    pub avatar_url: String,
    pub status: String,
    pub created_at: String,
    pub last_login_at: String,
    pub posts_count: i64,
    pub comments_count: i64,
    pub reactions_given_count: i64,
    pub reactions_received_count: i64,
}

#[derive(Deserialize)]
pub struct AdminListUsersQuery {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Serialize)]
pub struct AdminListUsersResponse {
    #[serde(flatten)]
    pub meta: crate::helper::pagination::PageMeta,
    pub users: Vec<AdminPlaygroundUserItem>,
}

#[derive(Deserialize)]
pub struct AdminUpdateUserRequest {
    pub status: String,
}

#[derive(Deserialize)]
pub struct AdminListPostsQuery {
    pub user_id: Option<i32>,
    pub q: Option<String>,
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct AdminReactionUserItem {
    pub user_id: i32,
    pub name: String,
    pub email: String,
    pub avatar_url: String,
    pub reaction_type: String,
    pub created_at: String,
}

#[derive(Clone, Serialize)]
pub struct AdminCommentItem {
    pub id: i32,
    pub post_id: i32,
    pub user_id: i32,
    pub author_name: String,
    pub author_email: String,
    pub author_avatar_url: String,
    pub content_text: String,
    pub created_at: String,
    pub updated_at: Option<String>,
}

#[derive(Serialize)]
pub struct AdminAuthorInfo {
    pub id: i32,
    pub name: String,
    pub email: String,
    pub avatar_url: String,
    pub status: String,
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
pub struct AdminPlaygroundPostItem {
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
    pub author: AdminAuthorInfo,
    pub reactions_count: i64,
    pub reactions_breakdown: ReactionBreakdown,
    pub reactions_users: Vec<AdminReactionUserItem>,
    pub comments_count: i64,
    pub comments: Vec<AdminCommentItem>,
}

#[derive(Serialize)]
pub struct AdminListPostsResponse {
    #[serde(flatten)]
    pub meta: crate::helper::pagination::PageMeta,
    pub items: Vec<AdminPlaygroundPostItem>,
}
