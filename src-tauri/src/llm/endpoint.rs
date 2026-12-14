use super::{anthropic, gemini, openai, split_query, LlmError, Protocol, Provider};

impl Provider {
    pub(crate) fn normalize_endpoint(&mut self) {
        self.base_url = self.base_url.trim().to_string();
        // Старые настройки содержат только baseUrl и protocol. Сохраняем прежний маршрут прокси.
        if self.endpoint.is_none() {
            if self.base_url.is_empty() {
                self.base_url = self.protocol.default_base_url().into();
            }
            let (base, query) = split_query(&self.base_url);
            let full = match self.protocol {
                Protocol::OpenAi => openai::endpoints(base).0,
                Protocol::Anthropic => anthropic::endpoints(base).0,
                Protocol::Gemini => format!(
                    "{}/models/{{model}}:generateContent",
                    gemini::api_root(base)
                ),
                Protocol::Responses => format!("{}/responses", base.trim_end_matches('/')),
            };
            let path = full.trim_end_matches('?');
            let suffix = [
                "/v1beta/models/{model}:generateContent",
                "/models/{model}:generateContent",
                "/v1/chat/completions",
                "/chat/completions",
                "/v1/messages",
                "/v1/responses",
                "/responses",
            ]
            .into_iter()
            .find(|suffix| path.ends_with(suffix))
            .unwrap_or("/v1/chat/completions");
            let root = path.strip_suffix(suffix).unwrap_or(base);
            self.base_url = if query.is_empty() {
                root.to_string()
            } else {
                format!("{root}?{query}")
            };
            self.endpoint = Some(suffix.to_string());
        }
        let endpoint = self.endpoint.as_deref().unwrap_or_default().trim();
        let path = split_query(endpoint).0.trim_end_matches('/');
        self.protocol = if path.ends_with("/responses") {
            Protocol::Responses
        } else if path.ends_with("/messages") {
            Protocol::Anthropic
        } else if path.ends_with(":generateContent") || path.ends_with(":streamGenerateContent") {
            Protocol::Gemini
        } else {
            Protocol::OpenAi
        };
        self.endpoint = Some(endpoint.to_string());
    }
}

fn invalid_address() -> LlmError {
    LlmError { message: "Проверьте адрес сервера и путь API. Эндпоинт должен начинаться с / и не содержать имя сервера.".into(), status: None }
}

fn join(provider: &Provider, models: bool) -> Result<String, LlmError> {
    let (base, base_query) = split_query(provider.base_url.trim());
    let (path, query) = split_query(provider.endpoint.as_deref().ok_or_else(invalid_address)?);
    let url = reqwest::Url::parse(base).map_err(|_| invalid_address())?;
    if !matches!(url.scheme(), "https" | "http")
        || url.host().is_none()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || !path.starts_with('/')
        || path.starts_with("//")
        || path.len() < 2
        || path.contains(['#', '\\'])
        || path.chars().any(char::is_whitespace)
        || query.contains('#')
    {
        return Err(invalid_address());
    }
    let mut root = base.trim_end_matches('/');
    // Адреса из документации часто уже включают путь вызова или версию API.
    for suffix in ["/chat/completions", "/responses", "/messages", "/models"] {
        if let Some(prefix) = root.strip_suffix(suffix) {
            if prefix.contains("://") {
                root = prefix;
            }
            break;
        }
    }
    for version in ["/v1", "/v1beta"] {
        if path
            .strip_prefix(version)
            .is_some_and(|tail| tail.starts_with('/'))
        {
            if let Some(prefix) = root.strip_suffix(version) {
                if prefix.contains("://") {
                    root = prefix;
                }
            }
        }
    }
    let mut result = if models {
        let path = path.trim_end_matches('/');
        let prefix = path
            .strip_suffix("/chat/completions")
            .or_else(|| path.rsplit_once("/models/").map(|(prefix, _)| prefix))
            .or_else(|| path.rsplit_once('/').map(|(prefix, _)| prefix))
            .unwrap_or_default();
        format!("{root}{prefix}/models")
    } else {
        format!("{root}{path}")
    };
    for param in [base_query, if models { "" } else { query }] {
        if !param.is_empty() {
            result.push(if result.contains('?') { '&' } else { '?' });
            result.push_str(param);
        }
    }
    Ok(result)
}

pub(super) fn endpoint_url(provider: &Provider) -> Result<String, LlmError> {
    join(provider, false)
}

pub(super) fn models_url(provider: &Provider) -> Result<String, LlmError> {
    join(provider, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_legacy_proxies_without_changing_request_paths() {
        for (protocol, base, expected) in [
            (
                Protocol::OpenAi,
                "https://proxy.test/api/v1/",
                "https://proxy.test/api/v1/chat/completions",
            ),
            (
                Protocol::OpenAi,
                "https://proxy.test/deployments/x?api-version=1",
                "https://proxy.test/deployments/x/chat/completions?api-version=1",
            ),
            (
                Protocol::Anthropic,
                "https://proxy.test/acme/v1",
                "https://proxy.test/acme/v1/messages",
            ),
            (
                Protocol::Gemini,
                "https://proxy.test",
                "https://proxy.test/v1beta/models/{model}:generateContent",
            ),
        ] {
            let mut p = Provider {
                protocol,
                base_url: base.into(),
                ..Default::default()
            };
            p.normalize_endpoint();
            p.normalize_endpoint();
            assert_eq!(endpoint_url(&p).unwrap(), expected);
            assert_eq!(p.protocol, protocol);
        }
    }

    #[test]
    fn custom_paths_and_versions() {
        let mut p = Provider::openai_named("Test", "https://proxy.test/api/v1?rev=2");
        p.endpoint = Some("/v1/responses?mode=a".into());
        p.normalize_endpoint();
        assert_eq!(p.protocol, Protocol::Responses);
        assert_eq!(
            endpoint_url(&p).unwrap(),
            "https://proxy.test/api/v1/responses?rev=2&mode=a"
        );
        assert_eq!(
            models_url(&p).unwrap(),
            "https://proxy.test/api/v1/models?rev=2"
        );
        p.endpoint = Some("/special/run".into());
        p.normalize_endpoint();
        assert_eq!(p.protocol, Protocol::OpenAi);
        assert_eq!(
            endpoint_url(&p).unwrap(),
            "https://proxy.test/api/v1/special/run?rev=2"
        );
        for invalid in ["", "//other.test", "https://other.test/path", "/bad path"] {
            p.endpoint = Some(invalid.into());
            assert!(endpoint_url(&p).is_err());
        }
    }
}
