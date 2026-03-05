//! Qualex (QLX-GPT) completion tool.
//!
//! When the `[qualex]` config section is enabled, this tool is available. It logs in to the
//! Qualex backend (POST /login), obtains a JWT, then calls POST /completions with the user
//! message and returns the reply. Used for Telegram or other channels that should route
//! every message through Qualex.

use super::traits::{Tool, ToolResult};
use crate::config::QualexConfig;
use async_trait::async_trait;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

/// Tool that sends the user prompt to Qualex's completions API after obtaining a JWT via login.
pub struct QualexCompletionTool {
    config: Arc<QualexConfig>,
}

impl QualexCompletionTool {
    /// Create the tool from Qualex config. Call only when `config.enabled` is true and
    /// base_url, username, and password are set.
    pub fn new(config: QualexConfig) -> Self {
        Self {
            config: Arc::new(config),
        }
    }

    fn base_url(&self) -> anyhow::Result<&str> {
        self.config
            .base_url
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| anyhow::anyhow!("Qualex base_url is not configured. Set [qualex].base_url in config.toml"))
    }

    fn credentials(&self) -> anyhow::Result<(&str, &str)> {
        let username = self
            .config
            .username
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| anyhow::anyhow!("Qualex username is not configured. Set [qualex].username in config.toml"))?;
        let password = self
            .config
            .password
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| anyhow::anyhow!("Qualex password is not configured. Set [qualex].password in config.toml"))?;
        Ok((username, password))
    }

    async fn fetch_jwt(&self, client: &reqwest::Client) -> anyhow::Result<String> {
        let base = self.base_url()?.trim_end_matches('/');
        let url = format!("{base}/login");
        let (username, password) = self.credentials()?;
        let body = json!({ "username": username, "password": password });
        let resp = client
            .post(&url)
            .json(&body)
            .send()
            .await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            anyhow::bail!("Qualex login failed ({}): {}", status, text);
        }
        let json: serde_json::Value = resp.json().await?;
        let token = json
            .get("token")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("Qualex login response did not contain 'token'"))?;
        Ok(token.to_string())
    }

    async fn completions(
        &self,
        client: &reqwest::Client,
        jwt: &str,
        prompt: &str,
        system_prompt: Option<&str>,
    ) -> anyhow::Result<String> {
        let base = self.base_url()?.trim_end_matches('/');
        let url = format!("{base}/completions");
        let mut body = json!({
            "prompt": prompt,
            "stream": false,
            "include_sources": false,
        });
        if let Some(sp) = system_prompt {
            body["system_prompt"] = json!(sp);
        }
        let resp = client
            .post(&url)
            .header("Authorization", format!("Bearer {}", jwt))
            .json(&body)
            .send()
            .await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            anyhow::bail!("Qualex completions failed ({}): {}", status, text);
        }
        let json: serde_json::Value = resp.json().await?;
        // Qualex returns OpenAI-style: choices[0].message.content or similar
        let content = json
            .get("choices")
            .and_then(|c| c.get(0))
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(serde_json::Value::as_str)
            .or_else(|| json.get("choices").and_then(|c| c.get(0)).and_then(|c| c.get("content")).and_then(serde_json::Value::as_str))
            .unwrap_or("")
            .to_string();
        Ok(content)
    }
}

#[async_trait]
impl Tool for QualexCompletionTool {
    fn name(&self) -> &str {
        "qualex_completion"
    }

    fn description(&self) -> &str {
        "Send the user's message to Qualex (QLX-GPT) and return the AI reply. Use this when the user asks a question that should be answered by Qualex's codebase intelligence and RAG. Requires Qualex backend to be running and [qualex] configured in config.toml."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "prompt": {
                    "type": "string",
                    "description": "The user's message or question to send to Qualex"
                },
                "system_prompt": {
                    "type": "string",
                    "description": "Optional system prompt to influence how Qualex answers"
                }
            },
            "required": ["prompt"]
        })
    }

    async fn execute(&self, args: serde_json::Value) -> anyhow::Result<ToolResult> {
        let prompt = args
            .get("prompt")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string();
        if prompt.trim().is_empty() {
            return Ok(ToolResult {
                success: false,
                output: String::new(),
                error: Some("prompt is required and must be non-empty".to_string()),
            });
        }
        let system_prompt = args
            .get("system_prompt")
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.trim().is_empty());

        let timeout_secs = if self.config.timeout_secs == 0 {
            60
        } else {
            self.config.timeout_secs
        };
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(timeout_secs))
            .connect_timeout(Duration::from_secs(15))
            .build()?;

        let jwt = self.fetch_jwt(&client).await?;
        let content = self
            .completions(&client, &jwt, &prompt, system_prompt)
            .await?;

        Ok(ToolResult {
            success: true,
            output: content,
            error: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::QualexConfig;

    fn default_config() -> QualexConfig {
        QualexConfig {
            enabled: true,
            base_url: Some("http://localhost:3341".to_string()),
            username: Some("test_user".to_string()),
            password: Some("test_pass".to_string()),
            timeout_secs: 30,
            auto_start: false,
            start_command: None,
            working_dir: None,
        }
    }

    #[test]
    fn tool_name_is_qualex_completion() {
        let tool = QualexCompletionTool::new(default_config());
        assert_eq!(tool.name(), "qualex_completion");
    }

    #[test]
    fn parameters_schema_has_prompt_required() {
        let tool = QualexCompletionTool::new(default_config());
        let schema = tool.parameters_schema();
        assert_eq!(schema["type"], "object");
        let required = schema.get("required").and_then(|r| r.as_array()).unwrap();
        assert!(required.iter().any(|v| v == "prompt"));
        assert!(schema["properties"]["prompt"]["type"] == "string");
    }

    #[tokio::test]
    async fn execute_with_empty_prompt_returns_error_result() {
        let tool = QualexCompletionTool::new(default_config());
        let result = tool
            .execute(json!({ "prompt": "" }))
            .await
            .unwrap();
        assert!(!result.success);
        assert!(result.error.as_deref().unwrap().contains("prompt"));
    }

    #[tokio::test]
    async fn execute_with_missing_prompt_returns_error_result() {
        let tool = QualexCompletionTool::new(default_config());
        let result = tool.execute(json!({})).await.unwrap();
        assert!(!result.success);
        assert!(result.error.is_some());
    }

    #[tokio::test]
    async fn execute_with_valid_prompt_but_no_backend_fails_with_config_or_connection_error() {
        let config = QualexConfig {
            enabled: true,
            base_url: None,
            username: None,
            password: None,
            timeout_secs: 10,
            auto_start: false,
            start_command: None,
            working_dir: None,
        };
        let tool = QualexCompletionTool::new(config);
        let result = tool
            .execute(json!({ "prompt": "hello" }))
            .await;
        let err = result.unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("base_url") || msg.contains("not configured"),
            "expected config/connection error, got: {}",
            msg
        );
    }
}
