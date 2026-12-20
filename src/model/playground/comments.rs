use serde::{Deserialize, Serialize};

use crate::model::playground::common::PublicAuthor;

#[derive(Deserialize)]
pub struct CreateCommentRequest {
    pub content_text: String,
}

#[derive(Serialize)]
pub struct PublicCommentItem {
    pub id: i32,
    pub post_id: i32,
    pub content_text: String,
    pub created_at: String,
    pub updated_at: Option<String>,
    pub author: PublicAuthor,
    pub can_edit: bool,
    pub can_delete: bool,
}

#[derive(Deserialize)]
pub struct ListCommentsQuery {
    pub cursor: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Serialize)]
pub struct ListCommentsResponse {
    #[serde(flatten)]
    pub meta: crate::helper::pagination::PageMeta,
    pub items: Vec<PublicCommentItem>,
}
