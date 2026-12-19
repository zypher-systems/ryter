//! Live HTTP provider.

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::time::Duration;

use crate::config::ConnectionConfig;
use crate::error::{Error, Result};
use crate::llm::parse::Backend;
use crate::llm::{
    CompletionRequest, DeltaStream, MessagesBlock, ModelInfo, Provider, StreamDelta, ToolSpec,
    backend_for,
};

/// How long to wait for the connection itself.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// Idle bound for a local model server, which may load weights first.
const LOCAL_IDLE_TIMEOUT: Duration = Duration::from_secs(600);
/// How long a stream may go silent before it is considered dead.
const IDLE_TIMEOUT: Duration = Duration::from_secs(120);
/// Longest a stream may go without a real delta. Keep-alive comments
/// (OpenRouter's `: OPENROUTER PROCESSING`, Anthropic's `ping`) reset the
/// socket's read timeout, so a request stuck in a provider's queue never
/// tripped it and the turn spun for good. Long enough for a model that
/// reasons silently.
const STALL_TIMEOUT: Duration = Duration::from_secs(300);
/// The same bound for a local server, which may load a model first.
const LOCAL_STALL_TIMEOUT: Duration = Duration::from_secs(900);
/// Attempts after the first for a retryable failure.
const MAX_RETRIES: u32 = 3;
/// First backoff step; doubles per attempt.
const BACKOFF_BASE: Duration = Duration::from_millis(500);
/// Ceiling on one backoff wait.
const BACKOFF_CAP: Duration = Duration::from_secs(20);
/// How long a crew run waits to learn which seats the account refuses
/// before it starts anyway. Both lists come back in well under a second.
const REFUSED_TIMEOUT: Duration = Duration::from_secs(15);

/// Statuses worth trying again: rate limits, overload, and gateway noise.
/// A 400 or 401 will not change on a second attempt.
fn is_retryable_status(code: u16) -> bool {
    matches!(code, 408 | 425 | 429 | 500 | 502 | 503 | 504 | 529)
}

/// Transport failures that are worth another attempt.
fn is_retryable_error(e: &reqwest::Error) -> bool {
    e.is_timeout() || e.is_connect() || e.is_request()
}

/// `Retry-After` in seconds, when the provider sent one.
fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let v = headers.get("retry-after")?.to_str().ok()?;
    v.trim()
        .parse::<u64>()
        .ok()
        .map(|s| Duration::from_secs(s.min(BACKOFF_CAP.as_secs())))
}

/// Exponential backoff with a little jitter, so parallel specialists that hit
/// the same rate limit do not retry in lockstep.
fn backoff(attempt: u32) -> Duration {
    let step = BACKOFF_BASE
        .saturating_mul(1u32 << attempt.min(5))
        .min(BACKOFF_CAP);
    let jitter = Duration::from_millis(u64::from(jitter_ms()));
    step.saturating_add(jitter)
}

/// Cheap jitter source; avoids taking a dependency on `rand` for 250ms.
fn jitter_ms() -> u16 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    (nanos % 250) as u16
}

/// A provider's client, with the network settings (`crate::net`). A
/// streamed turn has no useful total deadline: a long agentic turn is
/// legitimate, a stalled socket is not. Bound the gap between chunks
/// instead of the whole request.
///
/// A client the settings can't build is an error each request says, never
/// a plain client in its place: that one would send the key past the
/// proxy setting and the CA file.
fn build_client(idle: Duration) -> std::result::Result<reqwest::Client, String> {
    crate::net::client()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(idle)
        .build()
        .map_err(|e| crate::net::describe(&e))
}

/// reqwest-backed provider for SpaceXSI, OpenRouter, and generic endpoints.
pub struct HttpProvider {
    /// The client, and the network settings' generation it was built in
    /// (`crate::net::generation`): a CA file or proxy set since makes a
    /// new one before the next request.
    client: std::sync::Mutex<(u64, std::result::Result<reqwest::Client, String>)>,
    /// The gap allowed between streamed chunks.
    idle: Duration,
    base_url: String,
    api_key: String,
    backend: Backend,
    kind: String,
    http_referer: Option<String>,
    x_title: Option<String>,
    /// OpenRouter's `provider` object, from the connection's `[routing]`.
    routing: Option<Value>,
    /// The connection, when it may be a local runtime worth asking for its
    /// models' real windows ([`crate::llm::runtime`]).
    local: Option<ConnectionConfig>,
    #[cfg(test)]
    tap: Option<Tap>,
}

/// The bytes of each streamed reply as the provider sent them, one entry per
/// request: what a provider proof keeps. Test builds only, so no release can
/// write a reply to disk.
#[cfg(test)]
pub(crate) type Tap = std::sync::Arc<std::sync::Mutex<Vec<Vec<u8>>>>;

impl HttpProvider {
    /// New client. Does not touch the network until `stream` / `list_models`.
    pub fn new(conn: &ConnectionConfig, api_key: String) -> Self {
        let mut base_url = conn.base_url.trim_end_matches('/').to_string();
        // Connections saved from the old Anthropic template lack `/v1`, and
        // `{base}/messages` then 404s.
        if base_url == "https://api.anthropic.com" {
            base_url.push_str("/v1");
        }
        // A local server may spend minutes loading a model before its first
        // token; the idle bound is for dead sockets, not cold starts.
        let idle = if conn.is_local() {
            LOCAL_IDLE_TIMEOUT
        } else {
            IDLE_TIMEOUT
        };
        Self {
            client: std::sync::Mutex::new((crate::net::generation(), build_client(idle))),
            idle,
            base_url,
            api_key,
            backend: backend_for(conn),
            kind: conn.kind.clone(),
            http_referer: conn.http_referer.clone(),
            x_title: conn.x_title.clone(),
            routing: conn
                .routing
                .as_ref()
                .filter(|_| conn.is_openrouter())
                .and_then(|r| r.provider_object()),
            local: crate::llm::runtime::may_be_local(conn).then(|| conn.clone()),
            #[cfg(test)]
            tap: None,
        }
    }

    /// The client, made again when the network settings changed since.
    fn client(&self) -> Result<reqwest::Client> {
        let now = crate::net::generation();
        let mut held = self
            .client
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if held.0 != now {
            *held = (now, build_client(self.idle));
        }
        held.1
            .clone()
            .map_err(|e| Error::Provider(format!("the HTTP client could not be built: {e}")))
    }

    /// Keep every streamed reply's bytes in `tap`.
    #[cfg(test)]
    pub(crate) fn tapped(mut self, tap: Tap) -> Self {
        self.tap = Some(tap);
        self
    }

    #[cfg(test)]
    fn tapping<S>(
        &self,
        bytes: S,
    ) -> impl Stream<Item = reqwest::Result<Bytes>> + Send + Unpin + use<S>
    where
        S: Stream<Item = reqwest::Result<Bytes>> + Send + Unpin,
    {
        let tap = self.tap.clone();
        let reply = tap.as_ref().map(|t| {
            let mut replies = t.lock().unwrap();
            replies.push(Vec::new());
            replies.len() - 1
        });
        bytes.inspect(move |chunk| {
            if let (Some(tap), Some(reply), Ok(chunk)) = (&tap, reply, chunk) {
                tap.lock().unwrap()[reply].extend_from_slice(chunk);
            }
        })
    }

    fn headers(&self) -> Result<HeaderMap> {
        let mut h = HeaderMap::new();
        h.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        match self.backend {
            Backend::Messages => {
                let key = HeaderValue::from_str(&self.api_key)
                    .map_err(|e| Error::Provider(e.to_string()))?;
                h.insert("x-api-key", key);
                h.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
            }
            // A keyless local server gets no Authorization header rather than
            // an empty `Bearer `, which some servers reject.
            _ if self.api_key.is_empty() => {}
            _ => {
                let auth = format!("Bearer {}", self.api_key);
                h.insert(
                    AUTHORIZATION,
                    HeaderValue::from_str(&auth).map_err(|e| Error::Provider(e.to_string()))?,
                );
            }
        }
        if self.kind == "openrouter" {
            if let Some(r) = &self.http_referer {
                if let Ok(v) = HeaderValue::from_str(r) {
                    h.insert("HTTP-Referer", v);
                }
            }
            if let Some(t) = &self.x_title {
                if let Ok(v) = HeaderValue::from_str(t) {
                    h.insert("X-Title", v.clone());
                    h.insert("X-OpenRouter-Title", v);
                }
            }
        }
        Ok(h)
    }

    fn endpoint(&self) -> String {
        match self.backend {
            Backend::Responses => format!("{}/responses", self.base_url),
            Backend::Messages => format!("{}/messages", self.base_url),
            Backend::ChatCompletions => format!("{}/chat/completions", self.base_url),
        }
    }

    fn is_openrouter(&self) -> bool {
        self.kind == "openrouter" || is_openrouter(&self.base_url)
    }

    /// The wire this connection is sent an effort and a cache key on.
    fn wire(&self) -> crate::llm::effort::Wire {
        let backend = match self.backend {
            Backend::Messages => "messages",
            Backend::Responses => "responses",
            Backend::ChatCompletions => "chat_completions",
        };
        crate::llm::effort::Wire::from_parts(&self.kind, backend, &self.base_url)
    }

    pub(crate) fn body(&self, req: &CompletionRequest) -> Value {
        use crate::llm::effort::{Level, Wire};
        let mut body = match self.backend {
            Backend::ChatCompletions => chat_body(req, self.is_openrouter()),
            Backend::Responses => responses_body(req),
            Backend::Messages => messages_body(req),
        };
        let wire = self.wire();
        // The level as this model takes it: one set for every model (a
        // mode's) can name one this model lacks, and an unknown field or
        // value can be a 400. A wire that takes none is sent none.
        let level = req
            .reasoning
            .as_deref()
            .and_then(Level::parse)
            .and_then(|l| {
                crate::llm::effort::fit(
                    l,
                    &crate::llm::effort::levels_on(wire, &req.model, req.reasons),
                )
            });
        match (wire, level) {
            // OpenRouter normalizes one reasoning setting across its models,
            // and OpenAI's Responses API takes the same field.
            (Wire::OpenRouter | Wire::OpenAi { responses: true }, Some(level)) => {
                body["reasoning"] = json!({ "effort": level.as_str() });
            }
            (Wire::OpenAi { responses: false }, Some(level)) => {
                body["reasoning_effort"] = json!(level.as_str());
            }
            // Direct Anthropic Messages: turn the same effort knob into
            // extended thinking. Without this, thinking stays off and there
            // is nothing to echo after a tool call. Claude 4.6 and later
            // take the effort as such, with adaptive thinking; a token
            // budget is a 400 there. `none` leaves thinking out.
            (Wire::Anthropic, Some(level)) if level != Level::None => {
                if adaptive_thinking(&req.model) {
                    body["thinking"] = json!({ "type": "adaptive" });
                    body["output_config"] = json!({ "effort": level.as_str() });
                } else if let Some(thinking) = anthropic_thinking(level, req.max_tokens) {
                    body["thinking"] = thinking;
                }
            }
            _ => {}
        }
        // OpenAI routes a request by its prefix and this key: the session's
        // calls go where its prefix is cached. Other servers may refuse a
        // field they don't know, so only OpenAI's own API is sent it.
        if let (Wire::OpenAi { .. }, Some(key)) = (wire, &req.cache_key) {
            body["prompt_cache_key"] = json!(key);
        }
        // Which host serves the model is the user's choice on OpenRouter;
        // without one, OpenRouter's own, which is not the cheapest.
        if let Some(routing) = &self.routing {
            body["provider"] = routing.clone();
        }
        body
    }

    /// How long this connection's cache keeps `model`'s prefix, when Ryter
    /// marks it and knows: Anthropic's Messages, and Claude through
    /// OpenRouter. `None` elsewhere: there is nothing to keep warm.
    fn marked_ttl(&self, req: &CompletionRequest) -> Option<std::time::Duration> {
        let marks = self.backend == Backend::Messages
            || (self.backend == Backend::ChatCompletions
                && self.is_openrouter()
                && wants_cache_marks(&req.model));
        marks.then(|| req.cache_ttl.duration())
    }

    /// The keep-warm request: [`Self::body`] answered whole, not streamed,
    /// with no room to answer. Anthropic takes `max_tokens: 0` (prefill
    /// only: a cache read, no output billed) but not with budget thinking,
    /// which is left out. OpenRouter is asked for one token.
    fn warm_body(&self, req: &CompletionRequest) -> Value {
        let mut body = self.body(req);
        body["stream"] = json!(false);
        if let Some(o) = body.as_object_mut() {
            o.remove("stream_options");
        }
        match self.backend {
            Backend::Messages => {
                body["max_tokens"] = json!(0);
                if body["thinking"]["type"] == "enabled" {
                    if let Some(o) = body.as_object_mut() {
                        o.remove("thinking");
                    }
                }
            }
            _ => body["max_tokens"] = json!(1),
        }
        body
    }

    /// Send the keep-warm request and read its usage and cost.
    async fn send_warm(&self, req: &CompletionRequest) -> Result<crate::llm::Warmed> {
        let resp = self
            .client()?
            .post(self.endpoint())
            .headers(self.headers()?)
            .json(&self.warm_body(req))
            .send()
            .await
            .map_err(|e| Error::Provider(crate::net::describe(&e)))?;
        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|e| Error::Provider(e.to_string()))?;
        if !status.is_success() {
            return Err(Error::Provider(format!(
                "http {status}: {}",
                body_said(&text)
            )));
        }
        let v: Value =
            serde_json::from_str(&text).map_err(|e| Error::Provider(format!("warm: {e}")))?;
        Ok(crate::llm::Warmed {
            usage: crate::llm::parse::usage_from(&v["usage"]),
            reported_cost: crate::llm::parse::reported_cost(&v),
            host: v
                .get("provider")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    }
}

#[async_trait]
impl Provider for HttpProvider {
    fn warm_ttl(&self, req: &CompletionRequest) -> Option<std::time::Duration> {
        self.marked_ttl(req)
    }

    async fn warm(&self, req: CompletionRequest) -> Result<crate::llm::Warmed> {
        if self.marked_ttl(&req).is_none() {
            return Err(Error::Provider(
                "this connection's cache is not one Ryter keeps warm".into(),
            ));
        }
        self.send_warm(&req).await
    }

    fn takes(&self) -> crate::media::Takes {
        match self.backend {
            Backend::Messages => crate::media::Takes::MESSAGES,
            Backend::ChatCompletions => crate::media::Takes::CHAT,
            // Gated on #134's provider proof: no key has proved the wire's
            // image parts yet.
            Backend::Responses => crate::media::Takes::RESPONSES,
        }
    }

    async fn stream(&self, req: CompletionRequest) -> Result<DeltaStream> {
        let headers = self.headers()?;
        let body = self.body(&req);
        let mut last = String::new();
        // Only the opening request is retried. Once deltas have been handed to
        // the caller, a retry would duplicate text they already have.
        for attempt in 0..=MAX_RETRIES {
            if attempt > 0 {
                tokio::time::sleep(backoff(attempt - 1)).await;
            }
            // The time to first token starts here, after any retry's wait.
            crate::llm::mark_sent();
            let sent = self
                .client()?
                .post(self.endpoint())
                .headers(headers.clone())
                .json(&body)
                .send()
                .await;
            let resp = match sent {
                Ok(r) => r,
                // A local server that refuses the connection is not running, and
                // will not be in three seconds: fail at once, and say so.
                Err(e) if e.is_connect() && self.kind == "local" => {
                    return Err(Error::Provider(format!(
                        "could not reach the local model server at {} — is it running? ({e})",
                        self.base_url
                    )));
                }
                Err(e) if is_retryable_error(&e) && attempt < MAX_RETRIES => {
                    last = crate::net::describe(&e);
                    continue;
                }
                // The cause too: a certificate a network's TLS inspection
                // signed, or a proxy that refused, is said by name.
                Err(e) => return Err(Error::Provider(crate::net::describe(&e))),
            };
            let status = resp.status();
            if status.is_success() {
                let stall = if self.kind == "local" {
                    LOCAL_STALL_TIMEOUT
                } else {
                    STALL_TIMEOUT
                };
                let bytes = resp.bytes_stream();
                #[cfg(test)]
                let bytes = self.tapping(bytes);
                return Ok(Box::pin(sse_delta_stream(self.backend, bytes, stall)));
            }
            let wait = retry_after(resp.headers());
            let text = resp.text().await.unwrap_or_default();
            // A refusal of the connection's own routing is said in those
            // terms, not as a page of OpenRouter's funnel.
            if self.routing.is_some() {
                if let Some(why) = routing_refusal(&text) {
                    return Err(Error::Provider(why));
                }
            }
            last = format!("http {status}: {}", body_said(&text));
            if !is_retryable_status(status.as_u16()) || attempt == MAX_RETRIES {
                return Err(Error::Provider(last));
            }
            if let Some(w) = wait {
                tokio::time::sleep(w).await;
            }
        }
        Err(Error::Provider(format!(
            "{last} (after {MAX_RETRIES} retries)"
        )))
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>> {
        if !is_openrouter(&self.base_url) {
            let mut models = self
                .get_models(&format!("{}/models", self.base_url))
                .await?;
            // A local runtime's list names its models and nothing more: its
            // own API says the window it really runs each at.
            if let Some(conn) = &self.local {
                crate::llm::runtime::inspect(conn, &self.api_key, &mut models).await;
            }
            return Ok(models);
        }
        // The account's own list leaves out what its privacy settings (zero
        // data retention), provider rules, and guardrails refuse. From the
        // whole catalog such a model could be picked for a seat and fail on
        // its first request, after the other seats had been paid. That list
        // ignores `supported_parameters`, so tools are filtered here.
        match self.get_models(&account_models_url(&self.base_url)).await {
            Ok(models) => Ok(models
                .into_iter()
                .filter(|m| m.tools == Some(true))
                .collect()),
            Err(_) => self.get_models(&tool_models_url(&self.base_url)).await,
        }
    }

    async fn refused(&self, models: &[String]) -> Vec<String> {
        if !is_openrouter(&self.base_url) || models.is_empty() {
            return Vec::new();
        }
        // In the catalog but not on the account's list: the account refuses
        // it. A model on neither (a typo, a routing suffix such as `:nitro`)
        // is left for its first request to explain.
        let (mine, all) = (
            account_models_url(&self.base_url),
            tool_models_url(&self.base_url),
        );
        let lists = futures_util::future::join(self.get_models(&mine), self.get_models(&all));
        let Ok((Ok(account), Ok(catalog))) = tokio::time::timeout(REFUSED_TIMEOUT, lists).await
        else {
            return Vec::new();
        };
        let has = |list: &[ModelInfo], id: &str| list.iter().any(|m| m.id == id);
        models
            .iter()
            .filter(|m| has(&catalog, m) && !has(&account, m))
            .cloned()
            .collect()
    }
}

impl HttpProvider {
    async fn get_models(&self, url: &str) -> Result<Vec<ModelInfo>> {
        let resp = self
            .client()?
            .get(url)
            .headers(self.headers()?)
            .send()
            .await
            .map_err(|e| Error::Provider(crate::net::describe(&e)))?;
        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|e| Error::Provider(e.to_string()))?;
        if !status.is_success() {
            return Err(Error::Provider(format!(
                "http {status}: {}",
                body_said(&text)
            )));
        }
        parse_models_json(&text)
    }
}

/// What a failed response's body says, fit for a line in the chat. JSON is
/// kept whole: what reads the error looks inside it (`{"error":{...}}`). A
/// web page, the kind a proxy or a server's default handler sends, is its
/// title, not its markup; other text is one line, cut short.
pub(crate) fn body_said(text: &str) -> String {
    const MAX: usize = 200;
    let t = text.trim();
    if t.is_empty() {
        return "no body".into();
    }
    if t.starts_with('{') || t.starts_with('[') {
        return t.to_string();
    }
    let one_line = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut = |s: String| {
        if s.chars().count() > MAX {
            format!("{}…", s.chars().take(MAX).collect::<String>())
        } else {
            s
        }
    };
    let lower = t.to_ascii_lowercase();
    if t.starts_with('<') || lower.contains("<html") {
        let between = |open: &str, close: &str| {
            let at = lower.find(open)?;
            let start = at + lower[at..].find('>')? + 1;
            let end = start + lower[start..].find(close)?;
            Some(one_line(&t[start..end])).filter(|s| !s.is_empty())
        };
        let said = between("<title", "</title>")
            .or_else(|| between("<h1", "</h1>"))
            .unwrap_or_else(|| {
                // No title: the page's words without its tags.
                let mut words = String::new();
                let mut in_tag = false;
                for c in t.chars() {
                    match c {
                        '<' => in_tag = true,
                        '>' => {
                            in_tag = false;
                            words.push(' ');
                        }
                        c if !in_tag => words.push(c),
                        _ => {}
                    }
                }
                one_line(&words)
            });
        return format!("a web page: {}", cut(said));
    }
    cut(one_line(t))
}

fn sse_delta_stream<E: std::fmt::Display>(
    backend: Backend,
    byte_stream: impl Stream<Item = std::result::Result<Bytes, E>> + Send + Unpin + 'static,
    stall: Duration,
) -> impl Stream<Item = Result<StreamDelta>> + Send {
    futures_util::stream::unfold(
        StreamState {
            backend,
            byte_stream,
            raw: Vec::new(),
            buf: String::new(),
            pending: VecDeque::new(),
            done: false,
            finished: false,
            stall,
            progress: tokio::time::Instant::now(),
        },
        |mut st| async move {
            loop {
                if let Some(d) = st.pending.pop_front() {
                    if d.is_err() {
                        st.done = true;
                        st.pending.clear();
                    }
                    return Some((d, st));
                }
                if st.done {
                    return None;
                }
                let next =
                    tokio::time::timeout_at(st.progress + st.stall, st.byte_stream.next()).await;
                let Ok(next) = next else {
                    st.done = true;
                    return Some((
                        Err(Error::Provider(format!(
                            "the provider sent nothing but keep-alives for {}s; the request \
                             looks stuck on its side. Try again, or another model.",
                            st.stall.as_secs()
                        ))),
                        st,
                    ));
                };
                match next {
                    Some(Ok(chunk)) => {
                        st.raw.extend_from_slice(&chunk);
                        let text = take_utf8(&mut st.raw);
                        st.buf.push_str(&text.replace("\r\n", "\n"));
                        drain_sse(&mut st);
                    }
                    Some(Err(e)) => {
                        st.done = true;
                        let msg = e.to_string();
                        // reqwest says "error decoding response body" when the
                        // read timeout fires between chunks.
                        let msg = if msg.contains("decoding response body") {
                            format!("the provider's stream went silent ({msg})")
                        } else {
                            msg
                        };
                        return Some((Err(Error::Provider(msg)), st));
                    }
                    None => {
                        let rest =
                            String::from_utf8_lossy(&std::mem::take(&mut st.raw)).into_owned();
                        st.buf.push_str(&rest);
                        if !st.buf.trim().is_empty() {
                            drain_rest(&mut st);
                        }
                        // The socket closed and the provider never said the
                        // reply was over. Read as finished, a half-written
                        // tool call ran and half an answer stood as the answer.
                        if !st.done && !st.finished {
                            st.pending.push_back(Err(Error::Provider(
                                "the provider's stream ended before its reply did. \
                                 Try again, or another model."
                                    .into(),
                            )));
                        }
                        st.done = true;
                        if let Some(d) = st.pending.pop_front() {
                            return Some((d, st));
                        }
                        return None;
                    }
                }
            }
        },
    )
}

struct StreamState<S> {
    backend: Backend,
    byte_stream: S,
    /// Bytes not yet decoded: a character split across two chunks waits
    /// here for its other half.
    raw: Vec<u8>,
    buf: String,
    pending: VecDeque<Result<StreamDelta>>,
    done: bool,
    /// The provider has said the reply is over, whatever else still comes.
    finished: bool,
    /// Longest wait for a real delta.
    stall: Duration,
    /// When the last real delta arrived.
    progress: tokio::time::Instant,
}

/// Decode the whole characters at the front of `raw`, leaving an incomplete
/// one at the end for the next chunk. Decoding each chunk alone turned a
/// character split across two chunks into `��`, in replies and in the
/// arguments of file writes.
fn take_utf8(raw: &mut Vec<u8>) -> String {
    match std::str::from_utf8(raw) {
        Ok(s) => {
            let s = s.to_string();
            raw.clear();
            s
        }
        // Cut short at the end: keep the tail for the next chunk.
        Err(e) if e.error_len().is_none() => {
            let tail = raw.split_off(e.valid_up_to());
            let s = String::from_utf8_lossy(raw).into_owned();
            *raw = tail;
            s
        }
        // Really invalid: nothing to wait for.
        Err(_) => {
            let s = String::from_utf8_lossy(raw).into_owned();
            raw.clear();
            s
        }
    }
}

fn drain_sse<S>(st: &mut StreamState<S>) {
    while !st.done
        && let Some(idx) = st.buf.find("\n\n")
    {
        let block = st.buf[..idx + 2].to_string();
        st.buf = st.buf[idx + 2..].to_string();
        push_block(st, &block);
    }
}

fn drain_rest<S>(st: &mut StreamState<S>) {
    let rest = std::mem::take(&mut st.buf);
    if !rest.trim().is_empty() {
        push_block(st, &rest);
    }
}

fn push_block<S>(st: &mut StreamState<S>, block: &str) {
    st.finished |= super::parse::says_finished(st.backend, block);
    match super::parse::parse_blocks(st.backend, block) {
        Ok((ds, terminal)) => {
            if !ds.is_empty() {
                st.progress = tokio::time::Instant::now();
            }
            for d in ds {
                st.pending.push_back(Ok(d));
            }
            // `[DONE]`, `response.completed`, `message_stop`: the answer is
            // whole. Waiting for the socket to close instead spun until the
            // idle timeout on servers that keep it open, then failed a
            // finished turn.
            if terminal {
                st.pending.push_back(Ok(StreamDelta::Done));
                st.done = true;
            }
        }
        Err(e) => st.pending.push_back(Err(e)),
    }
}

/// `reasoning`: give each assistant turn of the running tool loop its
/// `reasoning_details` back. OpenRouter's alone: another server may refuse a
/// field it doesn't know. Only this tool loop, which is what they are for: a
/// model can reason for tens of thousands of tokens, and every past turn's
/// would go on every request. Only the model's own: the rest of the
/// conversation may be another hat's.
fn chat_body(req: &CompletionRequest, reasoning: bool) -> Value {
    let mut messages = Vec::new();
    if let Some(sys) = &req.system {
        messages.push(json!({"role": "system", "content": sys}));
    }
    let asked = req.messages.iter().rposition(|m| m.role == "user");
    // Images a tool returned: a `tool` message takes text alone, so they go
    // to the model in a user message after the run of results.
    let mut from_tools: Vec<Value> = Vec::new();
    for (i, m) in req.messages.iter().enumerate() {
        if m.role != "tool" && !from_tools.is_empty() {
            messages.push(tool_images_message(std::mem::take(&mut from_tools)));
        }
        let content = if m.parts.is_empty() || m.role == "tool" {
            json!(m.content)
        } else {
            let mut blocks = Vec::new();
            if !m.content.is_empty() {
                blocks.push(json!({"type": "text", "text": m.content}));
            }
            blocks.extend(m.parts.iter().map(chat_part));
            json!(blocks)
        };
        if m.role == "tool" && !m.parts.is_empty() {
            let id = m.tool_call_id.as_deref().unwrap_or("");
            from_tools.push(json!({
                "type": "text",
                "text": format!(
                    "From the result of {id}: {}",
                    m.parts.iter().map(|p| p.media().label()).collect::<Vec<_>>().join("; ")
                ),
            }));
            from_tools.extend(m.parts.iter().map(chat_part));
        }
        let mut obj = json!({"role": m.role, "content": content});
        if let Some(echo) = m
            .reasoning_details
            .as_ref()
            .filter(|e| reasoning && e.model == req.model && asked.is_none_or(|at| i > at))
        {
            obj["reasoning_details"] = json!(echo.details);
        }
        if let Some(id) = &m.tool_call_id {
            obj["tool_call_id"] = json!(id);
        }
        if let Some(calls) = &m.tool_calls {
            obj["tool_calls"] = json!(
                calls
                    .iter()
                    .map(|c| json!({
                        "id": c.id,
                        "type": "function",
                        "function": { "name": c.name, "arguments": c.arguments }
                    }))
                    .collect::<Vec<_>>()
            );
        }
        messages.push(obj);
    }
    if !from_tools.is_empty() {
        messages.push(tool_images_message(from_tools));
    }
    if wants_cache_marks(&req.model) {
        // System prompt, then the newest user/assistant message. Tool results
        // stay plain strings: not every route accepts blocks in that role.
        if let Some(first) = messages.first_mut() {
            if first["role"] == "system" {
                mark_last_for_cache(std::slice::from_mut(first), req.cache_ttl);
            }
        }
        if let Some(last) = messages
            .iter_mut()
            .rev()
            .find(|m| m["role"] == "user" || m["role"] == "assistant")
        {
            // Text, or a message with images already in blocks.
            let marks = last["content"].as_str().is_some_and(|c| !c.is_empty())
                || last["content"].as_array().is_some_and(|a| !a.is_empty());
            if marks {
                mark_last_for_cache(std::slice::from_mut(last), req.cache_ttl);
            }
        }
    }
    let mut body = json!({
        "model": req.model,
        "messages": messages,
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if let Some(max) = req.max_tokens {
        body["max_tokens"] = json!(max);
    }
    if !req.tools.is_empty() {
        body["tools"] = json!(tools_openai(&req.tools));
    }
    body
}

/// The user message that carries images tool results returned, on Chat
/// Completions: there a `tool` message takes text alone.
fn tool_images_message(blocks: Vec<Value>) -> Value {
    json!({"role": "user", "content": blocks})
}

/// A part as a Chat Completions content block: an image as a `data:` URL.
/// A PDF never gets here ([`crate::media::for_wire`] says it in a line), and
/// is said in a line if it does.
fn chat_part(part: &crate::media::Part) -> Value {
    match part {
        crate::media::Part::Image(m) => match m.data_url() {
            Ok(url) => json!({"type": "image_url", "image_url": {"url": url}}),
            Err(why) => json!({"type": "text", "text": part.placeholder(&why)}),
        },
        crate::media::Part::Document(_) => {
            json!({"type": "text", "text": crate::media::not_taken(part)})
        }
    }
}

/// A part as an Anthropic Messages content block: `image` or `document`,
/// base64.
fn messages_part(part: &crate::media::Part) -> Value {
    let m = part.media();
    match m.base64() {
        Ok(data) => {
            let source = json!({"type": "base64", "media_type": m.media_type, "data": data});
            match part {
                crate::media::Part::Image(_) => json!({"type": "image", "source": source}),
                crate::media::Part::Document(_) => {
                    json!({"type": "document", "source": source, "title": m.name})
                }
            }
        }
        Err(why) => json!({"type": "text", "text": part.placeholder(&why)}),
    }
}

/// A message's text and parts as Anthropic content blocks. An empty text
/// block is refused there, so none is sent.
fn messages_content(m: &super::Message) -> Value {
    let mut blocks = Vec::new();
    if !m.content.is_empty() {
        blocks.push(json!({"type": "text", "text": m.content}));
    }
    blocks.extend(m.parts.iter().map(messages_part));
    json!(blocks)
}

/// A message's text with its parts said in lines: the Responses wire's
/// image parts wait on #134's provider proof.
fn with_parts_said(m: &super::Message) -> String {
    let mut text = m.content.clone();
    for part in &m.parts {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&crate::media::not_taken(part));
    }
    text
}

/// Responses API body.
///
/// Tool calls and their results are their own `input` items (`function_call` /
/// `function_call_output`), not fields on a message, and there is no `tool`
/// role. Flattening them into `{role, content}` silently drops the agentic
/// loop, so every call is emitted as an item keyed by `call_id`.
fn responses_body(req: &CompletionRequest) -> Value {
    let mut input = Vec::new();
    for m in &req.messages {
        if m.role == "tool" {
            input.push(json!({
                "type": "function_call_output",
                "call_id": m.tool_call_id.clone().unwrap_or_default(),
                "output": with_parts_said(m),
            }));
            continue;
        }
        // An assistant turn that only called tools carries no text.
        if !m.content.is_empty() || m.role != "assistant" {
            input.push(json!({"role": m.role, "content": with_parts_said(m)}));
        }
        for c in m.tool_calls.iter().flatten() {
            input.push(json!({
                "type": "function_call",
                "call_id": c.id,
                "name": c.name,
                "arguments": c.arguments,
            }));
        }
    }
    let mut body = json!({
        "model": req.model,
        "input": input,
        "stream": true,
    });
    if let Some(sys) = &req.system {
        body["instructions"] = json!(sys);
    }
    if let Some(max) = req.max_tokens {
        body["max_output_tokens"] = json!(max);
    }
    if !req.tools.is_empty() {
        body["tools"] = json!(tools_responses(&req.tools));
    }
    body
}

/// Anthropic Messages body.
///
/// Tool use and tool results are content blocks, not message fields: the call
/// is a `tool_use` block on the assistant turn, the result is a `tool_result`
/// block on a *user* turn. There is no `tool` role, `system` is top-level, and
/// an empty content list is rejected.
fn messages_body(req: &CompletionRequest) -> Value {
    let mut messages: Vec<Value> = Vec::new();
    // Messages has no system role. Specialists carry their role prompt as a
    // `system` message, so dropping those silently ran every specialist on
    // this backend without its prompt. Fold them into the top-level field.
    let mut system: Vec<&str> = req.system.iter().map(String::as_str).collect();
    for m in &req.messages {
        match m.role.as_str() {
            "system" => {
                if !m.content.trim().is_empty() {
                    system.push(&m.content);
                }
            }
            "tool" => {
                let content = if m.parts.is_empty() {
                    json!(m.content)
                } else {
                    messages_content(m)
                };
                let block = json!({
                    "type": "tool_result",
                    "tool_use_id": m.tool_call_id.clone().unwrap_or_default(),
                    "content": content,
                });
                // Results for one assistant turn share a single user turn.
                match messages.last_mut() {
                    Some(prev) if is_tool_result_turn(prev) => {
                        if let Some(arr) = prev["content"].as_array_mut() {
                            arr.push(block);
                        }
                    }
                    _ => messages.push(json!({"role": "user", "content": [block]})),
                }
            }
            "assistant" => {
                // Prefer the preserved wire order when the turn used extended
                // thinking: rebuilding from text + tool_calls drops signatures
                // and reorders interleaved thinking / tool_use blocks.
                if let Some(blocks) = &m.messages_blocks {
                    if !blocks.is_empty() {
                        messages.push(json!({
                            "role": "assistant",
                            "content": messages_blocks_json(blocks),
                        }));
                    }
                    continue;
                }
                let mut blocks = Vec::new();
                if !m.content.is_empty() {
                    blocks.push(json!({"type": "text", "text": m.content}));
                }
                for c in m.tool_calls.iter().flatten() {
                    blocks.push(json!({
                        "type": "tool_use",
                        "id": c.id,
                        "name": c.name,
                        "input": serde_json::from_str::<Value>(&c.arguments)
                            .unwrap_or_else(|_| json!({})),
                    }));
                }
                if !blocks.is_empty() {
                    messages.push(json!({"role": "assistant", "content": blocks}));
                }
            }
            _ if !m.parts.is_empty() => {
                messages.push(json!({"role": m.role, "content": messages_content(m)}));
            }
            _ => messages.push(json!({"role": m.role, "content": m.content})),
        }
    }
    mark_last_for_cache(&mut messages, req.cache_ttl);
    let mut body = json!({
        "model": req.model,
        "messages": messages,
        "stream": true,
        "max_tokens": req.max_tokens.unwrap_or(8192),
    });
    // The system prompt and tool schemas are byte-identical on every turn of an
    // agent loop, so without a cache breakpoint they are re-billed each time.
    // `cached_tokens` was already parsed and shown; nothing ever asked for it.
    if !system.is_empty() {
        body["system"] = json!([{
            "type": "text",
            "text": system.join("\n\n"),
            "cache_control": cache_mark(req.cache_ttl),
        }]);
    }
    if !req.tools.is_empty() {
        let mut tools = tools_anthropic(&req.tools);
        // One breakpoint covers everything before it, so it goes on the last
        // tool: system + all tools become the cached prefix.
        if let Some(last) = tools.as_array_mut().and_then(|a| a.last_mut()) {
            last["cache_control"] = cache_mark(req.cache_ttl);
        }
        body["tools"] = tools;
    }
    body
}

/// Put a cache breakpoint on the newest message.
///
/// An agent loop resends the whole conversation every round. With the
/// breakpoint rolling forward, everything up to the previous round is read
/// from cache at a fraction of the input price; without it only the system
/// prompt and tools were cached and the conversation was billed in full,
/// every round. Uses one of the four breakpoints Anthropic allows (system,
/// tools, and this).
fn mark_last_for_cache(messages: &mut [Value], ttl: crate::llm::CacheTtl) {
    let Some(last) = messages.last_mut() else {
        return;
    };
    let content = &mut last["content"];
    if let Some(text) = content.as_str().map(str::to_string) {
        *content = json!([{ "type": "text", "text": text }]);
    }
    if let Some(block) = content.as_array_mut().and_then(|a| a.last_mut()) {
        block["cache_control"] = cache_mark(ttl);
    }
}

/// Anthropic models reached through an OpenAI-compatible route (OpenRouter)
/// cache only when a block is marked, the same as on the Messages API.
fn wants_cache_marks(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    m.starts_with("anthropic/") || m.contains("claude")
}

/// Serialize preserved Messages content blocks for the next request.
fn messages_blocks_json(blocks: &[MessagesBlock]) -> Value {
    blocks
        .iter()
        .map(|b| match b {
            MessagesBlock::Thinking {
                thinking,
                signature,
            } => json!({
                "type": "thinking",
                "thinking": thinking,
                "signature": signature,
            }),
            MessagesBlock::RedactedThinking { data } => json!({
                "type": "redacted_thinking",
                "data": data,
            }),
            MessagesBlock::Text { text } => json!({
                "type": "text",
                "text": text,
            }),
            MessagesBlock::ToolUse { id, name, input } => json!({
                "type": "tool_use",
                "id": id,
                "name": name,
                "input": input,
            }),
        })
        .collect()
}

/// Extended thinking for a direct Anthropic Messages request.
///
/// `budget_tokens` must be ≥ 1024 and strictly less than `max_tokens`. When
/// the effort is unset or `default`, thinking stays off (Anthropic's default).
/// Claude 4.6 and later: `thinking: adaptive` plus an `effort`, where the
/// older `budget_tokens` form is rejected. Anything that isn't a Claude id
/// on a Messages endpoint (a proxy's own names) keeps the budget form.
fn adaptive_thinking(model: &str) -> bool {
    crate::llm::claude_version(model).is_some_and(|v| v >= (4, 6))
}

/// Extended thinking by token budget, for Claude models before 4.6.
fn anthropic_thinking(level: crate::llm::effort::Level, max_tokens: Option<u32>) -> Option<Value> {
    use crate::llm::effort::Level;
    let budget = match level {
        Level::Minimal | Level::Low => 1024,
        Level::Medium => 8192,
        Level::High => 16384,
        Level::XHigh | Level::Max => 32768,
        Level::None => return None,
    };
    let max = max_tokens.unwrap_or(8192);
    // Leave room for the visible reply; a budget ≥ max_tokens is rejected.
    let budget = budget.min(max.saturating_sub(1));
    if budget < 1024 {
        return None;
    }
    Some(json!({
        "type": "enabled",
        "budget_tokens": budget,
    }))
}

/// A cache mark for `ttl`: the provider's five minutes say nothing more.
fn cache_mark(ttl: crate::llm::CacheTtl) -> Value {
    match ttl {
        crate::llm::CacheTtl::FiveMinutes => json!({ "type": "ephemeral" }),
        crate::llm::CacheTtl::OneHour => json!({ "type": "ephemeral", "ttl": "1h" }),
    }
}

/// True when `msg` is a user turn built only of `tool_result` blocks, so a
/// sibling result from the same assistant turn can join it.
fn is_tool_result_turn(msg: &Value) -> bool {
    msg.get("role").and_then(Value::as_str) == Some("user")
        && msg
            .get("content")
            .and_then(Value::as_array)
            .is_some_and(|a| {
                !a.is_empty()
                    && a.iter()
                        .all(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))
            })
}

/// Responses advertises tools flat, not nested under `function`.
fn tools_responses(tools: &[ToolSpec]) -> Value {
    tools
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "name": t.name,
                "description": t.description,
                "parameters": t.parameters,
            })
        })
        .collect()
}

fn tools_openai(tools: &[ToolSpec]) -> Value {
    tools
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters,
                }
            })
        })
        .collect()
}

fn tools_anthropic(tools: &[ToolSpec]) -> Value {
    tools
        .iter()
        .map(|t| {
            json!({
                "name": t.name,
                "description": t.description,
                "input_schema": t.parameters,
            })
        })
        .collect()
}

fn is_openrouter(base_url: &str) -> bool {
    base_url.contains("openrouter.ai")
}

/// OpenRouter's refusal when no host passes the request's routing, as a
/// line a person can act on. Its body names the step the funnel stopped at
/// (`"failed_routing_step": "Filter by Max Price"`) under a page of
/// metadata; that step, and the message, are what matter.
fn routing_refusal(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    let step = v["error"]["metadata"]["failed_routing_step"].as_str()?;
    let message = v["error"]["message"].as_str().unwrap_or("no host left");
    Some(format!(
        "no OpenRouter host passes this connection's [routing] ({message}; stopped at: {step}); \
         loosen it with r on the connection's row in /provider (its config.toml table only counts while nothing is saved there), or pick another model"
    ))
}

/// OpenRouter's models that take tools (all Ryter can drive), whatever the
/// account allows. Its whole catalog has stalled near its end for minutes at
/// a time; this comes back in a fraction of a second.
fn tool_models_url(base_url: &str) -> String {
    format!("{base_url}/models?supported_parameters=tools")
}

/// OpenRouter's models this account can use, under its privacy settings,
/// provider rules, and guardrails.
fn account_models_url(base_url: &str) -> String {
    format!("{base_url}/models/user")
}

pub(crate) fn parse_models_json(text: &str) -> Result<Vec<ModelInfo>> {
    let v: Value =
        serde_json::from_str(text).map_err(|e| Error::Provider(format!("models json: {e}")))?;
    let data = v
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::Provider("models: missing data[]".into()))?;
    Ok(data
        .iter()
        .filter_map(|m| {
            let id = m.get("id").and_then(Value::as_str)?;
            if !converses(id, m) {
                return None;
            }
            let context_length = m
                .get("context_length")
                .or_else(|| m.get("context_window"))
                .and_then(Value::as_u64);
            let pricing = m.get("pricing");
            let input_per_million = pricing
                .and_then(|p| p.get("prompt").or_else(|| p.get("input")))
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<f64>().ok())
                .map(|per_token| per_token * 1_000_000.0);
            let output_per_million = pricing
                .and_then(|p| p.get("completion").or_else(|| p.get("output")))
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<f64>().ok())
                .map(|per_token| per_token * 1_000_000.0);
            // OpenRouter prices the cache: a read, and a write where the
            // model charges for one.
            let per_million = |k: &str| {
                pricing
                    .and_then(|p| p.get(k))
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<f64>().ok())
                    .filter(|v| v.is_finite() && *v >= 0.0)
                    .map(|per_token| per_token * 1_000_000.0)
            };
            let cached_per_million = per_million("input_cache_read");
            let cache_write_per_million = per_million("input_cache_write");
            let created = m.get("created").and_then(Value::as_u64);
            let tools = m
                .get("supported_parameters")
                .and_then(Value::as_array)
                .map(|p| p.iter().any(|x| x.as_str() == Some("tools")));
            // OpenRouter says what a model reads; a catalog that doesn't
            // leaves it unknown.
            let images = m
                .get("architecture")
                .and_then(|a| a.get("input_modalities"))
                .and_then(Value::as_array)
                .map(|i| i.iter().any(|x| x.as_str() == Some("image")));
            // Whether it reasons: which effort levels it is offered.
            let reasoning = m
                .get("supported_parameters")
                .and_then(Value::as_array)
                .map(|p| {
                    p.iter()
                        .any(|x| matches!(x.as_str(), Some("reasoning" | "include_reasoning")))
                });
            Some(ModelInfo {
                id: id.to_string(),
                context_length,
                input_per_million,
                output_per_million,
                cached_per_million,
                cache_write_per_million,
                connection: None,
                created,
                tools,
                images,
                runtime: None,
                reasoning,
            })
        })
        .collect())
}

/// Ids of models that cannot hold a conversation: they embed, speak,
/// transcribe, draw, or rank. Catalogs that say what a model outputs are
/// read for that instead; these are for the ones that do not.
const NOT_CHAT: &[&str] = &[
    "embed",
    "whisper",
    "tts",
    "dall-e",
    "image",
    "audio",
    "moderation",
    "transcribe",
    "realtime",
    "rerank",
];

/// Whether a catalog row is a model you can chat with here. Batch routes
/// (`:batch`) queue a request and answer hours later without streaming, and a
/// model whose output is an image or audio has nothing a terminal can show.
fn converses(id: &str, m: &Value) -> bool {
    let lower = id.to_ascii_lowercase();
    if lower.ends_with(":batch") {
        return false;
    }
    let outputs = m
        .get("architecture")
        .and_then(|a| a.get("output_modalities"))
        .and_then(Value::as_array);
    match outputs {
        // A router (`openrouter/auto`) lists every output of the models it
        // may route to; it is a chat model all the same.
        Some(_) if lower.starts_with("openrouter/") => true,
        Some(o) => o.iter().all(|x| x.as_str() == Some("text")),
        None => !NOT_CHAT.iter().any(|x| lower.contains(x)),
    }
}

#[cfg(test)]
mod tests {

    /// A failed response's body, as the chat gets it: JSON whole for what
    /// reads it, a web page as its title (the drives showed a whole
    /// `<!DOCTYPE HTML>` error page in the chat), other text on one line.
    #[test]
    fn a_failed_body_is_said_in_a_line() {
        let page = "<!DOCTYPE HTML>\n<html lang=\"en\">\n    <head>\n        <meta charset=\"utf-8\">\n        \
                    <title>Error response</title>\n    </head>\n    <body>\n        <h1>Error response</h1>\n        \
                    <p>Error code: 501</p>\n        <p>Message: Unsupported method ('GET').</p>\n    </body>\n</html>\n";
        assert_eq!(body_said(page), "a web page: Error response");
        assert_eq!(
            body_said("<html><body><h1> Bad   Gateway </h1></body></html>"),
            "a web page: Bad Gateway"
        );
        assert_eq!(
            body_said("<html><body><p>upstream</p><p>timed out</p></body></html>"),
            "a web page: upstream timed out"
        );
        let json = r#"{"error":{"message":"Insufficient credits"}}"#;
        assert_eq!(body_said(json), json);
        assert_eq!(body_said("  \n"), "no body");
        assert_eq!(body_said("rate\n  limited"), "rate limited");
        let long = "x ".repeat(400);
        let said = body_said(&long);
        assert!(said.ends_with('…') && said.chars().count() == 201, "{said}");
    }

    mod stream {
        use super::super::*;
        use futures_util::stream;

        type Chunk = std::result::Result<Bytes, std::io::Error>;

        fn chunks(parts: &[&[u8]]) -> Vec<Chunk> {
            parts
                .iter()
                .map(|p| Ok(Bytes::copy_from_slice(p)))
                .collect()
        }

        /// Everything the stream yields until it ends, or `None` if it was
        /// still waiting after `wait`.
        async fn collect(
            s: impl Stream<Item = Result<StreamDelta>> + Send,
            wait: Duration,
        ) -> Option<Vec<std::result::Result<StreamDelta, String>>> {
            let all = s.map(|d| d.map_err(|e| e.to_string())).collect::<Vec<_>>();
            tokio::time::timeout(wait, all).await.ok()
        }

        /// The provider said it was done, and the socket stayed open: the
        /// stream ends at the provider's word, not at a timeout.
        #[tokio::test]
        async fn a_finished_answer_ends_without_waiting_for_the_socket() {
            let cases: [(Backend, &[u8]); 3] = [
                (
                    Backend::ChatCompletions,
                    b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\ndata: [DONE]\n\n",
                ),
                (
                    Backend::Responses,
                    b"event: response.output_text.delta\ndata: {\"delta\":\"hi\"}\n\nevent: response.completed\ndata: {\"response\":{}}\n\n",
                ),
                (
                    Backend::Messages,
                    b"event: content_block_delta\ndata: {\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\nevent: message_stop\ndata: {}\n\n",
                ),
            ];
            for (backend, body) in cases {
                let open = stream::iter(chunks(&[body])).chain(stream::pending());
                let got = collect(
                    sse_delta_stream(backend, Box::pin(open), Duration::from_secs(60)),
                    Duration::from_secs(2),
                )
                .await
                .unwrap_or_else(|| panic!("{backend:?} waited for the socket"));
                assert_eq!(
                    got,
                    vec![Ok(StreamDelta::Text("hi".into())), Ok(StreamDelta::Done)],
                    "{backend:?}"
                );
            }
        }

        /// Keep-alive comments are not progress. A request stuck in the
        /// provider's queue ends with an error that says so.
        #[tokio::test]
        async fn keep_alives_alone_hit_the_stall_deadline() {
            let pings = stream::unfold((), |()| async {
                tokio::time::sleep(Duration::from_millis(20)).await;
                Some((
                    Ok::<_, std::io::Error>(Bytes::from_static(b": OPENROUTER PROCESSING\n\n")),
                    (),
                ))
            });
            let got = collect(
                sse_delta_stream(
                    Backend::ChatCompletions,
                    Box::pin(pings),
                    Duration::from_millis(300),
                ),
                Duration::from_secs(3),
            )
            .await
            .expect("the stall deadline never fired");
            assert_eq!(got.len(), 1);
            let err = got[0].as_ref().unwrap_err();
            assert!(err.contains("keep-alives"), "{err}");
        }

        /// Errors inside the stream end the turn as errors, on every backend.
        #[tokio::test]
        async fn errors_sent_mid_stream_are_errors() {
            let cases: [(Backend, &[u8], &str); 4] = [
                (
                    Backend::ChatCompletions,
                    b"data: {\"choices\":[{\"delta\":{\"content\":\"par\"}}]}\n\ndata: {\"error\":{\"code\":502,\"message\":\"upstream died\"}}\n\n",
                    "upstream died",
                ),
                (
                    Backend::Responses,
                    b"event: response.failed\ndata: {\"response\":{\"error\":{\"code\":\"server_error\",\"message\":\"boom\"}}}\n\n",
                    "server_error: boom",
                ),
                (
                    Backend::Messages,
                    b"event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n",
                    "overloaded_error: Overloaded",
                ),
                (
                    Backend::ChatCompletions,
                    b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"content_filter\"}]}\n\n",
                    "content_filter",
                ),
            ];
            for (backend, body, want) in cases {
                let open = stream::iter(chunks(&[body])).chain(stream::pending());
                let got = collect(
                    sse_delta_stream(backend, Box::pin(open), Duration::from_secs(60)),
                    Duration::from_secs(2),
                )
                .await
                .unwrap_or_else(|| panic!("{backend:?} hung on an error"));
                let err = got.last().unwrap().as_ref().unwrap_err();
                assert!(err.contains(want), "{backend:?}: {err}");
            }
        }

        /// A character split between two network chunks arrives whole.
        #[tokio::test]
        async fn a_character_split_across_chunks_arrives_whole() {
            let body =
                "data: {\"choices\":[{\"delta\":{\"content\":\"café 日本\"}}]}\n\ndata: [DONE]\n\n";
            let bytes = body.as_bytes();
            let cut = body.find('é').unwrap() + 1;
            let cut2 = body.find('本').unwrap() + 2;
            let parts = chunks(&[&bytes[..cut], &bytes[cut..cut2], &bytes[cut2..]]);
            let got = collect(
                sse_delta_stream(
                    Backend::ChatCompletions,
                    Box::pin(stream::iter(parts)),
                    Duration::from_secs(60),
                ),
                Duration::from_secs(2),
            )
            .await
            .unwrap();
            assert_eq!(got[0], Ok(StreamDelta::Text("café 日本".into())));
        }

        #[test]
        fn tool_arguments_sent_as_an_object_are_kept() {
            let sse = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"c1\",\"function\":{\"name\":\"read_file\",\"arguments\":{\"path\":\"a.rs\"}}}]}}]}\n\n";
            let d = crate::llm::parse_sse(Backend::ChatCompletions, sse).unwrap();
            assert!(
                matches!(&d[0], StreamDelta::ToolCall { arguments, .. } if arguments == "{\"path\":\"a.rs\"}"),
                "{d:?}"
            );
        }
    }

    /// The connection's `[routing]` goes to OpenRouter as its `provider`
    /// object, the fields set and no other; a connection without one sends
    /// nothing, and OpenRouter's own choice stands.
    #[test]
    fn routing_goes_to_openrouter_as_its_provider_object() {
        let req = CompletionRequest {
            model: "z-ai/glm-5.3".into(),
            system: None,
            messages: vec![],
            tools: vec![],
            max_tokens: Some(16),
            reasoning: None,
            ..Default::default()
        };
        let mut or = crate::config::connection_template("openrouter").unwrap();
        assert!(
            HttpProvider::new(&or, "k".into())
                .body(&req)
                .get("provider")
                .is_none(),
            "no routing, no provider object"
        );
        or.routing = Some(Box::new(crate::config::RoutingConfig {
            sort: Some(crate::config::RoutingSort::By("price".into())),
            quantizations: vec!["fp8".into(), "bf16".into()],
            ..Default::default()
        }));
        let body = HttpProvider::new(&or, "k".into()).body(&req);
        assert_eq!(
            body["provider"],
            json!({"sort": "price", "quantizations": ["fp8", "bf16"]}),
            "{body}"
        );
        // Every field is set: the names are OpenRouter's own.
        or.routing = Some(Box::new(crate::config::RoutingConfig {
            sort: None,
            quantizations: vec![],
            order: vec!["baseten".into()],
            allow_fallbacks: Some(false),
            only: vec!["baseten".into(), "fireworks".into()],
            ignore: vec!["wafer".into()],
            require_parameters: Some(true),
            data_collection: Some("deny".into()),
            zdr: Some(true),
            enforce_distillable_text: None,
            preferred_min_throughput: Some(crate::config::RoutingPercentiles::Median(80.0)),
            preferred_max_latency: None,
            max_price: Some(crate::config::RoutingMaxPrice {
                prompt: Some(0.5),
                completion: Some(2.0),
                ..Default::default()
            }),
        }));
        let body = HttpProvider::new(&or, "k".into()).body(&req);
        assert_eq!(
            body["provider"],
            json!({"order": ["baseten"], "allow_fallbacks": false,
                   "only": ["baseten", "fireworks"], "ignore": ["wafer"],
                   "require_parameters": true, "data_collection": "deny", "zdr": true,
                   "preferred_min_throughput": 80.0,
                   "max_price": {"prompt": 0.5, "completion": 2.0}}),
            "{body}"
        );
        // An empty table is no routing.
        or.routing = Some(Default::default());
        assert!(
            HttpProvider::new(&or, "k".into())
                .body(&req)
                .get("provider")
                .is_none()
        );
    }

    /// When no host passes the routing, OpenRouter answers 404 with its
    /// funnel; the line kept names the step it stopped at and the message.
    /// Any other 404, or a body with no funnel, is not read as that.
    #[test]
    fn a_routing_refusal_names_the_step_the_funnel_stopped_at() {
        let body = r#"{"error":{"message":"No endpoints found that satisfy the max price for this request","code":404,"metadata":{"routing_funnel":[{"step":"Initial Endpoints","endpoint_count":48},{"step":"Filter by Regional Surcharge","endpoint_count":47}],"failed_routing_step":"Filter by Max Price"}}}"#;
        assert_eq!(
            routing_refusal(body).unwrap(),
            "no OpenRouter host passes this connection's [routing] (No endpoints found that \
             satisfy the max price for this request; stopped at: Filter by Max Price); \
             loosen it with r on the connection's row in /provider (its config.toml table only counts while nothing is saved there), or pick another model"
        );
        assert_eq!(
            routing_refusal(r#"{"error":{"message":"Not Found","code":404}}"#),
            None
        );
        assert_eq!(routing_refusal("<html>gateway timeout</html>"), None);
    }

    /// OpenRouter and OpenAI get the reasoning setting; other servers never
    /// see a field they may reject.
    #[test]
    fn reasoning_effort_goes_to_openrouter_and_openai() {
        let req = CompletionRequest {
            model: "z-ai/glm-5.3-flashx".into(),
            system: None,
            messages: vec![],
            tools: vec![],
            max_tokens: Some(16),
            reasoning: Some("medium".into()),
            ..Default::default()
        };
        let or = crate::config::connection_template("openrouter").unwrap();
        let body = HttpProvider::new(&or, "k".into()).body(&req);
        assert_eq!(body["reasoning"]["effort"], "medium");
        let openai = crate::config::connection_template("openai").unwrap();
        let body = HttpProvider::new(&openai, "k".into()).body(&req);
        assert_eq!(body["reasoning"]["effort"], "medium");
        for kind in ["ollama", "openai_compat"] {
            let other = crate::config::connection_template(kind).unwrap();
            let body = HttpProvider::new(&other, String::new()).body(&req);
            assert!(body.get("reasoning").is_none(), "{kind}: {body}");
        }
        // Nothing chosen, nothing sent.
        let none = CompletionRequest {
            reasoning: None,
            ..req
        };
        assert!(
            HttpProvider::new(&or, "k".into())
                .body(&none)
                .get("reasoning")
                .is_none()
        );
    }

    use super::*;

    use crate::llm::{AssistantToolCall, Message};

    fn msg(role: &str, content: &str) -> Message {
        Message {
            role: role.into(),
            content: content.into(),
            tool_call_id: None,
            tool_calls: None,
            messages_blocks: None,
            reasoning_details: None,
            parts: Vec::new(),
        }
    }

    fn call(id: &str, name: &str, arguments: &str) -> AssistantToolCall {
        AssistantToolCall {
            id: id.into(),
            name: name.into(),
            arguments: arguments.into(),
        }
    }

    /// user → assistant(tool_call) → tool result → assistant(text).
    fn tool_loop() -> CompletionRequest {
        CompletionRequest {
            model: "m".into(),
            system: Some("sys".into()),
            messages: vec![
                msg("user", "read it"),
                Message {
                    tool_calls: Some(vec![call("call_1", "read_file", r#"{"path":"a.rs"}"#)]),
                    ..msg("assistant", "")
                },
                Message {
                    tool_call_id: Some("call_1".into()),
                    ..msg("tool", "fn main() {}")
                },
                msg("assistant", "done"),
            ],
            tools: vec![ToolSpec {
                name: "read_file".into(),
                description: "read".into(),
                parameters: json!({"type": "object"}),
            }],
            max_tokens: Some(64),
            reasoning: None,
            ..Default::default()
        }
    }

    /// Every backend must round-trip the call id, name, arguments, and result.
    /// Dropping any of them breaks the agent loop on the second iteration.
    #[test]
    fn every_backend_round_trips_a_tool_loop() {
        let req = tool_loop();
        for (label, body) in [
            ("chat_completions", chat_body(&req, false)),
            ("responses", responses_body(&req)),
            ("messages", messages_body(&req)),
        ] {
            let wire = serde_json::to_string(&body).expect("serialize");
            // Messages parses arguments into an object, so match on the
            // argument's content rather than the raw JSON string.
            for needle in ["call_1", "read_file", "path", "a.rs", "fn main() {}"] {
                assert!(wire.contains(needle), "{label} lost {needle}: {wire}");
            }
        }
    }

    #[test]
    fn responses_emits_call_items_and_flat_tools() {
        let body = responses_body(&tool_loop());
        let input = body["input"].as_array().expect("input array");
        let kinds: Vec<&str> = input
            .iter()
            .map(|i| {
                i.get("type")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| i["role"].as_str().unwrap_or("?"))
            })
            .collect();
        // The text-free assistant turn collapses into its `function_call`.
        assert_eq!(
            kinds,
            ["user", "function_call", "function_call_output", "assistant"]
        );
        assert_eq!(input[1]["call_id"], "call_1");
        assert_eq!(input[2]["call_id"], "call_1");
        assert_eq!(input[2]["output"], "fn main() {}");
        // Responses has no `tool` role and no nested `function` object.
        assert!(!kinds.contains(&"tool"));
        assert_eq!(body["tools"][0]["name"], "read_file");
        assert!(body["tools"][0].get("function").is_none());
    }

    #[test]
    fn messages_emits_tool_use_and_tool_result_blocks() {
        let body = messages_body(&tool_loop());
        let ms = body["messages"].as_array().expect("messages array");
        let roles: Vec<&str> = ms.iter().map(|m| m["role"].as_str().unwrap()).collect();
        // The tool result becomes a user turn; there is no `tool` role.
        assert_eq!(roles, ["user", "assistant", "user", "assistant"]);
        assert_eq!(ms[1]["content"][0]["type"], "tool_use");
        assert_eq!(ms[1]["content"][0]["id"], "call_1");
        // `input` is an object, not the raw argument string.
        assert_eq!(ms[1]["content"][0]["input"]["path"], "a.rs");
        assert_eq!(ms[2]["content"][0]["type"], "tool_result");
        assert_eq!(ms[2]["content"][0]["tool_use_id"], "call_1");
        // System is a cacheable text block now, not a bare string.
        assert_eq!(body["system"][0]["text"], "sys");
        assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
        // One breakpoint on the last tool covers system + every tool.
        assert_eq!(
            body["tools"].as_array().unwrap().last().unwrap()["cache_control"]["type"],
            "ephemeral"
        );
    }

    /// Parallel calls answer into one user turn (Anthropic rejects a bare
    /// `tool_result` turn per result).
    #[test]
    fn messages_merges_parallel_tool_results() {
        let req = CompletionRequest {
            model: "m".into(),
            system: None,
            messages: vec![
                msg("user", "both"),
                Message {
                    tool_calls: Some(vec![call("c1", "grep", "{}"), call("c2", "glob", "{}")]),
                    ..msg("assistant", "")
                },
                Message {
                    tool_call_id: Some("c1".into()),
                    ..msg("tool", "hit one")
                },
                Message {
                    tool_call_id: Some("c2".into()),
                    ..msg("tool", "hit two")
                },
            ],
            tools: vec![],
            max_tokens: None,
            reasoning: None,
            ..Default::default()
        };
        let body = messages_body(&req);
        let ms = body["messages"].as_array().unwrap();
        assert_eq!(ms.len(), 3, "results should share one user turn: {ms:?}");
        assert_eq!(ms[1]["content"].as_array().unwrap().len(), 2);
        assert_eq!(ms[2]["content"].as_array().unwrap().len(), 2);
        assert_eq!(ms[2]["content"][1]["tool_use_id"], "c2");
    }

    /// An empty content list is rejected by the API, and `system` is a
    /// top-level field rather than a message.
    #[test]
    fn messages_drops_empty_assistant_and_lifts_system_messages() {
        let req = CompletionRequest {
            model: "m".into(),
            system: None,
            messages: vec![
                msg("system", "You are a Ryter builder."),
                msg("user", "hi"),
                msg("assistant", ""),
            ],
            tools: vec![],
            max_tokens: None,
            reasoning: None,
            ..Default::default()
        };
        let body = messages_body(&req);
        let ms = body["messages"].as_array().unwrap();
        assert_eq!(ms.len(), 1);
        assert_eq!(ms[0]["role"], "user");
        // The specialist's role prompt must survive, as the system field.
        assert_eq!(body["system"][0]["text"], "You are a Ryter builder.");
    }

    /// Unparseable arguments must not abort the request.
    #[test]
    fn messages_tolerates_truncated_tool_arguments() {
        let req = CompletionRequest {
            model: "m".into(),
            system: None,
            messages: vec![Message {
                tool_calls: Some(vec![call("c1", "grep", "{\"pattern\": ")]),
                ..msg("assistant", "")
            }],
            tools: vec![],
            max_tokens: None,
            reasoning: None,
            ..Default::default()
        };
        let body = messages_body(&req);
        assert_eq!(body["messages"][0]["content"][0]["input"], json!({}));
    }

    /// After a tool round, the assistant turn must come back with its thinking
    /// block and signature unmodified — rebuilding from text + tool_calls drops
    /// them and Anthropic rejects the request.
    #[test]
    fn messages_echoes_thinking_blocks_beside_tool_use() {
        let req = CompletionRequest {
            model: "claude-sonnet-4-6".into(),
            system: None,
            messages: vec![
                msg("user", "read it"),
                Message {
                    messages_blocks: Some(vec![
                        MessagesBlock::Thinking {
                            thinking: "I should read the file first.".into(),
                            signature: "sig_echo_me_unmodified".into(),
                        },
                        MessagesBlock::ToolUse {
                            id: "toolu_1".into(),
                            name: "read_file".into(),
                            input: json!({"path": "a.rs"}),
                        },
                    ]),
                    tool_calls: Some(vec![call("toolu_1", "read_file", r#"{"path":"a.rs"}"#)]),
                    ..msg("assistant", "")
                },
                Message {
                    tool_call_id: Some("toolu_1".into()),
                    ..msg("tool", "fn main() {}")
                },
            ],
            tools: vec![ToolSpec {
                name: "read_file".into(),
                description: "read".into(),
                parameters: json!({"type": "object"}),
            }],
            max_tokens: Some(8192),
            reasoning: Some("medium".into()),
            ..Default::default()
        };
        let body = messages_body(&req);
        let ms = body["messages"].as_array().unwrap();
        assert_eq!(ms[1]["role"], "assistant");
        let content = ms[1]["content"].as_array().unwrap();
        assert_eq!(content.len(), 2, "{content:?}");
        assert_eq!(content[0]["type"], "thinking");
        assert_eq!(content[0]["thinking"], "I should read the file first.");
        assert_eq!(content[0]["signature"], "sig_echo_me_unmodified");
        assert_eq!(content[1]["type"], "tool_use");
        assert_eq!(content[1]["id"], "toolu_1");
        assert_eq!(content[1]["input"]["path"], "a.rs");
        // Redacted thinking also survives echo.
        let mut redacted = req.clone();
        redacted.messages[1].messages_blocks = Some(vec![
            MessagesBlock::RedactedThinking {
                data: "opaque".into(),
            },
            MessagesBlock::ToolUse {
                id: "toolu_1".into(),
                name: "read_file".into(),
                input: json!({}),
            },
        ]);
        let body = messages_body(&redacted);
        assert_eq!(
            body["messages"][1]["content"][0]["type"],
            "redacted_thinking"
        );
        assert_eq!(body["messages"][1]["content"][0]["data"], "opaque");
    }

    /// Claude 4.6 and later reject a thinking budget with a 400: they take
    /// `thinking: adaptive` and the effort as `output_config.effort`. Older
    /// Claude models, and a proxy's own model names, keep the budget.
    #[test]
    fn claude_4_6_and_later_take_adaptive_thinking_at_the_effort() {
        let conn = crate::config::connection_template("anthropic").unwrap();
        let p = HttpProvider::new(&conn, "k".into());
        let mut req = tool_loop();
        req.reasoning = Some("high".into());
        req.max_tokens = Some(32_768);
        for model in [
            "claude-opus-5-5",
            "claude-sonnet-4-6",
            "claude-fable-5-1",
            "claude-opus-5",
            "anthropic.claude-haiku-5-5",
        ] {
            req.model = model.into();
            let body = p.body(&req);
            assert_eq!(
                body["thinking"],
                json!({"type": "adaptive"}),
                "{model}: {body}"
            );
            assert_eq!(body["output_config"]["effort"], "high", "{model}");
            assert!(body["thinking"].get("budget_tokens").is_none(), "{model}");
        }
        for model in [
            "claude-haiku-4-5",
            "claude-sonnet-4-5-20250929",
            "claude-3-5-sonnet-20241022",
            "m",
        ] {
            req.model = model.into();
            let body = p.body(&req);
            assert_eq!(body["thinking"]["type"], "enabled", "{model}: {body}");
            assert_eq!(body["thinking"]["budget_tokens"], 16384, "{model}");
            assert!(body.get("output_config").is_none(), "{model}");
        }
        // Model's own: nothing sent either way.
        req.reasoning = None;
        req.model = "claude-opus-5-5".into();
        let body = p.body(&req);
        assert!(
            body.get("thinking").is_none() && body.get("output_config").is_none(),
            "{body}"
        );
    }

    #[test]
    fn anthropic_messages_body_enables_extended_thinking_from_effort() {
        let conn = crate::config::connection_template("anthropic").unwrap();
        let p = HttpProvider::new(&conn, "k".into());
        let mut req = tool_loop();
        req.reasoning = Some("high".into());
        req.max_tokens = Some(32_768);
        let body = p.body(&req);
        assert_eq!(body["thinking"]["type"], "enabled");
        assert_eq!(body["thinking"]["budget_tokens"], 16384);
        req.reasoning = None;
        let body = p.body(&req);
        assert!(body.get("thinking").is_none(), "{body}");
        // OpenRouter still gets the effort field, not Anthropic's thinking object.
        let or = crate::config::connection_template("openrouter").unwrap();
        let p = HttpProvider::new(&or, "k".into());
        req.reasoning = Some("medium".into());
        let body = p.body(&req);
        assert_eq!(body["reasoning"]["effort"], "medium");
        assert!(body.get("thinking").is_none(), "{body}");
    }

    /// A rate limit or an overloaded provider is the most common failure in a
    /// BYOK harness; a client error is not worth a second attempt.
    #[test]
    fn retryable_statuses_are_the_transient_ones() {
        for code in [408, 425, 429, 500, 502, 503, 504, 529] {
            assert!(is_retryable_status(code), "{code} should retry");
        }
        for code in [200, 400, 401, 403, 404, 413, 422] {
            assert!(!is_retryable_status(code), "{code} should not retry");
        }
    }

    #[test]
    fn backoff_grows_and_is_capped() {
        let waits: Vec<Duration> = (0..8).map(backoff).collect();
        assert!(waits[0] >= BACKOFF_BASE);
        assert!(waits[3] > waits[0], "should grow: {waits:?}");
        for w in &waits {
            assert!(
                *w <= BACKOFF_CAP + Duration::from_millis(250),
                "capped, got {w:?}"
            );
        }
    }

    #[test]
    fn retry_after_header_is_honored_and_clamped() {
        let mut h = HeaderMap::new();
        h.insert("retry-after", HeaderValue::from_static("3"));
        assert_eq!(retry_after(&h), Some(Duration::from_secs(3)));
        // A hostile or absurd value must not park the turn for an hour.
        let mut h = HeaderMap::new();
        h.insert("retry-after", HeaderValue::from_static("99999"));
        assert_eq!(retry_after(&h), Some(BACKOFF_CAP));
        // A date form is not parsed; fall back to our own backoff.
        let mut h = HeaderMap::new();
        h.insert(
            "retry-after",
            HeaderValue::from_static("Wed, 21 Oct 2026 07:28:00 GMT"),
        );
        assert_eq!(retry_after(&h), None);
        assert_eq!(retry_after(&HeaderMap::new()), None);
    }

    /// The conversation, not just the system prompt, must be cacheable: an
    /// agent loop resends all of it every round.
    #[test]
    fn messages_rolls_a_cache_breakpoint_onto_the_newest_turn() {
        let body = messages_body(&tool_loop());
        let ms = body["messages"].as_array().unwrap();
        let last = ms.last().unwrap();
        let blocks = last["content"].as_array().unwrap();
        assert_eq!(blocks.last().unwrap()["cache_control"]["type"], "ephemeral");
        // Only the newest turn: earlier turns stay unmarked (4-breakpoint cap).
        let marked = ms
            .iter()
            .filter(|m| serde_json::to_string(m).unwrap().contains("cache_control"))
            .count();
        assert_eq!(marked, 1);
    }

    #[test]
    fn claude_over_openrouter_is_marked_and_others_are_not() {
        let mut req = tool_loop();
        req.model = "anthropic/claude-sonnet-4.6".into();
        let wire = serde_json::to_string(&chat_body_plain(&req)).unwrap();
        assert!(wire.contains("cache_control"), "{wire}");
        req.model = "x-ai/grok-4.6".into();
        let wire = serde_json::to_string(&chat_body_plain(&req)).unwrap();
        assert!(
            !wire.contains("cache_control"),
            "providers that cache automatically get plain content"
        );
    }

    /// A one-shot OpenAI-compatible server on a real socket. Returns its base
    /// URL and a handle yielding the raw request it received.
    fn fake_server(sse: &'static str) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = vec![0u8; 65_536];
            let mut req = String::new();
            loop {
                let n = sock.read(&mut buf).unwrap();
                req.push_str(&String::from_utf8_lossy(&buf[..n]));
                if let Some(h) = req.find("\r\n\r\n") {
                    let len = req[..h]
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if req.len() >= h + 4 + len {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            let resp = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{sse}",
                sse.len()
            );
            sock.write_all(resp.as_bytes()).unwrap();
            req
        });
        (format!("http://{addr}/v1"), handle)
    }

    fn png() -> crate::media::Part {
        crate::media::from_bytes("shot.png", crate::media::SAMPLE_PNG).unwrap()
    }

    fn pdf() -> crate::media::Part {
        crate::media::from_bytes("spec.pdf", b"%PDF-1.4\n/Type /Page\n").unwrap()
    }

    /// The user sends a screenshot; the model reads another image and a
    /// PDF with a tool, then answers.
    fn with_images() -> CompletionRequest {
        let mut req = tool_loop();
        req.messages[0].parts = vec![png()];
        req.messages[2].parts = vec![png(), pdf()];
        req
    }

    fn data_of(part: &crate::media::Part) -> String {
        part.media().data.clone().unwrap()
    }

    #[test]
    fn messages_sends_images_and_pdfs_as_their_own_blocks() {
        let body = messages_body(&with_images());
        let ms = body["messages"].as_array().unwrap();
        assert_eq!(
            ms[0]["content"][0],
            json!({"type": "text", "text": "read it"})
        );
        assert_eq!(
            ms[0]["content"][1],
            json!({"type": "image", "source": {
                "type": "base64", "media_type": "image/png", "data": data_of(&png()),
            }})
        );
        let result = &ms[2]["content"][0];
        assert_eq!(result["type"], "tool_result");
        let blocks = result["content"].as_array().unwrap();
        let kinds: Vec<&str> = blocks.iter().map(|b| b["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["text", "image", "document"]);
        assert_eq!(blocks[2]["source"]["media_type"], "application/pdf");
        assert_eq!(blocks[2]["title"], "spec.pdf");
    }

    #[test]
    fn chat_completions_sends_images_as_data_urls_and_tool_images_after_the_results() {
        let mut req = with_images();
        // A PDF never reaches this wire: `for_wire` says it in a line.
        req.messages[2].parts.truncate(1);
        let body = chat_body_plain(&req);
        let ms = body["messages"].as_array().unwrap();
        let roles: Vec<&str> = ms.iter().map(|m| m["role"].as_str().unwrap()).collect();
        assert_eq!(
            roles,
            ["system", "user", "assistant", "tool", "user", "assistant"]
        );
        let url = format!("data:image/png;base64,{}", data_of(&png()));
        assert_eq!(
            ms[1]["content"][0],
            json!({"type": "text", "text": "read it"})
        );
        assert_eq!(
            ms[1]["content"][1],
            json!({"type": "image_url", "image_url": {"url": url}})
        );
        // A tool message takes text alone.
        assert_eq!(ms[3]["content"], "fn main() {}");
        assert_eq!(
            ms[4]["content"][0]["text"],
            "From the result of call_1: shot.png, 1 KB"
        );
        assert_eq!(ms[4]["content"][1]["image_url"]["url"], url.as_str());
    }

    #[test]
    fn responses_says_each_part_in_a_line_until_its_proof() {
        let body = responses_body(&with_images());
        let text = body.to_string();
        assert!(
            !text.contains(&data_of(&png())),
            "no image goes on this wire yet"
        );
        assert_eq!(
            body["input"][0]["content"],
            "read it\n[image omitted: shot.png, 1 KB]"
        );
        assert!(
            body["input"][2]["output"]
                .as_str()
                .unwrap()
                .contains("[document omitted: spec.pdf, 1 KB"),
            "{text}"
        );
        let conn = crate::config::connection_template("openai").unwrap();
        assert_eq!(
            HttpProvider::new(&conn, "k".into()).takes(),
            crate::media::Takes::RESPONSES
        );
    }

    /// What a provider was sent, as JSON, from a local fake server.
    async fn sent(conn: crate::config::ConnectionConfig, req: CompletionRequest) -> Value {
        let (base, server) = fake_server("data: [DONE]\n\n");
        let mut conn = conn;
        conn.base_url = base;
        let p = HttpProvider::new(&conn, "k".into());
        drop(p.stream(req).await.unwrap());
        let raw = server.join().unwrap();
        let body = &raw[raw.find("\r\n\r\n").unwrap() + 4..];
        serde_json::from_str(body).unwrap()
    }

    #[tokio::test]
    async fn a_local_anthropic_server_is_sent_the_image() {
        let conn = crate::config::connection_template("anthropic").unwrap();
        let mut req = with_images();
        req.model = "claude-opus-5-5".into();
        let body = sent(conn, req).await;
        let image = &body["messages"][0]["content"][1];
        assert_eq!(image["type"], "image");
        assert_eq!(image["source"]["data"], data_of(&png()).as_str());
        assert_eq!(
            body["messages"][2]["content"][0]["content"][2]["type"],
            "document"
        );
    }

    #[tokio::test]
    async fn a_local_openrouter_server_is_sent_the_image() {
        let conn = crate::config::connection_template("openrouter").unwrap();
        let mut req = with_images();
        req.messages[2].parts.truncate(1);
        req.model = "openai/gpt-5".into();
        let body = sent(conn, req).await;
        let url = body["messages"][1]["content"][1]["image_url"]["url"]
            .as_str()
            .unwrap();
        assert_eq!(url, format!("data:image/png;base64,{}", data_of(&png())));
        assert_eq!(body["messages"][4]["role"], "user");
    }

    #[test]
    fn openrouter_says_which_models_read_images() {
        let list = parse_models_json(
            r#"{"data":[
                {"id":"a/sees","architecture":{"input_modalities":["text","image"],"output_modalities":["text"]}},
                {"id":"a/blind","architecture":{"input_modalities":["text"],"output_modalities":["text"]}},
                {"id":"a/unsaid"}
            ]}"#,
        )
        .unwrap();
        let images: Vec<Option<bool>> = list.iter().map(|m| m.images).collect();
        assert_eq!(images, [Some(true), Some(false), None]);
    }

    fn chat_body_plain(req: &CompletionRequest) -> Value {
        chat_body(req, false)
    }

    fn reasoned_turn(model: &str) -> Message {
        Message {
            reasoning_details: Some(crate::llm::ReasoningEcho {
                model: model.into(),
                details: vec![json!({"type": "reasoning.text", "text": "t", "signature": "sig"})],
            }),
            ..Message::plain("assistant", "reply")
        }
    }

    fn reasoned(messages: Vec<Message>, model: &str, reasoning: bool) -> String {
        let req = CompletionRequest {
            model: model.into(),
            messages,
            ..tool_loop()
        };
        serde_json::to_string(&chat_body(&req, reasoning)).unwrap()
    }

    /// Back within the tool loop, for the model that wrote it.
    #[test]
    fn reasoning_goes_back_to_the_model_that_wrote_it_within_its_loop() {
        let asked = Message::plain("user", "q");
        let result = Message::plain("tool", "out");
        let turn = vec![asked.clone(), reasoned_turn("m"), result.clone()];
        assert!(reasoned(turn.clone(), "m", true).contains(r#""signature":"sig""#));
        // No user turn since: the loop is the whole conversation.
        assert!(reasoned(vec![reasoned_turn("m")], "m", true).contains("sig"));
        // A server that is not OpenRouter's is sent nothing it may refuse.
        assert!(!reasoned(turn.clone(), "m", false).contains("reasoning_details"));
        // Another hat's model has no use for it, and it would be refused.
        assert!(!reasoned(turn, "other", true).contains("reasoning_details"));
        // A finished turn's stays out: every past turn's on every request.
        let later = vec![asked.clone(), reasoned_turn("m"), asked];
        assert!(!reasoned(later, "m", true).contains("reasoning_details"));
    }

    /// The whole HTTP path — headers, body, SSE, tool-call reassembly — against
    /// a local, keyless server. Every earlier provider test skipped HTTP.
    #[tokio::test]
    async fn a_local_server_round_trips_a_streamed_tool_call() {
        use futures_util::StreamExt;
        let sse = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"path\\\":\\\"a.rs\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":50,\"completion_tokens\":7}}\n\n",
            "data: [DONE]\n\n",
        );
        let (base, server) = fake_server(sse);
        let mut conn = crate::config::connection_template("ollama").unwrap();
        conn.base_url = base;
        let p = HttpProvider::new(&conn, String::new());
        let mut stream = p.stream(tool_loop()).await.unwrap();
        let mut calls = crate::llm::ToolCallAccumulator::default();
        let mut usage = None;
        while let Some(d) = stream.next().await {
            match d.unwrap() {
                StreamDelta::ToolCall {
                    stream_key,
                    id,
                    name,
                    arguments,
                } => calls.push_keyed(stream_key.as_deref(), &id, &name, &arguments),
                StreamDelta::Usage(u) => usage = Some(u),
                _ => {}
            }
        }
        let calls = calls.finish();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "read_file");
        assert_eq!(calls[0].arguments, r#"{"path":"a.rs"}"#);
        assert_eq!(usage.unwrap().input_tokens, 50);
        let req = server.join().unwrap();
        assert!(req.starts_with("POST /v1/chat/completions"), "{req}");
        assert!(
            !req.to_ascii_lowercase().contains("authorization:"),
            "a keyless local server gets no auth header: {req}"
        );
        assert!(req.contains("\"call_1\"") || req.contains("\"c1\"") || req.contains("read_file"));
    }

    #[tokio::test]
    async fn a_stopped_local_server_says_so() {
        // Bind then drop: the port is closed, so the connect is refused.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut conn = crate::config::connection_template("ollama").unwrap();
        conn.base_url = format!("http://127.0.0.1:{port}/v1");
        let p = HttpProvider::new(&conn, String::new());
        let err = match p.stream(tool_loop()).await {
            Ok(_) => panic!("a closed port must not stream"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("is it running?"), "{err}");
    }

    #[test]
    fn anthropic_endpoints_live_under_v1() {
        let conn = crate::config::connection_template("anthropic").unwrap();
        let p = HttpProvider::new(&conn, "k".into());
        assert_eq!(p.endpoint(), "https://api.anthropic.com/v1/messages");
        // A connection saved from the old template is corrected.
        let mut old = conn.clone();
        old.base_url = "https://api.anthropic.com".into();
        assert_eq!(
            HttpProvider::new(&old, "k".into()).endpoint(),
            "https://api.anthropic.com/v1/messages"
        );
    }

    #[test]
    fn parse_openrouter_models_list() {
        let json = include_str!("../../fixtures/openrouter_models.json");
        let models = parse_models_json(json).unwrap();
        assert_eq!(models[0].id, "anthropic/claude-sonnet-4.6");
        assert_eq!(models[0].context_length, Some(200000));
    }

    #[test]
    fn openrouter_is_asked_for_the_accounts_models() {
        let base = "https://openrouter.ai/api/v1";
        assert!(is_openrouter(base) && !is_openrouter("https://api.x.ai/v1"));
        assert_eq!(account_models_url(base), format!("{base}/models/user"));
        assert_eq!(
            tool_models_url(base),
            format!("{base}/models?supported_parameters=tools")
        );
    }

    /// The model picker lists what can chat: not batch routes, which answer
    /// hours later, and not models that draw or speak.
    #[test]
    fn only_models_that_converse_are_listed() {
        let json = r#"{"data":[
            {"id":"deepseek/deepseek-v4.1-flash","architecture":{"output_modalities":["text"]}},
            {"id":"deepseek/deepseek-v4.1-flash:batch","architecture":{"output_modalities":["text"]}},
            {"id":"google/gemini-3-pro-image","architecture":{"output_modalities":["image","text"]}},
            {"id":"openai/gpt-audio","architecture":{"output_modalities":["text","audio"]}},
            {"id":"openrouter/auto","architecture":{"output_modalities":["text","image"]}},
            {"id":"vendor/tiny:free","architecture":{"output_modalities":["text"]}},
            {"id":"gpt-5.4"},
            {"id":"gpt-image-1"},
            {"id":"dall-e-3"},
            {"id":"text-embedding-3-small"},
            {"id":"whisper-1"},
            {"id":"tts-1"},
            {"id":"gpt-realtime"},
            {"id":"omni-moderation-latest"},
            {"id":"qwen3-coder:30b"}
        ]}"#;
        let ids: Vec<String> = parse_models_json(json)
            .unwrap()
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(
            ids,
            [
                "deepseek/deepseek-v4.1-flash",
                "openrouter/auto",
                "vendor/tiny:free",
                "gpt-5.4",
                "qwen3-coder:30b"
            ]
        );
    }

    #[tokio::test]
    #[ignore = "set RYTER_LIVE=1 and XAI_API_KEY or OPENROUTER_API_KEY"]
    async fn live_list_models() {
        if std::env::var("RYTER_LIVE").as_deref() != Ok("1") {
            return;
        }
        let cfg = crate::config::Config::default();
        let (name, env) = if std::env::var("XAI_API_KEY").is_ok() {
            ("spacexsi", "XAI_API_KEY")
        } else {
            ("openrouter", "OPENROUTER_API_KEY")
        };
        let key = std::env::var(env).expect("live key");
        let conn = &cfg.connections[name];
        let p = HttpProvider::new(conn, key);
        let models = p.list_models().await.expect("list_models");
        assert!(!models.is_empty(), "provider returned no models");
    }
}
