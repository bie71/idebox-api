use axum::{
    extract::{Multipart, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Response,
    Json,
};

use crate::{
    model::{
        error::ActionError,
        playground::inbox::{
            EditInboxMessageRequest, InboxDeleteResponse, InboxMessageItem, InboxReadResponse,
            InboxUnreadResponse, ListInboxConversationsQuery, ListInboxConversationsResponse,
            ListInboxMessagesQuery, ListInboxMessagesResponse, OpenInboxConversationRequest,
            OpenInboxConversationResponse,
        },
    },
    usecase::playground::inbox as inbox_usecase,
    AppState,
};

type ActionErr = (StatusCode, Json<ActionError>);

pub async fn list_inbox_conversations(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListInboxConversationsQuery>,
) -> Result<Json<ListInboxConversationsResponse>, ActionErr> {
    inbox_usecase::list_inbox_conversations(&state, &headers, query).await
}

pub async fn open_inbox_conversation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<OpenInboxConversationRequest>,
) -> Result<(StatusCode, Json<OpenInboxConversationResponse>), ActionErr> {
    inbox_usecase::open_inbox_conversation(&state, &headers, payload).await
}

pub async fn list_inbox_messages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(conversation_id): Path<i64>,
    Query(query): Query<ListInboxMessagesQuery>,
) -> Result<Json<ListInboxMessagesResponse>, ActionErr> {
    inbox_usecase::list_inbox_messages(&state, &headers, conversation_id, query).await
}

pub async fn send_inbox_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(conversation_id): Path<i64>,
    multipart: Multipart,
) -> Result<(StatusCode, Json<InboxMessageItem>), ActionErr> {
    inbox_usecase::send_inbox_message(&state, &headers, conversation_id, multipart).await
}

pub async fn edit_inbox_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(message_id): Path<i64>,
    Json(payload): Json<EditInboxMessageRequest>,
) -> Result<Json<InboxMessageItem>, ActionErr> {
    inbox_usecase::edit_inbox_message(&state, &headers, message_id, payload).await
}

pub async fn delete_inbox_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(message_id): Path<i64>,
) -> Result<Json<InboxDeleteResponse>, ActionErr> {
    inbox_usecase::delete_inbox_message(&state, &headers, message_id).await
}

pub async fn mark_inbox_conversation_read(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(conversation_id): Path<i64>,
) -> Result<Json<InboxReadResponse>, ActionErr> {
    inbox_usecase::mark_inbox_conversation_read(&state, &headers, conversation_id).await
}

pub async fn inbox_unread_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<InboxUnreadResponse>, ActionErr> {
    inbox_usecase::inbox_unread_summary(&state, &headers).await
}

pub async fn serve_inbox_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(message_id): Path<i64>,
) -> Result<Response, ActionErr> {
    inbox_usecase::serve_inbox_media(&state, &headers, message_id).await
}

pub async fn open_inbox_view_once(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(message_id): Path<i64>,
) -> Result<Response, ActionErr> {
    inbox_usecase::open_inbox_view_once(&state, &headers, message_id).await
}
