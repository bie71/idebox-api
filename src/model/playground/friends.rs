use serde::{Deserialize, Serialize};

#[derive(Serialize)]
pub struct FriendUserItem {
    pub id: i32,
    pub name: String,
    pub avatar_url: String,
    pub relationship: String,
    pub since: Option<String>,
}

#[derive(Deserialize)]
pub struct FriendsListQuery {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Serialize)]
pub struct FriendsListResponse {
    #[serde(flatten)]
    pub meta: crate::helper::pagination::PageMeta,
    pub friends: Vec<FriendUserItem>,
    pub incoming_requests: Vec<FriendUserItem>,
    pub outgoing_requests: Vec<FriendUserItem>,
}

#[derive(Deserialize)]
pub struct DiscoverUsersQuery {
    pub q: Option<String>,
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Serialize)]
pub struct DiscoverUsersResponse {
    #[serde(flatten)]
    pub meta: crate::helper::pagination::PageMeta,
    pub items: Vec<FriendUserItem>,
}

#[derive(Deserialize)]
pub struct FriendRequestPayload {
    pub user_id: i32,
}

#[derive(Serialize)]
pub struct FriendActionResponse {
    pub ok: bool,
    pub status: String,
}
