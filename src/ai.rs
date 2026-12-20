//! Minimal OpenAI-compatible chat client with retries, vision support and JSON extraction.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

use crate::config::Config;

#[derive(Debug, Clone)]
pub struct AiClient {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub timeout_secs: u64,
    pub temperature: f32,
    pub max_tokens: u32,
    pub disable_thinking: bool,
}

impl AiClient {
    pub fn from_config(cfg: &Config, vision: bool) -> Result<Self> {
        let ai = &cfg.ai;
        if ai.api_key.trim().is_empty() {
            bail!(
                "API key is not configured. Run `kumo init --api-key <key>` or set KUMO_API_KEY."
            );
        }
        if ai.base_url.trim().is_empty() || ai.model.trim().is_empty() {
            bail!("AI base_url / model are not configured.");
        }
        let model = if vision && !ai.vision_model.trim().is_empty() {
            ai.vision_model.clone()
        } else {
            ai.model.clone()
        };
        if vision && ai.vision_model.trim().is_empty() {
            bail!("VISION_MODEL_MISSING");
        }
        Ok(Self {
            base_url: ai.base_url.trim_end_matches('/').to_string(),
            api_key: ai.api_key.clone(),
            model,
            timeout_secs: ai.timeout_secs,
            temperature: ai.temperature as f32,
            max_tokens: ai.max_tokens,
            disable_thinking: ai.disable_thinking,
        })
    }

    fn endpoint(&self) -> String {
        format!("{}/chat/completions", self.base_url)
    }

    pub fn chat(&self, messages: &[Value]) -> Result<String> {
        self.chat_with(messages, self.temperature, self.max_tokens)
    }

    pub fn chat_with(
        &self,
        messages: &[Value],
        temperature: f32,
        max_tokens: u32,
    ) -> Result<String> {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(self.timeout_secs.max(10)))
            .build();
        let mut last_err: Option<String> = None;
        let mut send_thinking_field = self.disable_thinking;
        for attempt in 0..4u32 {
            let mut body = json!({
                "model": self.model,
                "messages": messages,
                "temperature": temperature,
                "max_tokens": max_tokens,
            });
            if send_thinking_field {
                body["thinking"] = json!({"type": "disabled"});
            }
            let resp = agent
                .post(&self.endpoint())
                .set("Authorization", &format!("Bearer {}", self.api_key))
                .set("Content-Type", "application/json")
                .send_json(body);
            match resp {
                Ok(r) => {
                    let v: Value = r.into_json().context("AI response was not JSON")?;
                    let content = v.pointer("/choices/0/message/content").and_then(|c| {
                        if let Some(s) = c.as_str() {
                            Some(s.to_string())
                        } else if let Some(arr) = c.as_array() {
                            Some(
                                arr.iter()
                                    .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                                    .collect::<Vec<_>>()
                                    .join(""),
                            )
                        } else {
                            None
                        }
                    });
                    if let Some(text) = content {
                        if !text.trim().is_empty() {
                            return Ok(text);
                        }
                        last_err = Some(format!(
                            "empty message content (finish_reason={:?})",
                            v.pointer("/choices/0/finish_reason")
                        ));
                    } else {
                        last_err = Some(format!(
                            "unexpected AI response: {}",
                            v.to_string().chars().take(200).collect::<String>()
                        ));
                    }
                }
                Err(ureq::Error::Status(code, r)) => {
                    let body_txt = r.into_string().unwrap_or_default();
                    let snippet: String = body_txt.chars().take(300).collect();
                    last_err = Some(format!("HTTP {code}: {snippet}"));
                    // Older OpenAI-compatible servers may reject the `thinking` field with 400;
                    // transparently retry without it.
                    if code == 400 && send_thinking_field {
                        send_thinking_field = false;
                        continue;
                    }
                    if code == 429 || code >= 500 {
                        std::thread::sleep(Duration::from_millis(
                            800 * (attempt as u64 + 1) * (attempt as u64 + 1),
                        ));
                        continue;
                    }
                    break;
                }
                Err(e) => {
                    last_err = Some(format!("network error: {e}"));
                    std::thread::sleep(Duration::from_millis(600 * (attempt as u64 + 1)));
                }
            }
        }
        bail!(
            "AI request failed: {}",
            last_err.unwrap_or_else(|| "unknown error".into())
        )
    }

    pub fn test_connection(&self) -> Result<(String, u128)> {
        let t0 = Instant::now();
        let msgs = vec![json!({"role":"user","content":"Reply with exactly: KUMO_OK"})];
        let out = self.chat_with(&msgs, 0.0, 16)?;
        Ok((out.trim().to_string(), t0.elapsed().as_millis()))
    }
}

pub fn msg_system(text: impl Into<String>) -> Value {
    json!({"role":"system","content": text.into()})
}
pub fn msg_user(text: impl Into<String>) -> Value {
    json!({"role":"user","content": text.into()})
}
pub fn msg_user_vision(prompt: &str, image_data_url: &str) -> Value {
    json!({"role":"user","content":[
        {"type":"text","text":prompt},
        {"type":"image_url","image_url":{"url":image_data_url, "detail":"high"}}
    ]})
}

/// Extract the first JSON value (object or array) from a model reply, tolerating markdown fences.
pub fn extract_json(text: &str) -> Result<Value> {
    let mut s = text.trim().to_string();
    if s.starts_with("```") {
        if let Some(nl) = s.find('\n') {
            s = s[nl + 1..].to_string();
        }
        if let Some(pos) = s.rfind("```") {
            s.truncate(pos);
        }
        s = s.trim().to_string();
    }
    if let Some(v) = parse_json_lenient(&s) {
        return Ok(v);
    }
    // find first { or [ and matching last } or ]
    let obj_start = s.find('{');
    let arr_start = s.find('[');
    let (start, close) = match (obj_start, arr_start) {
        (Some(o), Some(a)) if a < o => (a, ']'),
        (Some(o), _) => (o, '}'),
        (None, Some(a)) => (a, ']'),
        _ => bail!("no JSON found in AI response"),
    };
    let end = s
        .rfind(close)
        .ok_or_else(|| anyhow!("unterminated JSON in AI response"))?;
    if end <= start {
        bail!("invalid JSON span in AI response");
    }
    let slice = &s[start..=end];
    parse_json_lenient(slice).ok_or_else(|| {
        anyhow!(
            "invalid JSON from AI: {}",
            slice.chars().take(160).collect::<String>()
        )
    })
}

/// Parse JSON, tolerating models that use Persian guillemets «...» or curly quotes instead of
/// ASCII double quotes (e.g. `[«سلام»]` → `["سلام"]`). Only applied when strict parsing fails.
fn parse_json_lenient(slice: &str) -> Option<Value> {
    if let Ok(v) = serde_json::from_str::<Value>(slice) {
        return Some(v);
    }
    let mut fixed = String::with_capacity(slice.len());
    let mut in_ascii_string = false;
    let mut escaped = false;
    for c in slice.chars() {
        if in_ascii_string {
            fixed.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_ascii_string = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_ascii_string = true;
                fixed.push('"');
            }
            '«' | '»' | '“' | '”' => fixed.push('"'),
            '‘' | '’' => fixed.push('\''),
            _ => fixed.push(c),
        }
    }
    serde_json::from_str::<Value>(&fixed).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extracts_json_from_fence_and_prose() {
        let v = extract_json("```json\n{\"a\": 1}\n```").unwrap();
        assert_eq!(v["a"], 1);
        let v2 = extract_json("Here you go: [1, 2, 3] thanks").unwrap();
        assert_eq!(v2.as_array().unwrap().len(), 3);
        assert!(extract_json("no json here").is_err());
        // models sometimes wrap strings in Persian guillemets instead of JSON quotes
        let v3 = extract_json("[«گاردت رو پایین نیار!»]").unwrap();
        assert_eq!(v3[0], "گاردت رو پایین نیار!");
        // normal JSON strings containing guillemets are not altered
        let v4 = extract_json(r#"["سلام «دنیا»"]"#).unwrap();
        assert_eq!(v4[0], "سلام «دنیا»");
    }
}
