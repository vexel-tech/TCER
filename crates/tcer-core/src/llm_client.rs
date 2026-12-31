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

fn format_error_chain(e: &(dyn std::error::Error + 'static)) -> String {
    let mut parts = vec![e.to_string()];
    let mut cur = e.source();
    while let Some(src) = cur {
        let s = src.to_string();
        if !parts.iter().any(|p| p == &s) {
            parts.push(s);
        }
        cur = src.source();
    }
    parts.join(" -> ")
}

fn format_reqwest_error(e: &reqwest::Error) -> String {
    format_error_chain(e)
}

fn build_http_client(timeout_secs: u64, streaming: bool) -> Result<Client, LlmError> {
    let secs = if streaming {
        timeout_secs.max(600)
    } else {
        timeout_secs.max(1)
    };
    Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .tcp_keepalive(Duration::from_secs(30))
        .timeout(Duration::from_secs(secs))
        .build()
        .map_err(|e| LlmError(format!("初始化 HTTP 客户端失败：{}", format_reqwest_error(&e))))
}

fn build_chat_payload(mdl: &str, messages: Value, max_tokens: u32, stream: bool) -> Value {
    let mut body = serde_json::Map::new();
    body.insert("model".into(), Value::String(mdl.to_string()));
    body.insert("messages".into(), messages);
    if max_tokens > 0 {
        body.insert("max_tokens".into(), json!(max_tokens));
    }
    body.insert("stream".into(), Value::Bool(stream));
    Value::Object(body)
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

    let payload = build_chat_payload(mdl, json!(messages), max_tokens, false);

    let client = build_http_client(timeout_secs, false)?;

    let mut req = client
        .post(&url)
        .header("Content-Type", "application/json; charset=utf-8")
        .header("Accept", "application/json");

    // Local servers like Ollama/LM Studio require no auth; omit empty Bearer header.
    if let Some(key) = api_key.map(str::trim).filter(|s| !s.is_empty()) {
        req = req.header("Authorization", format!("Bearer {key}"));
    }

    let resp = req
        .json(&payload)
        .send()
        .map_err(|e| LlmError(format!("无法连接 LLM 服务：{}", format_reqwest_error(&e))))?;

    let status = resp.status();
    let raw = resp
        .bytes()
        .map_err(|e| LlmError(format!("读取 LLM 响应中断：{}", format_reqwest_error(&e))))?;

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

#[derive(Debug, Clone)]
pub enum StreamEvent<'a> {
    Connected,
    Reasoning(&'a str),
    Content(&'a str),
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
    chat_stream_events(
        base_url,
        api_key,
        model,
        system,
        user,
        timeout_secs,
        max_tokens,
        |ev| {
            if let StreamEvent::Content(text) = ev {
                on_delta(text);
            }
        },
    )
}

/// SSE streaming chat completion emitting connection, reasoning, and content events in real time.
pub fn chat_stream_events<F>(
    base_url: &str,
    api_key: Option<&str>,
    model: &str,
    system: &str,
    user: &str,
    timeout_secs: u64,
    max_tokens: u32,
    mut on_event: F,
) -> Result<String, LlmError>
where
    F: FnMut(StreamEvent<'_>),
{
    let url = chat_url(base_url)?;
    let mdl = model.trim();
    if mdl.is_empty() {
        return Err(LlmError("未配置 LLM 模型名称 (model)".to_string()));
    }

    let payload = build_chat_payload(
        mdl,
        json!([
            {"role": "system", "content": system},
            {"role": "user", "content": user},
        ]),
        max_tokens,
        true,
    );

    let client = build_http_client(timeout_secs, true)?;

    let mut req = client
        .post(&url)
        .header("Content-Type", "application/json; charset=utf-8")
        .header("Accept", "text/event-stream, application/json");

    if let Some(key) = api_key.map(str::trim).filter(|s| !s.is_empty()) {
        req = req.header("Authorization", format!("Bearer {key}"));
    }

    let resp = req
        .json(&payload)
        .send()
        .map_err(|e| LlmError(format!("无法连接 LLM 服务：{}", format_reqwest_error(&e))))?;

    let status = resp.status();
    if !status.is_success() {
        let raw = resp.bytes().unwrap_or_default();
        return Err(parse_http_error(status.as_u16(), &raw));
    }

    on_event(StreamEvent::Connected);

    let content_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();

    if !content_type.contains("event-stream") {
        let raw = resp
            .bytes()
            .map_err(|e| LlmError(format!("读取 LLM 响应中断：{}", format_reqwest_error(&e))))?;
        let data: Value = serde_json::from_slice(&raw)
            .map_err(|_| LlmError("LLM 返回了无法解析的响应".to_string()))?;
        if let Some(err_obj) = data.get("error") {
            let msg = err_obj
                .as_str()
                .or_else(|| err_obj.get("message").and_then(Value::as_str))
                .unwrap_or("上游模型返回错误");
            return Err(LlmError(format!("LLM 错误：{msg}")));
        }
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
        on_event(StreamEvent::Content(content));
        return Ok(content.to_string());
    }

    parse_sse_stream_events(BufReader::new(resp), on_event)
}

#[cfg(test)]
fn parse_sse_stream<R: BufRead, F: FnMut(&str)>(
    reader: R,
    mut on_delta: F,
) -> Result<String, LlmError> {
    parse_sse_stream_events(reader, |ev| {
        if let StreamEvent::Content(text) = ev {
            on_delta(text);
        }
    })
}

fn parse_sse_stream_events<R: BufRead, F: FnMut(StreamEvent<'_>)>(
    mut reader: R,
    mut on_event: F,
) -> Result<String, LlmError> {
    let mut buf: Vec<u8> = Vec::new();
    let mut full = String::new();
    let mut chunks_seen: usize = 0;
    let mut saw_finish_reason = false;

    loop {
        buf.clear();
        let n = match reader.read_until(b'\n', &mut buf) {
            Ok(n) => n,
            Err(e) => {
                if saw_finish_reason && !full.is_empty() {
                    break;
                }
                let chars = full.chars().count();
                return Err(LlmError(format!(
                    "读取 LLM 流式响应中断（已收 {chunks_seen} 分片 / {chars} 字符）：{}",
                    format_error_chain(&e)
                )));
            }
        };
        if n == 0 {
            break;
        }
        let line = String::from_utf8_lossy(&buf);
        let trimmed = line.trim();
        let Some(data_str) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let data_str = data_str.trim();
        if data_str == "[DONE]" {
            break;
        }
        if data_str.is_empty() {
            continue;
        }
        if let Ok(chunk) = serde_json::from_str::<Value>(data_str) {
            chunks_seen += 1;
            if let Some(err_obj) = chunk.get("error") {
                let msg = err_obj
                    .as_str()
                    .or_else(|| err_obj.get("message").and_then(Value::as_str))
                    .unwrap_or("上游模型返回错误");
                return Err(LlmError(format!("LLM 流式错误：{msg}")));
            }
            let choice0 = chunk.get("choices").and_then(|c| c.get(0));
            if let Some(fr) = choice0
                .and_then(|c0| c0.get("finish_reason"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                let _ = fr;
                saw_finish_reason = true;
            }
            let reasoning_val = choice0.and_then(|c0| {
                c0.get("delta").and_then(|d| {
                    d.get("reasoning_content")
                        .or_else(|| d.get("reasoning"))
                        .or_else(|| d.get("thinking"))
                })
            });
            if let Some(r_txt) = reasoning_val.and_then(|v| v.as_str()) {
                if !r_txt.is_empty() {
                    on_event(StreamEvent::Reasoning(r_txt));
                }
            }
            let content_val = choice0.and_then(|c0| {
                c0.get("delta")
                    .and_then(|d| d.get("content"))
                    .or_else(|| c0.get("message").and_then(|m| m.get("content")))
            });
            if let Some(delta) = content_val.and_then(|v| v.as_str()) {
                if !delta.is_empty() {
                    on_event(StreamEvent::Content(delta));
                    full.push_str(delta);
                }
            } else if let Some(arr) = content_val.and_then(|v| v.as_array()) {
                for part in arr {
                    if let Some(text) = part.get("text").and_then(|v| v.as_str()) {
                        if !text.is_empty() {
                            on_event(StreamEvent::Content(text));
                            full.push_str(text);
                        }
                    }
                }
            }
        }
    }

    if full.is_empty() {
        return Err(LlmError("LLM 流式响应未返回任何正文内容".to_string()));
    }
    Ok(full)
}

/// Minimal end-to-end connectivity ping covering URL + auth + model name.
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
        "You are a connectivity test. Reply briefly with OK.",
        "ping",
        timeout_secs,
        0,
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

        let unlimited = build_chat_payload("gpt-6.3-astra", json!([]), 0, false);
        assert!(unlimited.get("max_tokens").is_none());
        let capped = build_chat_payload("gpt-6.3-astra", json!([]), 16, false);
        assert_eq!(capped.get("max_tokens").and_then(Value::as_u64), Some(16));
    }

    struct FailAfterBytes {
        data: Vec<u8>,
        pos: usize,
    }

    impl std::io::Read for FailAfterBytes {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            if self.pos < self.data.len() {
                let n = (self.data.len() - self.pos).min(out.len());
                out[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
                self.pos += n;
                Ok(n)
            } else {
                Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "request or response body error",
                ))
            }
        }
    }

    #[test]
    fn test_sse_stream_stops_on_done_and_tolerates_eof_after_finish_reason() {
        let done_payload = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"# 本周\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"总结\"}}]}\n\n",
            "data: [DONE]\n"
        );
        let res = parse_sse_stream(
            BufReader::new(FailAfterBytes {
                data: done_payload.as_bytes().to_vec(),
                pos: 0,
            }),
            |_| {},
        )
        .expect("should break cleanly on [DONE]");
        assert_eq!(res, "# 本周总结");

        let finish_payload = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"完成内容\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n"
        );
        let res2 = parse_sse_stream(
            BufReader::new(FailAfterBytes {
                data: finish_payload.as_bytes().to_vec(),
                pos: 0,
            }),
            |_| {},
        )
        .expect("should succeed when EOF arrives after finish_reason");
        assert_eq!(res2, "完成内容");

        let truncated_payload = "data: {\"choices\":[{\"delta\":{\"content\":\"半截\"}}]}\n\n";
        let err = parse_sse_stream(
            BufReader::new(FailAfterBytes {
                data: truncated_payload.as_bytes().to_vec(),
                pos: 0,
            }),
            |_| {},
        )
        .expect_err("mid-stream EOF without finish_reason must fail");
        assert!(err.0.contains("已收 1 分片 / 2 字符"));
    }
}
