use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub struct CreateSecretRequest {
    pub ciphertext: String,
    pub iv: String,
    pub ttl_seconds: Option<i64>,
}

#[derive(Serialize)]
pub struct CreateSecretResponse {
    pub id: String,
    pub expires_at: String,
    pub ttl_seconds: i64,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct SecretMetaResponse {
    pub id: String,
    pub exists: bool,
    pub expires_at: String,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct BurnSecretResponse {
    pub id: String,
    pub ciphertext: String,
    pub iv: String,
    pub created_at: String,
    pub burned: bool,
}
