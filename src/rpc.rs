use std::time::Duration;

use anyhow::Context;
use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_tungstenite::{connect_async, tungstenite::Message};

#[async_trait]
pub trait RpcClient: Send + Sync {
    async fn create_conversation(
        &self,
        ws_url: &str,
        model: Option<String>,
    ) -> anyhow::Result<String>;
    async fn send_message(
        &self,
        ws_url: &str,
        conversation_id: &str,
        text: &str,
        timeout_sec: u64,
    ) -> anyhow::Result<(String, Vec<Value>)>;
    async fn send_message_stream(
        &self,
        ws_url: &str,
        conversation_id: &str,
        text: &str,
        timeout_sec: u64,
        event_tx: mpsc::Sender<Value>,
    ) -> anyhow::Result<String>;
    async fn list_conversations(
        &self,
        ws_url: &str,
    ) -> anyhow::Result<Vec<crate::models::RecordedConversationSummary>>;
    async fn resume_conversation(
        &self,
        ws_url: &str,
        conversation_id: &str,
    ) -> anyhow::Result<(String, Vec<crate::models::ChatMessage>)>;
}

#[derive(Default)]
pub struct WebSocketRpcClient;

impl WebSocketRpcClient {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl RpcClient for WebSocketRpcClient {
    async fn create_conversation(
        &self,
        ws_url: &str,
        model: Option<String>,
    ) -> anyhow::Result<String> {
        let (mut socket, _) = connect_async(ws_url)
            .await
            .with_context(|| format!("failed to connect ws {ws_url}"))?;
        let mut request_id: i64 = 1;

        send_rpc_request(
            &mut socket,
            request_id,
            "initialize",
            Some(initialize_params()),
        )
        .await?;
        read_response_for_id(&mut socket, request_id).await?;

        request_id += 1;
        let params = json!({ "model": model });
        send_rpc_request(&mut socket, request_id, "newConversation", Some(params)).await?;
        let response = read_response_for_id(&mut socket, request_id).await?;

        extract_conversation_id(&response)
    }

    async fn send_message(
        &self,
        ws_url: &str,
        conversation_id: &str,
        text: &str,
        timeout_sec: u64,
    ) -> anyhow::Result<(String, Vec<Value>)> {
        let (_, assistant_text, events) =
            run_send_message(ws_url, conversation_id, text, timeout_sec, None).await?;
        Ok((assistant_text, events))
    }

    async fn send_message_stream(
        &self,
        ws_url: &str,
        conversation_id: &str,
        text: &str,
        timeout_sec: u64,
        event_tx: mpsc::Sender<Value>,
    ) -> anyhow::Result<String> {
        let (_, assistant_text, _) =
            run_send_message(ws_url, conversation_id, text, timeout_sec, Some(event_tx)).await?;
        Ok(assistant_text)
    }

    async fn list_conversations(
        &self,
        ws_url: &str,
    ) -> anyhow::Result<Vec<crate::models::RecordedConversationSummary>> {
        let (mut socket, _) = connect_async(ws_url)
            .await
            .with_context(|| format!("failed to connect ws {ws_url}"))?;
        let mut request_id: i64 = 1;

        send_rpc_request(
            &mut socket,
            request_id,
            "initialize",
            Some(initialize_params()),
        )
        .await?;
        read_response_for_id(&mut socket, request_id).await?;

        request_id += 1;
        send_rpc_request(
            &mut socket,
            request_id,
            "listConversations",
            Some(json!({ "pageSize": 50 })),
        )
        .await?;
        let response = read_response_for_id(&mut socket, request_id).await?;
        extract_list_conversations(&response)
    }

    async fn resume_conversation(
        &self,
        ws_url: &str,
        conversation_id: &str,
    ) -> anyhow::Result<(String, Vec<crate::models::ChatMessage>)> {
        let (mut socket, _) = connect_async(ws_url)
            .await
            .with_context(|| format!("failed to connect ws {ws_url}"))?;
        let mut request_id: i64 = 1;

        send_rpc_request(
            &mut socket,
            request_id,
            "initialize",
            Some(initialize_params()),
        )
        .await?;
        read_response_for_id(&mut socket, request_id).await?;

        request_id += 1;
        send_rpc_request(
            &mut socket,
            request_id,
            "resumeConversation",
            Some(json!({ "conversationId": conversation_id })),
        )
        .await?;
        let response = read_response_for_id(&mut socket, request_id).await?;
        let cid = extract_conversation_id(&response)?;
        let initial_messages = extract_initial_messages(&response);
        Ok((cid, initial_messages))
    }
}

async fn run_send_message(
    ws_url: &str,
    conversation_id: &str,
    text: &str,
    timeout_sec: u64,
    mut event_tx: Option<mpsc::Sender<Value>>,
) -> anyhow::Result<(bool, String, Vec<Value>)> {
    let (mut socket, _) = connect_async(ws_url)
        .await
        .with_context(|| format!("failed to connect ws {ws_url}"))?;
    let mut request_id: i64 = 1;

    send_rpc_request(
        &mut socket,
        request_id,
        "initialize",
        Some(initialize_params()),
    )
    .await?;
    read_response_for_id(&mut socket, request_id).await?;

    request_id += 1;
    send_rpc_request(
        &mut socket,
        request_id,
        "addConversationListener",
        Some(json!({ "conversationId": conversation_id })),
    )
    .await?;
    let _ = read_response_for_id(&mut socket, request_id).await?;

    request_id += 1;
    send_rpc_request(
        &mut socket,
        request_id,
        "sendUserMessage",
        Some(json!({
            "conversationId": conversation_id,
            "items": [
                {
                    "type": "text",
                    "data": {
                        "text": text
                    }
                }
            ]
        })),
    )
    .await?;
    let _ = read_response_for_id(&mut socket, request_id).await?;

    let wait = Duration::from_secs(timeout_sec);
    let mut events = Vec::new();
    let completed = timeout(wait, async {
        while let Some(next) = socket.next().await {
            let msg = next?;
            let value = parse_message(msg)?;
            if value.get("method").is_some() {
                let method = value.get("method").and_then(Value::as_str).unwrap_or("");
                events.push(value.clone());
                if let Some(tx) = event_tx.as_mut() {
                    let _ = tx
                        .send(json!({
                            "type": "event",
                            "event": value
                        }))
                        .await;
                }
                if method == "turn/completed" {
                    return Ok::<bool, anyhow::Error>(true);
                }
            }
        }
        Ok::<bool, anyhow::Error>(false)
    })
    .await
    .unwrap_or(Ok(false))?;

    let assistant_text = extract_assistant_text(&events);
    Ok((completed, assistant_text, events))
}

async fn send_rpc_request(
    socket: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    id: i64,
    method: &str,
    params: Option<Value>,
) -> anyhow::Result<()> {
    let msg = json!({
      "jsonrpc": "2.0",
      "id": id,
      "method": method,
      "params": params.unwrap_or_else(|| json!({}))
    });
    socket
        .send(Message::Text(msg.to_string().into()))
        .await
        .context("failed to send rpc request")
}

async fn read_response_for_id(
    socket: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    id: i64,
) -> anyhow::Result<Value> {
    while let Some(next) = socket.next().await {
        let msg = next.context("websocket read failed")?;
        let value = parse_message(msg)?;
        if value.get("id").and_then(Value::as_i64) == Some(id) {
            if let Some(err) = value.get("error") {
                return Err(anyhow::anyhow!("rpc error: {err}"));
            }
            return Ok(value);
        }
    }
    Err(anyhow::anyhow!("did not receive response for id={id}"))
}

fn parse_message(msg: Message) -> anyhow::Result<Value> {
    match msg {
        Message::Text(t) => Ok(serde_json::from_str(&t)?),
        Message::Binary(b) => Ok(serde_json::from_slice(&b)?),
        Message::Close(_) => Err(anyhow::anyhow!("socket closed")),
        Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {
            Err(anyhow::anyhow!("unsupported ws frame"))
        }
    }
}

fn extract_conversation_id(response: &Value) -> anyhow::Result<String> {
    let result = response
        .get("result")
        .ok_or_else(|| anyhow::anyhow!("missing result in response"))?;
    if let Some(id) = result.as_str() {
        return Ok(id.to_string());
    }
    if let Some(id) = result
        .get("conversation_id")
        .or_else(|| result.get("conversationId"))
        .and_then(Value::as_str)
    {
        return Ok(id.to_string());
    }
    Err(anyhow::anyhow!("failed to extract conversation id"))
}

fn extract_assistant_text(events: &[Value]) -> String {
    for event in events.iter().rev() {
        let params = event.get("params").unwrap_or(event);
        if let Some(text) = params.get("assistant_text").and_then(Value::as_str) {
            return text.to_string();
        }
        if let Some(text) = params.get("text").and_then(Value::as_str) {
            return text.to_string();
        }
        if let Some(text) = params
            .get("msg")
            .and_then(|m| m.get("message"))
            .and_then(Value::as_str)
        {
            return text.to_string();
        }
        if let Some(text) = params
            .get("message")
            .and_then(|m| m.get("text"))
            .and_then(Value::as_str)
        {
            return text.to_string();
        }
    }
    String::new()
}

fn extract_list_conversations(
    response: &Value,
) -> anyhow::Result<Vec<crate::models::RecordedConversationSummary>> {
    let result = response
        .get("result")
        .ok_or_else(|| anyhow::anyhow!("missing result in response"))?;
    let items = result
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("missing items in listConversations response"))?;

    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let conversation_id = item
            .get("conversationId")
            .or_else(|| item.get("conversation_id"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if conversation_id.is_empty() {
            continue;
        }
        let preview = item
            .get("preview")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let updated_at = item
            .get("updatedAt")
            .or_else(|| item.get("timestamp"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let model_provider = item
            .get("modelProvider")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let cwd = item
            .get("cwd")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let path = item
            .get("path")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        out.push(crate::models::RecordedConversationSummary {
            conversation_id,
            preview,
            updated_at,
            model_provider,
            cwd,
            path,
        });
    }
    Ok(out)
}

fn initialize_params() -> Value {
    json!({
        "clientInfo": {
            "name": "codex-web-orchestrator",
            "version": "0.1.0"
        },
        "capabilities": {}
    })
}

fn extract_initial_messages(response: &Value) -> Vec<crate::models::ChatMessage> {
    let Some(initial) = response
        .get("result")
        .and_then(|r| r.get("initialMessages"))
        .and_then(Value::as_array)
    else {
        return vec![];
    };

    let mut out = Vec::new();
    for item in initial {
        let item_type = item.get("type").and_then(Value::as_str).unwrap_or_default();
        if item_type == "agent_message" {
            if let Some(text) = item.get("message").and_then(Value::as_str) {
                out.push(crate::models::ChatMessage {
                    role: "assistant".to_string(),
                    text: text.to_string(),
                });
            }
            continue;
        }
        if item_type == "user_message" {
            if let Some(text) = item.get("message").and_then(Value::as_str) {
                out.push(crate::models::ChatMessage {
                    role: "user".to_string(),
                    text: text.to_string(),
                });
                continue;
            }
            if let Some(text) = item
                .get("items")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(|v| v.get("data"))
                .and_then(|d| d.get("text"))
                .and_then(Value::as_str)
            {
                out.push(crate::models::ChatMessage {
                    role: "user".to_string(),
                    text: text.to_string(),
                });
            }
        }
    }
    out
}
