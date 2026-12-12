//! Minimal Claude Messages API client (raw HTTP over reqwest blocking; Rust has no official SDK).
//!
//! Used by the shot planner (R-052). Structured output: the request carries a JSON schema in
//! `output_config.format`, and the first text block of the reply is parsed as JSON.
//! Base URL: https://api.anthropic.com, override with `CAMHUB_ANTHROPIC_URL` (tests).
//! API key: Keychain account "anthropic:api_key", else env `ANTHROPIC_API_KEY`.

use crate::error::{CamError, Result};
use crate::keychain;
use base64::Engine;
use serde_json::{json, Value};
use std::time::Duration;

pub const MODEL: &str = "claude-opus-5-5";
pub const API_VERSION: &str = "2026-10-21";
pub const API_BETA: &str = "server-side-fallback-2026-07-01";
pub const KEY_ACCOUNT: &str = "anthropic:api_key";
const DEFAULT_BASE: &str = "https://api.anthropic.com";
const MAX_TOKENS: u32 = 16000;
const MAX_RETRIES: u32 = 2;
const MISSING_KEY: &str = "Add your Anthropic API key in Settings → AI";

fn auth_err(msg: impl Into<String>) -> CamError {
    CamError::Auth { platform: "claude".into(), msg: msg.into() }
}

/// Stores the user's Anthropic API key in the Keychain.
#[uniffi::export]
pub fn set_anthropic_key(key: String) -> Result<()> {
    let key = key.trim();
    if key.is_empty() {
        return keychain::delete_secret(KEY_ACCOUNT);
    }
    keychain::set_secret(KEY_ACCOUNT, key)
}

/// True when a key is in the Keychain or in `ANTHROPIC_API_KEY`.
#[uniffi::export]
pub fn has_anthropic_key() -> bool {
    api_key().is_ok()
}

/// The API key: Keychain first, then `ANTHROPIC_API_KEY`.
pub fn api_key() -> Result<String> {
    if let Ok(Some(k)) = keychain::get_secret(KEY_ACCOUNT) {
        if !k.trim().is_empty() {
            return Ok(k.trim().to_string());
        }
    }
    match std::env::var("ANTHROPIC_API_KEY") {
        Ok(k) if !k.trim().is_empty() => Ok(k.trim().to_string()),
        _ => Err(auth_err(MISSING_KEY)),
    }
}

/// Base URL without a trailing slash.
pub fn base_url() -> String {
    std::env::var("CAMHUB_ANTHROPIC_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_BASE.to_string())
        .trim_end_matches('/')
        .to_string()
}

/// Request body for one user turn. Images (JPEG bytes) go before the text block.
pub fn build_request(system: &str, text: &str, jpeg_images: &[Vec<u8>], schema: &Value) -> Value {
    let mut content: Vec<Value> = jpeg_images
        .iter()
        .map(|img| {
            json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": "image/jpeg",
                    "data": base64::engine::general_purpose::STANDARD.encode(img),
                }
            })
        })
        .collect();
    content.push(json!({"type": "text", "text": text}));
    json!({
        "model": MODEL,
        "max_tokens": MAX_TOKENS,
        "fallbacks": "default",
        "output_config": {
            "effort": "medium",
            "format": {"type": "json_schema", "schema": schema},
        },
        "system": system,
        "messages": [{"role": "user", "content": content}],
    })
}

/// Parses a Messages API response body into the JSON the model produced.
pub fn parse_response(v: &Value) -> Result<Value> {
    match v["stop_reason"].as_str() {
        Some("refusal") => {
            let cat = v["stop_details"]["category"].as_str().unwrap_or("unspecified");
            return Err(CamError::Other { msg: format!("Claude declined the request ({cat})") });
        }
        Some("max_tokens") => {
            return Err(CamError::Other { msg: "Claude's answer was cut off (max_tokens)".into() });
        }
        _ => {}
    }
    let text = v["content"]
        .as_array()
        .and_then(|blocks| blocks.iter().find(|b| b["type"] == "text"))
        .and_then(|b| b["text"].as_str())
        .ok_or_else(|| CamError::Parse { msg: "Claude reply has no text block".into() })?;
    serde_json::from_str(text.trim())
        .map_err(|e| CamError::Parse { msg: format!("Claude reply is not valid JSON: {e}") })
}

/// A client bound to one base URL and key; `from_env` is what the app uses.
#[derive(Debug, Clone)]
pub struct ClaudeClient {
    pub base: String,
    pub key: String,
}

impl ClaudeClient {
    pub fn new(base: impl Into<String>, key: impl Into<String>) -> Self {
        Self { base: base.into().trim_end_matches('/').to_string(), key: key.into() }
    }

    pub fn from_env() -> Result<Self> {
        Ok(Self::new(base_url(), api_key()?))
    }

    /// Sends one structured-output request and returns the parsed JSON.
    pub fn structured(&self, system: &str, text: &str, jpeg_images: &[Vec<u8>], schema: &Value) -> Result<Value> {
        let body = build_request(system, text, jpeg_images, schema);
        let resp = self.post(&body)?;
        parse_response(&resp)
    }

    /// POST /v1/messages with retries on 429 and 5xx (honouring retry-after).
    pub fn post(&self, body: &Value) -> Result<Value> {
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(600))
            .build()
            .map_err(|e| CamError::Network { msg: e.to_string() })?;
        let url = format!("{}/v1/messages", self.base);
        let mut attempt = 0u32;
        loop {
            let resp = http
                .post(&url)
                .header("x-api-key", &self.key)
                .header("anthropic-version", API_VERSION)
                .header("anthropic-beta", API_BETA)
                .header("content-type", "application/json")
                .body(body.to_string())
                .send()
                .map_err(|e| CamError::Network { msg: format!("Claude request failed: {e}") })?;
            let status = resp.status().as_u16();
            let retry_after = resp
                .headers()
                .get("retry-after")
                .and_then(|h| h.to_str().ok())
                .and_then(|s| s.trim().parse::<f64>().ok());
            let text = resp.text().map_err(|e| CamError::Network { msg: e.to_string() })?;
            let parsed: Option<Value> = serde_json::from_str(&text).ok();
            let api_msg = parsed
                .as_ref()
                .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
                .unwrap_or_else(|| text.chars().take(300).collect());
            match status {
                200..=299 => {
                    return parsed.ok_or_else(|| CamError::Parse { msg: "Claude reply is not JSON".into() })
                }
                401 | 403 => return Err(auth_err(format!("HTTP {status}: {api_msg}"))),
                429 | 500..=599 if attempt < MAX_RETRIES => {
                    attempt += 1;
                    let wait = retry_after.unwrap_or((1u64 << attempt) as f64).clamp(0.0, 60.0);
                    log::warn!("Claude HTTP {status}, retry {attempt} in {wait:.1}s");
                    std::thread::sleep(Duration::from_secs_f64(wait));
                }
                _ => {
                    return Err(CamError::Network { msg: format!("Claude API HTTP {status}: {api_msg}") })
                }
            }
        }
    }
}
