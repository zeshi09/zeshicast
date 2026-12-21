//! Blocking HTTP calls for the AI and translate actions.

/// A request to a user-configured HTTP endpoint; the action layer carries it
/// and `execute_http_request` runs it.
#[derive(Debug, Clone)]
pub enum HttpRequest {
    Translate {
        endpoint: String,
        text: String,
        target: String,
        api_key: String,
    },
    LocalAiGenerate {
        endpoint: String,
        model: String,
        query: String,
    },
    AiChat {
        endpoint: String,
        model: String,
        query: String,
        api_key: String,
    },
}

/// Cap for a JSON body returned by a user-configured endpoint (N-7).
const MAX_HTTP_RESPONSE_BYTES: u64 = 4 * 1024 * 1024;

/// `endpoint` joined with `path` by one slash: a configured endpoint often
/// ends in `/`, and `…//translate` is a 404 on many servers.
fn endpoint_url(endpoint: &str, path: &str) -> String {
    format!("{}/{path}", endpoint.trim_end_matches('/'))
}

pub(crate) fn execute_http_request(request: &HttpRequest) -> Option<String> {
    match request {
        HttpRequest::Translate {
            endpoint,
            text,
            target,
            api_key,
        } => {
            let agent = ureq::AgentBuilder::new()
                .timeout(std::time::Duration::from_secs(5))
                .build();
            let body = serde_json::json!({
                "q": text,
                "source": "auto",
                "target": target,
                "api_key": api_key,
                "format": "text"
            });
            let resp = agent
                .post(&endpoint_url(endpoint, "translate"))
                .set("Content-Type", "application/json")
                .send_json(body)
                .ok()?;
            let value = crate::services::local_ai::read_json_body(resp, MAX_HTTP_RESPONSE_BYTES)?;
            value
                .get("translatedText")
                .and_then(|v| v.as_str())
                .map(str::to_string)
        }
        HttpRequest::AiChat {
            endpoint,
            model,
            query,
            api_key,
        } => {
            let agent = ureq::AgentBuilder::new()
                .timeout(std::time::Duration::from_secs(30))
                .build();
            let body = serde_json::json!({
                "model": model,
                "messages": [{"role": "user", "content": query}],
                "max_tokens": 500
            });
            let resp = agent
                .post(&endpoint_url(endpoint, "chat/completions"))
                .set("Content-Type", "application/json")
                .set("Authorization", &format!("Bearer {api_key}"))
                .send_json(body)
                .ok()?;
            let value = crate::services::local_ai::read_json_body(resp, MAX_HTTP_RESPONSE_BYTES)?;
            value
                .get("choices")
                .and_then(|v| v.get(0))
                .and_then(|v| v.get("message"))
                .and_then(|v| v.get("content"))
                .and_then(|v| v.as_str())
                .map(str::to_string)
        }
        HttpRequest::LocalAiGenerate {
            endpoint,
            model,
            query,
        } => crate::services::local_ai::ask_local_ai(
            &crate::services::local_ai::LocalAiConfig {
                endpoint: endpoint.clone(),
                model: model.clone(),
            },
            query,
        )
        .ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::endpoint_url;

    #[test]
    fn an_endpoint_and_its_path_meet_at_one_slash() {
        assert_eq!(
            endpoint_url("https://x/v1", "chat/completions"),
            "https://x/v1/chat/completions"
        );
        assert_eq!(
            endpoint_url("https://x/v1/", "chat/completions"),
            "https://x/v1/chat/completions"
        );
        assert_eq!(
            endpoint_url("http://t:5000/", "translate"),
            "http://t:5000/translate"
        );
    }
}
