use serde::{Deserialize, Serialize};

pub const INBOX_CONVERSATION_PAGE_LIMIT: i64 = 30;
pub const INBOX_MESSAGE_PAGE_LIMIT: i64 = 25;

#[derive(Clone, Serialize)]
pub struct InboxPeer {
    pub id: i32,
    pub name: String,
    pub avatar_url: String,
}

#[derive(Clone, Serialize)]
pub struct InboxMessagePreview {
    pub id: i64,
    pub sender_id: i32,
    pub message_type: String,
    pub content_text: String,
    pub preview: String,
    pub viewed: bool,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct InboxConversationItem {
    pub id: i64,
    pub peer: InboxPeer,
    pub last_message: Option<InboxMessagePreview>,
    pub unread_count: i64,
    pub last_message_at: String,
}

#[derive(Serialize)]
pub struct ListInboxConversationsResponse {
    #[serde(flatten)]
    pub meta: crate::helper::pagination::PageMeta,
    pub items: Vec<InboxConversationItem>,
}

#[derive(Deserialize)]
pub struct ListInboxConversationsQuery {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Deserialize)]
pub struct OpenInboxConversationRequest {
    pub user_id: i32,
}

#[derive(Serialize)]
pub struct OpenInboxConversationResponse {
    pub id: i64,
    pub peer: InboxPeer,
    pub last_message_at: String,
}

#[derive(Clone, Serialize)]
pub struct InboxMessageItem {
    pub id: i64,
    pub conversation_id: i64,
    pub sender_id: i32,
    pub message_type: String,
    pub content_text: String,
    pub media_url: Option<String>,
    pub viewed: bool,
    pub viewed_at: Option<String>,
    pub edited_at: Option<String>,
    pub is_deleted: bool,
    pub created_at: String,
    pub is_mine: bool,
}

#[derive(Deserialize)]
pub struct EditInboxMessageRequest {
    pub content_text: String,
}

#[derive(Serialize)]
pub struct InboxDeleteResponse {
    pub ok: bool,
}

#[derive(Serialize)]
pub struct ListInboxMessagesResponse {
    #[serde(flatten)]
    pub meta: crate::helper::pagination::PageMeta,
    pub items: Vec<InboxMessageItem>,
}

#[derive(Deserialize)]
pub struct ListInboxMessagesQuery {
    pub limit: Option<i64>,
    pub cursor: Option<i64>,
    pub after_id: Option<i64>,
}

#[derive(Serialize)]
pub struct InboxReadResponse {
    pub ok: bool,
}

#[derive(Serialize)]
pub struct InboxLatestMessage {
    pub id: i64,
    pub conversation_id: i64,
    pub sender_id: i32,
    pub sender_name: String,
    pub sender_avatar_url: String,
    pub message_type: String,
    pub preview: String,
    pub is_read: bool,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct InboxUnreadResponse {
    pub unread_total: i64,
    pub latest: Option<InboxLatestMessage>,
}
