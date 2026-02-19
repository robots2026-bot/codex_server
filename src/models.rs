use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct InstanceRecord {
    pub id: String,
    pub name: String,
    pub port: Option<i64>,
    pub cwd: String,
    pub auto_start: i64,
    pub active_conversation_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Deserialize)]
pub struct CreateInstanceRequest {
    pub id: String,
    pub name: String,
    pub port: Option<u16>,
    pub cwd: String,
    pub auto_start: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct InstanceStatus {
    pub id: String,
    pub name: String,
    pub configured_port: Option<u16>,
    pub cwd: String,
    pub running: bool,
    pub pid: Option<u32>,
    pub ws_url: Option<String>,
    pub active_conversation_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateConversationRequest {
    pub model: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CreateConversationResponse {
    pub conversation_id: String,
}

#[derive(Debug, Deserialize)]
pub struct SendMessageRequest {
    pub conversation_id: Option<String>,
    pub text: String,
    pub timeout_sec: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct SendMessageResponse {
    pub assistant_text: String,
    pub events: Vec<serde_json::Value>,
    pub conversation_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct RecordedConversationSummary {
    pub conversation_id: String,
    pub preview: String,
    pub updated_at: Option<String>,
    pub model_provider: Option<String>,
    pub cwd: Option<String>,
    pub path: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ListRecordedConversationsResponse {
    pub items: Vec<RecordedConversationSummary>,
}

#[derive(Debug, Deserialize)]
pub struct ResumeConversationRequest {
    pub conversation_id: String,
}

#[derive(Debug, Serialize)]
pub struct ResumeConversationResponse {
    pub conversation_id: String,
    pub initial_messages: Vec<ChatMessage>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ChatMessage {
    pub role: String,
    pub text: String,
}
