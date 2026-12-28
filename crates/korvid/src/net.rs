//! Network capability and `fetch` transport (ADR 021). The prelude owns the
//! web types; Rust validates the request, enforces `[capabilities] net` at
//! request start and on every redirect hop, and runs the transport off the UI
//! thread.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;
use url::Url;

use crate::base64;
use crate::runner::NetCapability;

pub const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;
const MAX_REDIRECTS: usize = 10;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const READ_TIMEOUT: Duration = Duration::from_secs(60);

/// A single HTTP exchange handed to a [`NetTransport`]. Redirects are handled
/// by the network layer, never by the transport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// The result of one exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetResponse {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// A transport failure. Timeouts are distinct so the prelude can report them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetError {
    Timeout(String),
    Transport(String),
}

impl fmt::Display for NetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout(message) | Self::Transport(message) => formatter.write_str(message),
        }
    }
}

/// The blocking single-exchange transport boundary. Implementations run on a
/// background worker; tests and host plugins inject their own.
pub trait NetTransport: Send + Sync + 'static {
    fn send(&self, request: NetRequest) -> Result<NetResponse, NetError>;
}

pub(crate) fn default_transport() -> Arc<dyn NetTransport> {
    Arc::new(UreqTransport::new())
}

/// A host pattern is an exact hostname/IP or a leading `*.` wildcard; ports,
/// schemes, paths and whitespace are rejected.
pub(crate) fn is_valid_pattern(pattern: &str) -> bool {
    if pattern.is_empty() || pattern.trim() != pattern {
        return false;
    }
    let host = pattern.strip_prefix("*.").unwrap_or(pattern);
    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || host.contains('*')
        || host
            .chars()
            .any(|character| character.is_whitespace() || matches!(character, '/' | '\\' | '?' | '#' | '@'))
    {
        return false;
    }
    if host.starts_with('[') {
        return host.ends_with(']')
            && host[1..host.len() - 1]
                .chars()
                .all(|character| character.is_ascii_hexdigit() || matches!(character, ':' | '.'));
    }
    !host.contains(':')
}

pub(crate) fn host_allowed(capability: &NetCapability, host: &str) -> bool {
    match capability {
        NetCapability::Disabled => false,
        NetCapability::Unrestricted => true,
        NetCapability::AllowList(patterns) => {
            let host = host.to_ascii_lowercase();
            patterns.iter().any(|pattern| {
                let pattern = pattern.to_ascii_lowercase();
                if let Some(suffix) = pattern.strip_prefix("*.") {
                    host == suffix || host.ends_with(&format!(".{suffix}"))
                } else {
                    host == pattern
                }
            })
        }
    }
}

/// Check the capability and URL scheme for a destination (ADR 021). Returned
/// messages are user-facing `TypeError` messages.
pub(crate) fn authorize_url(capability: &NetCapability, url: &Url) -> Result<(), String> {
    if matches!(capability, NetCapability::Disabled) {
        return Err("korvid: network access is disabled: set `[capabilities] net` in korvid.toml".to_owned());
    }
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!(
            "korvid: fetch only supports http and https URLs (got `{}`)",
            url.scheme()
        ));
    }
    let host = url
        .host_str()
        .ok_or_else(|| format!("korvid: fetch URL `{url}` has no host"))?;
    if !host_allowed(capability, host) {
        return Err(format!(
            "korvid: network access to `{host}` is not allowed by [capabilities] net"
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RedirectMode {
    Follow,
    Error,
    Manual,
}

#[derive(Debug)]
pub(crate) struct FetchRequest {
    method: String,
    pub(crate) url: Url,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    redirect: RedirectMode,
}

#[derive(Deserialize)]
struct FetchRequestJson {
    method: String,
    url: String,
    #[serde(default)]
    headers: Vec<(String, String)>,
    #[serde(default)]
    body: String,
    #[serde(default = "default_redirect")]
    redirect: String,
}

fn default_redirect() -> String {
    "follow".to_owned()
}

pub(crate) fn parse_request(json_text: &str) -> Result<FetchRequest, String> {
    let parsed: FetchRequestJson =
        serde_json::from_str(json_text).map_err(|error| format!("fetch: invalid request: {error}"))?;
    let method = parse_method(&parsed.method)?;
    let url = Url::parse(&parsed.url).map_err(|error| format!("fetch: invalid URL `{}`: {error}", parsed.url))?;
    let mut headers = Vec::with_capacity(parsed.headers.len());
    for (name, value) in parsed.headers {
        let header_name = ureq::http::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| format!("fetch: invalid header name `{name}`"))?;
        let header_value = ureq::http::header::HeaderValue::from_str(&value)
            .map_err(|_| format!("fetch: invalid value for header `{name}`"))?;
        let value_text = header_value
            .to_str()
            .map_err(|_| format!("fetch: invalid value for header `{name}`"))?;
        headers.push((header_name.as_str().to_owned(), value_text.to_owned()));
    }
    let body = if parsed.body.is_empty() {
        Vec::new()
    } else {
        let max_encoded = MAX_BODY_BYTES.div_ceil(3) * 4;
        if parsed.body.len() > max_encoded {
            return Err(format!("fetch: request body exceeds {MAX_BODY_BYTES} bytes"));
        }
        let decoded = base64::decode(&parsed.body).map_err(|error| format!("fetch: invalid request body: {error}"))?;
        if decoded.len() > MAX_BODY_BYTES {
            return Err(format!("fetch: request body exceeds {MAX_BODY_BYTES} bytes"));
        }
        decoded
    };
    if matches!(method.as_str(), "GET" | "HEAD") && !body.is_empty() {
        return Err("fetch: a GET or HEAD request must not have a body".to_owned());
    }
    let redirect = match parsed.redirect.as_str() {
        "follow" => RedirectMode::Follow,
        "error" => RedirectMode::Error,
        "manual" => RedirectMode::Manual,
        other => return Err(format!("fetch: unsupported redirect mode `{other}`")),
    };
    Ok(FetchRequest {
        method,
        url,
        headers,
        body,
        redirect,
    })
}

fn parse_method(text: &str) -> Result<String, String> {
    let method =
        ureq::http::Method::from_bytes(text.as_bytes()).map_err(|_| format!("fetch: invalid HTTP method `{text}`"))?;
    if matches!(method, ureq::http::Method::CONNECT | ureq::http::Method::TRACE) || method.as_str() == "TRACK" {
        return Err(format!("fetch: method `{text}` is not allowed"));
    }
    Ok(method.as_str().to_owned())
}

struct FetchResponse {
    status: u16,
    status_text: String,
    url: String,
    redirected: bool,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

struct FetchFailure {
    kind: &'static str,
    message: String,
}

impl FetchFailure {
    fn new(kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

pub(crate) struct FetchJob {
    pub id: u64,
    pub request: FetchRequest,
}

pub(crate) struct FetchOutcome {
    pub id: u64,
    pub result_json: String,
}

pub(crate) fn failure_outcome(id: u64, message: &str) -> FetchOutcome {
    let value = json!({"error": {"kind": "network", "message": message}});
    FetchOutcome {
        id,
        result_json: serde_json::to_string(&value)
            .unwrap_or_else(|_| r#"{"error":{"kind":"network","message":"fetch failed"}}"#.to_owned()),
    }
}

/// Run one fetch request, following redirects with capability checks on each
/// hop, and encode the JSON the prelude settles its promise with.
pub(crate) fn execute_fetch(
    transport: &Arc<dyn NetTransport>,
    capability: &NetCapability,
    id: u64,
    request: FetchRequest,
) -> FetchOutcome {
    let result = execute_inner(transport.as_ref(), capability, request);
    let value = match result {
        Ok(response) => json!({
            "status": response.status,
            "statusText": response.status_text,
            "url": response.url,
            "redirected": response.redirected,
            "headers": response.headers,
            "body": base64::encode(&response.body),
        }),
        Err(failure) => json!({
            "error": {
                "kind": failure.kind,
                "message": failure.message,
            }
        }),
    };
    let result_json = serde_json::to_string(&value)
        .unwrap_or_else(|_| r#"{"error":{"kind":"network","message":"fetch failed"}}"#.to_owned());
    FetchOutcome { id, result_json }
}

fn execute_inner(
    transport: &dyn NetTransport,
    capability: &NetCapability,
    request: FetchRequest,
) -> Result<FetchResponse, FetchFailure> {
    let mut method = request.method;
    let mut url = request.url;
    let mut headers = request.headers;
    let mut body = request.body;
    let mut redirected = false;
    for hop in 0..=MAX_REDIRECTS {
        authorize_url(capability, &url).map_err(|message| FetchFailure::new("capability", message))?;
        let response = transport
            .send(NetRequest {
                method: method.clone(),
                url: url.to_string(),
                headers: headers.clone(),
                body: body.clone(),
            })
            .map_err(|error| match error {
                NetError::Timeout(message) => FetchFailure::new("timeout", format!("fetch failed: {message}")),
                NetError::Transport(message) => FetchFailure::new("network", format!("fetch failed: {message}")),
            })?;
        if response.body.len() > MAX_BODY_BYTES {
            return Err(FetchFailure::new(
                "network",
                format!("fetch failed: response body exceeds {MAX_BODY_BYTES} bytes"),
            ));
        }
        let location = if matches!(response.status, 301 | 302 | 303 | 307 | 308) {
            response
                .headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("location"))
                .map(|(_, value)| value.clone())
        } else {
            None
        };
        let Some(location) = location else {
            return Ok(FetchResponse {
                status: response.status,
                status_text: response.status_text,
                url: url.to_string(),
                redirected,
                headers: response.headers,
                body: response.body,
            });
        };
        match request.redirect {
            RedirectMode::Manual => {
                return Ok(FetchResponse {
                    status: response.status,
                    status_text: response.status_text,
                    url: url.to_string(),
                    redirected,
                    headers: response.headers,
                    body: response.body,
                });
            }
            RedirectMode::Error => {
                return Err(FetchFailure::new(
                    "network",
                    "fetch failed: redirect not allowed by the request",
                ));
            }
            RedirectMode::Follow => {
                if hop == MAX_REDIRECTS {
                    return Err(FetchFailure::new("network", "fetch failed: too many redirects"));
                }
                let next = url.join(&location).map_err(|error| {
                    FetchFailure::new(
                        "network",
                        format!("fetch failed: invalid redirect `{location}`: {error}"),
                    )
                })?;
                let status = response.status;
                if (matches!(status, 301 | 302) && method == "POST") || (status == 303 && method != "HEAD") {
                    method = "GET".to_owned();
                    body.clear();
                    headers.retain(|(name, _)| !name.to_ascii_lowercase().starts_with("content-"));
                }
                url = next;
                redirected = true;
            }
        }
    }
    Err(FetchFailure::new("network", "fetch failed: too many redirects"))
}

struct UreqTransport {
    agent: ureq::Agent,
}

impl UreqTransport {
    fn new() -> Self {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_per_read(Some(READ_TIMEOUT))
            .build();
        Self {
            agent: config.new_agent(),
        }
    }
}

impl NetTransport for UreqTransport {
    fn send(&self, request: NetRequest) -> Result<NetResponse, NetError> {
        let mut builder = ureq::http::Request::builder()
            .method(request.method.as_str())
            .uri(request.url.as_str());
        for (name, value) in &request.headers {
            let header_name = ureq::http::header::HeaderName::from_bytes(name.as_bytes())
                .map_err(|error| NetError::Transport(format!("invalid header name `{name}`: {error}")))?;
            let header_value = ureq::http::header::HeaderValue::from_str(value)
                .map_err(|error| NetError::Transport(format!("invalid value for header `{name}`: {error}")))?;
            builder = builder.header(header_name, header_value);
        }
        let result = if request.body.is_empty() {
            let http_request = builder
                .body(())
                .map_err(|error| NetError::Transport(error.to_string()))?;
            self.agent.run(http_request)
        } else {
            let http_request = builder
                .body(request.body)
                .map_err(|error| NetError::Transport(error.to_string()))?;
            self.agent.run(http_request)
        };
        let response = result.map_err(map_ureq_error)?;
        let status = response.status().as_u16();
        let status_text = response.status().canonical_reason().unwrap_or("").to_owned();
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_owned(),
                    String::from_utf8_lossy(value.as_bytes()).into_owned(),
                )
            })
            .collect();
        let mut body = response.into_body();
        let bytes = body
            .with_config()
            .limit(MAX_BODY_BYTES as u64)
            .read_to_vec()
            .map_err(map_ureq_error)?;
        Ok(NetResponse {
            status,
            status_text,
            headers,
            body: bytes,
        })
    }
}

fn map_ureq_error(error: ureq::Error) -> NetError {
    let message = error.to_string();
    match error {
        ureq::Error::Timeout(_) => NetError::Timeout(message),
        _ => NetError::Transport(message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_host_patterns() {
        for pattern in ["api.example.com", "localhost", "*.example.com", "127.0.0.1", "[::1]"] {
            assert!(is_valid_pattern(pattern), "{pattern} should be valid");
        }
        for pattern in [
            "",
            " ",
            "https://api.example.com",
            "api.example.com:443",
            "api.example.com/path",
            "*.example.com.",
            "*.example..com",
            "*.",
            "a*b.example.com",
            "api.example.com?x=1",
            "user@example.com",
        ] {
            assert!(!is_valid_pattern(pattern), "{pattern} should be invalid");
        }
    }

    #[test]
    fn matches_hosts_case_insensitively_and_with_wildcards() {
        let capability = NetCapability::AllowList(vec!["API.Example.com".to_owned(), "*.cdn.example.com".to_owned()]);
        assert!(host_allowed(&capability, "api.example.com"));
        assert!(host_allowed(&capability, "cdn.example.com"));
        assert!(host_allowed(&capability, "img.cdn.example.com"));
        assert!(!host_allowed(&capability, "evil.example.com"));
        assert!(!host_allowed(&capability, "cdn.example.com.evil.test"));
        assert!(host_allowed(&NetCapability::Unrestricted, "anything.test"));
        assert!(!host_allowed(&NetCapability::Disabled, "anything.test"));
    }

    #[test]
    fn authorizes_schemes_and_hosts() {
        let url = |text: &str| Url::parse(text).unwrap_or_else(|error| panic!("{text}: {error}"));
        let restricted = NetCapability::AllowList(vec!["api.example.com".to_owned()]);
        assert!(authorize_url(&restricted, &url("https://api.example.com/v1")).is_ok());
        let denied = match authorize_url(&restricted, &url("https://evil.example/v1")) {
            Ok(()) => panic!("a disallowed host must be rejected"),
            Err(error) => error,
        };
        assert!(denied.contains("evil.example"), "{denied}");
        let scheme = match authorize_url(&NetCapability::Unrestricted, &url("file:///etc/passwd")) {
            Ok(()) => panic!("a non-http scheme must be rejected"),
            Err(error) => error,
        };
        assert!(scheme.contains("http and https"), "{scheme}");
        let disabled = match authorize_url(&NetCapability::Disabled, &url("https://api.example.com")) {
            Ok(()) => panic!("disabled network must be rejected"),
            Err(error) => error,
        };
        assert!(disabled.contains("disabled"), "{disabled}");
    }

    #[test]
    fn parses_methods_headers_body_and_redirects() {
        let request = parse_request(
            r#"{"method":"POST","url":"https://api.example.com/v1","headers":[["x-test","value"]],"body":"aGVsbG8=","redirect":"follow"}"#,
        )
        .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(request.method, "POST");
        assert_eq!(request.url.as_str(), "https://api.example.com/v1");
        assert_eq!(request.headers, vec![("x-test".to_owned(), "value".to_owned())]);
        assert_eq!(request.body, b"hello");
        assert_eq!(request.redirect, RedirectMode::Follow);

        assert!(parse_request(r#"{"method":"CONNECT","url":"https://api.example.com"}"#).is_err());
        assert!(parse_request(r#"{"method":"GET","url":"https://api.example.com","body":"aGk="}"#).is_err());
        assert!(parse_request(r#"{"method":"GET","url":"not a url"}"#).is_err());
        assert!(parse_request(r#"{"method":"GET","url":"https://api.example.com","redirect":"sideways"}"#).is_err());
        assert!(
            parse_request(r#"{"method":"GET","url":"https://api.example.com","headers":[["bad header","x"]]}"#)
                .is_err()
        );
    }
}
