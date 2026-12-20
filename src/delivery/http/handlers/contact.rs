use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};

use crate::{
    model::{
        contact::{
            ContactRequest, ContactResponse, ListContactMessagesQuery, ListContactMessagesResponse,
        },
        error::ActionError,
    },
    usecase::contact as contact_usecase,
    AppState,
};

pub async fn submit_contact(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<ContactRequest>,
) -> Result<(StatusCode, Json<ContactResponse>), (StatusCode, Json<ActionError>)> {
    contact_usecase::submit_contact(&state, &headers, payload).await
}

pub async fn list_contact_messages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListContactMessagesQuery>,
) -> Result<Json<ListContactMessagesResponse>, StatusCode> {
    contact_usecase::list_contact_messages(&state, &headers, query).await
}

pub async fn delete_contact_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> StatusCode {
    contact_usecase::delete_contact_message(&state, &headers, id).await
}
