//! OpenAI-compatible `/v1/chat/completions` client (`core/llm_client.py` port).
//!
//! Strictly opt-in: zero network activity unless explicitly invoked after the user confirms
//! the outbound data modal. Deliberately omits `temperature` and reasoning-effort parameters
//! for cross-endpoint compatibility (Gemini 3.6+/3.8 Flash and Claude 4.5+/5+ reject non-default
//! sampling parameters with HTTP 400).

use std::fmt;
use std::io::{BufRead, BufReader};
use std::time::Duration;

use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const TIMEOUT_S: u64 = 300;
pub const MAX_OUTPUT_TOKENS: u32 = 32_768;

#[derive(Debug, Clone)]
pub struct LlmError(pub String);

impl fmt::Display for LlmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LlmError {}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

/// `strip` -> trim trailing `/` -> append `/v1` if not already ending with `/v1`.
pub fn normalize_base_url(raw: &str) -> String {
    let url = raw.trim().trim_end_matches('/');
    if url.is_empty() {
        return String::new();
    }
    if url.ends_with("/v1") {
        url.to_string()
    } else {
        format!("{url}/v1")
    }
}

pub fn chat_url(base_url: &str) -> Result<String, LlmError> {
    let norm = normalize_base_url(base_url);
    if norm.is_empty() {
        return Err(LlmError("未配置 LLM 服务地址 (base_url)".to_string()));
    }
    Ok(format!("{norm}/chat/completions"))
}

fn parse_http_error(code: u16, raw_bytes: &[u8]) -> LlmError {
    let detail = serde_json::from_slice::<Value>(raw_bytes).ok();
    let msg = detail
        .as_ref()
        .and_then(|d| d.get("error").or(Some(d)))
        .and_then(|e| {
            if let Some(s) = e.as_str() {
                Some(s.to_string())
            } else {
                e.get("message")
                    .and_then(|m| m.as_str())
                    .map(|s| s.to_string())
            }
        })
        .or_else(|| {
            if raw_bytes.is_empty() {
                None
            } else {
                Some(
                    String::from_utf8_lossy(raw_bytes)
                        .chars()
                        .take(300)
                        .collect(),
                )
            }
        })
        .unwrap_or_else(|| "请求失败".to_string());
    LlmError(format!("HTTP {code}: {msg}"))
}

/// Execute a non-streaming chat completion with explicit `messages`.
pub fn chat_messages(
    base_url: &str,
    api_key: Option<&str>,
    model: &str,
    messages: &[ChatMessage],
    timeout_secs: u64,
    max_tokens: u32,
) -> Result<String, LlmError> {
    let url = chat_url(base_url)?;
    let mdl = model.trim();
    if mdl.is_empty() {
        return Err(LlmError("未配置 LLM 模型名称 (model)".to_string()));
    }

    let payload = json!({
        "model": mdl,
        "messages": messages,
        "max_tokens": max_tokens,
        "stream": false,
    });

    let client = Client::builder()
        .timeout(Duration::from_secs(timeout_secs.max(1)))
        .build()
        .map_err(|e| LlmError(format!("初始化 HTTP 客户端失败：{e}")))?;

    let mut req = client
        .post(&url)
        .header("Content-Type", "application/json; charset=utf-8")
        .header("Accept", "application/json")
        .header("Connection", "close");

    // Local servers like Ollama/LM Studio require no auth; omit empty Bearer header.
    if let Some(key) = api_key.map(str::trim).filter(|s| !s.is_empty()) {
        req = req.header("Authorization", format!("Bearer {key}"));
    }

    let resp = req
        .json(&payload)
        .send()
        .map_err(|e| LlmError(format!("无法连接 LLM 服务：{e}")))?;

    let status = resp.status();
    let raw = resp
        .bytes()
        .map_err(|e| LlmError(format!("读取 LLM 响应中断：{e}")))?;

    if !status.is_success() {
        return Err(parse_http_error(status.as_u16(), &raw));
    }

    let data: Value = serde_json::from_slice(&raw)
        .map_err(|_| LlmError("LLM 返回了无法解析的响应".to_string()))?;

    let content = data
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c0| c0.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| LlmError("LLM 响应缺少 choices[0].message.content".to_string()))?;

    if content.is_empty() {
        return Err(LlmError("LLM 返回了空内容".to_string()));
    }
    Ok(content.to_string())
}

/// Standard 2-message (`system` + `user`) non-streaming chat completion.
pub fn chat(
    base_url: &str,
    api_key: Option<&str>,
    model: &str,
    system: &str,
    user: &str,
    timeout_secs: u64,
    max_tokens: u32,
) -> Result<String, LlmError> {
    let msgs = [
        ChatMessage {
            role: "system".to_string(),
            content: system.to_string(),
        },
        ChatMessage {
            role: "user".to_string(),
            content: user.to_string(),
        },
    ];
    chat_messages(base_url, api_key, model, &msgs, timeout_secs, max_tokens)
}

/// SSE streaming chat completion (`stream: true`), invoking `on_delta` for each content chunk
/// and returning the concatenated full text (also gracefully handles servers that ignore
/// `stream: true` and return a single JSON completion object).
pub fn chat_stream<F>(
    base_url: &str,
    api_key: Option<&str>,
    model: &str,
    system: &str,
    user: &str,
    timeout_secs: u64,
    max_tokens: u32,
    mut on_delta: F,
) -> Result<String, LlmError>
where
    F: FnMut(&str),
{
    let url = chat_url(base_url)?;
    let mdl = model.trim();
    if mdl.is_empty() {
        return Err(LlmError("未配置 LLM 模型名称 (model)".to_string()));
    }

    let payload = json!({
        "model": mdl,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user},
        ],
        "max_tokens": max_tokens,
        "stream": true,
    });

    let client = Client::builder()
        .timeout(Duration::from_secs(timeout_secs.max(1)))
        .build()
        .map_err(|e| LlmError(format!("初始化 HTTP 客户端失败：{e}")))?;

    let mut req = client
        .post(&url)
        .header("Content-Type", "application/json; charset=utf-8")
        .header("Accept", "text/event-stream, application/json")
        .header("Connection", "close");

    if let Some(key) = api_key.map(str::trim).filter(|s| !s.is_empty()) {
        req = req.header("Authorization", format!("Bearer {key}"));
    }

    let resp = req
        .json(&payload)
        .send()
        .map_err(|e| LlmError(format!("无法连接 LLM 服务：{e}")))?;

    let status = resp.status();
    if !status.is_success() {
        let raw = resp.bytes().unwrap_or_default();
        return Err(parse_http_error(status.as_u16(), &raw));
    }

    let content_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();

    if !content_type.contains("event-stream") {
        let raw = resp
            .bytes()
            .map_err(|e| LlmError(format!("读取 LLM 响应中断：{e}")))?;
        let data: Value = serde_json::from_slice(&raw)
            .map_err(|_| LlmError("LLM 返回了无法解析的响应".to_string()))?;
        let content = data
            .get("choices")
            .and_then(|c| c.get(0))
            .and_then(|c0| c0.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| LlmError("LLM 响应缺少 choices[0].message.content".to_string()))?;
        if content.is_empty() {
            return Err(LlmError("LLM 返回了空内容".to_string()));
        }
        on_delta(content);
        return Ok(content.to_string());
    }

    let mut reader = BufReader::new(resp);
    let mut line = String::new();
    let mut full = String::new();
    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| LlmError(format!("读取 LLM 流式响应中断：{e}")))?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        let Some(data_str) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let data_str = data_str.trim();
        if data_str == "[DONE]" || data_str.is_empty() {
            continue;
        }
        if let Ok(chunk) = serde_json::from_str::<Value>(data_str) {
            if let Some(delta) = chunk
                .get("choices")
                .and_then(|c| c.get(0))
                .and_then(|c0| {
                    c0.get("delta")
                        .and_then(|d| d.get("content"))
                        .or_else(|| c0.get("message").and_then(|m| m.get("content")))
                })
                .and_then(|v| v.as_str())
            {
                if !delta.is_empty() {
                    on_delta(delta);
                    full.push_str(delta);
                }
            }
        }
    }

    if full.is_empty() {
        return Err(LlmError("LLM 流式响应未返回任何正文内容".to_string()));
    }
    Ok(full)
}

/// Minimal end-to-end connectivity ping covering URL + auth + model name (`max_tokens = 16`).
pub fn test_connection(
    base_url: &str,
    api_key: Option<&str>,
    model: &str,
    timeout_secs: u64,
) -> Result<String, LlmError> {
    chat(
        base_url,
        api_key,
        model,
        "You are a connectivity test.",
        "ping",
        timeout_secs,
        16,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_base_url_and_offline_guard() {
        assert_eq!(normalize_base_url(""), "");
        assert_eq!(
            normalize_base_url("https://api.openai.com"),
            "https://api.openai.com/v1"
        );
        assert_eq!(
            normalize_base_url("https://api.deepseek.com/v1/"),
            "https://api.deepseek.com/v1"
        );
        assert_eq!(
            chat_url("http://localhost:11434").unwrap(),
            "http://localhost:11434/v1/chat/completions"
        );
        assert!(chat_url("   ").is_err());
    }
}
