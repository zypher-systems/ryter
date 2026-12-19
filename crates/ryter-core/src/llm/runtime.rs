//! What a local model server says about itself: the context length it
//! really runs a model at, and whether it is up with a model loaded.
//!
//! A local server's OpenAI-style `/v1/models` names its models and nothing
//! more, so the window fell to the 200k guess, and compaction waited for a
//! context the server had long since cut. Ollama (`/api/show`, `/api/ps`),
//! LM Studio (`/api/v0/models`) and llama.cpp's server (`/props`) each say
//! more under their own API. What they say fills the catalog's slot of the
//! window precedence ([`crate::agent`]'s `stated_window`): a window you set
//! yourself still wins over it.
//!
//! Only connections that are local are asked: kind `local`, or a
//! chat-completions server on this machine's loopback address. Nothing
//! here leaves the machine the connection already points at.

use std::time::Duration;

use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config::ConnectionConfig;
use crate::llm::ModelInfo;

/// How long one question to the runtime may take. It is on this machine
/// (or the user's own box): one that takes longer is not answering.
const ASK_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the connection itself may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// The local model servers Ryter can ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalRuntime {
    /// Ollama.
    Ollama,
    /// LM Studio.
    LmStudio,
    /// llama.cpp's `llama-server`.
    LlamaCpp,
}

impl LocalRuntime {
    /// Its name, as both screens show it.
    pub fn name(self) -> &'static str {
        match self {
            LocalRuntime::Ollama => "Ollama",
            LocalRuntime::LmStudio => "LM Studio",
            LocalRuntime::LlamaCpp => "llama.cpp",
        }
    }

    /// The runtime a port is the default of: Ollama's 11434, LM Studio's
    /// 1234, llama-server's 8080. Only the order the runtimes are asked
    /// in: each answer is checked for its runtime's own shape.
    fn by_port(port: u16) -> Option<Self> {
        match port {
            11434 => Some(LocalRuntime::Ollama),
            1234 => Some(LocalRuntime::LmStudio),
            8080 => Some(LocalRuntime::LlamaCpp),
            _ => None,
        }
    }
}

/// Where a model's window came from, when its runtime said it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeFacts {
    /// The runtime's name (`Ollama`).
    pub runtime: String,
    /// Where it was read from: `ps` (the length Ollama's `/api/ps` says a
    /// loaded model runs at), `num_ctx`, `loaded_context_length` or `n_ctx`.
    /// Only a length the model really runs at: never a model's trained
    /// maximum, which a runtime does not run it at unless told to.
    pub source: String,
    /// Whether the model is loaded now, where the runtime says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loaded: Option<bool>,
    /// The words both screens show beside the window: `from Ollama's
    /// num_ctx · loaded`.
    pub note: String,
}

impl RuntimeFacts {
    fn new(runtime: LocalRuntime, source: &str, loaded: Option<bool>) -> Self {
        let state = match loaded {
            Some(true) => " · loaded",
            Some(false) => " · not loaded",
            None => "",
        };
        Self {
            runtime: runtime.name().into(),
            source: source.into(),
            loaded,
            note: format!("from {}'s {source}{state}", runtime.name()),
        }
    }
}

/// The mark beside a window that came from the runtime, in /models'
/// table and the window's model menu.
pub const RUNTIME_MARK: &str = "live";

/// How a local server stands, for `/provider` and Settings > Connections.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuntimeState {
    /// The runtime that answered, or the one the port is the default of
    /// when nothing did.
    pub runtime: Option<String>,
    /// Something answered at the address.
    pub reachable: bool,
    /// The models it has loaded now, where it says.
    pub loaded: Vec<String>,
    /// The line both screens show.
    pub line: String,
}

impl RuntimeState {
    fn new(runtime: Option<LocalRuntime>, reachable: bool, loaded: Vec<String>) -> Self {
        let line = state_line(runtime, reachable, &loaded);
        Self {
            runtime: runtime.map(|r| r.name().to_string()),
            reachable,
            loaded,
            line,
        }
    }
}

/// `Ollama · running · qwen3:8b loaded`, `LM Studio · running · no model
/// loaded`, `Ollama · not reachable`.
fn state_line(runtime: Option<LocalRuntime>, reachable: bool, loaded: &[String]) -> String {
    let name = runtime.map_or("local server", LocalRuntime::name);
    if !reachable {
        return format!("{name} · not reachable");
    }
    if runtime.is_none() {
        return "local server · running · not Ollama, LM Studio or llama.cpp".into();
    }
    match loaded {
        [] => format!("{name} · running · no model loaded"),
        [one] => format!("{name} · running · {one} loaded"),
        many => format!("{name} · running · {} models loaded", many.len()),
    }
}

/// Whether `conn` may be a local runtime worth asking: kind `local`, or an
/// OpenAI-compatible server on a loopback address. Cloud kinds never are.
pub fn may_be_local(conn: &ConnectionConfig) -> bool {
    if conn.is_local() {
        return true;
    }
    conn.kind == "openai_compat"
        && reqwest::Url::parse(&conn.base_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .is_some_and(|h| {
                let h = h.trim_start_matches('[').trim_end_matches(']');
                h.eq_ignore_ascii_case("localhost")
                    || h.parse::<std::net::IpAddr>()
                        .is_ok_and(|ip| ip.is_loopback())
            })
}

/// The runtime's own root: the base URL without the `/v1` the OpenAI API
/// lives under.
fn root_of(base_url: &str) -> String {
    let b = base_url.trim_end_matches('/');
    b.strip_suffix("/v1").unwrap_or(b).to_string()
}

/// The order to ask the runtimes in: the port's own first.
fn order(base_url: &str) -> Vec<LocalRuntime> {
    let all = [
        LocalRuntime::Ollama,
        LocalRuntime::LmStudio,
        LocalRuntime::LlamaCpp,
    ];
    let first = port_guess(base_url);
    first
        .into_iter()
        .chain(all.into_iter().filter(|r| Some(*r) != first))
        .collect()
}

fn port_guess(base_url: &str) -> Option<LocalRuntime> {
    reqwest::Url::parse(base_url)
        .ok()
        .and_then(|u| u.port_or_known_default())
        .and_then(LocalRuntime::by_port)
}

/// Asks one local server.
struct Asker {
    client: reqwest::Client,
    root: String,
    headers: HeaderMap,
}

impl Asker {
    /// An asker built with the network settings in `net` (its proxy, or
    /// none, and its CA file), as every client is: it carries the
    /// connection's key, so it never goes out on a client the settings
    /// don't shape. `None` when that client can't be built, said in the
    /// log with why; there is no plainer client to fall back to.
    fn new(net: &crate::net::Net, conn: &ConnectionConfig, api_key: &str) -> Option<Self> {
        let mut headers = HeaderMap::new();
        if !api_key.is_empty() {
            if let Ok(v) = HeaderValue::from_str(&format!("Bearer {api_key}")) {
                headers.insert(AUTHORIZATION, v);
            }
        }
        let client = net
            .apply_async(reqwest::Client::builder())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(ASK_TIMEOUT)
            .build()
            .map_err(|e| {
                crate::diag::log::warn(
                    "runtime",
                    &format!(
                        "no client to ask the local runtime at {} with, so it reads as not reachable: {}",
                        root_of(&conn.base_url),
                        crate::net::describe(&e)
                    ),
                );
            })
            .ok()?;
        Some(Self {
            client,
            root: root_of(&conn.base_url),
            headers,
        })
    }

    /// JSON at `path`, or why not. `Err(true)` is an answer that was not
    /// JSON or not a success (the server is there); `Err(false)` is no
    /// answer at all.
    async fn get(&self, path: &str) -> Result<Value, bool> {
        self.send(self.client.get(format!("{}{path}", self.root)))
            .await
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value, bool> {
        self.send(self.client.post(format!("{}{path}", self.root)).json(&body))
            .await
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<Value, bool> {
        let resp = req
            .headers(self.headers.clone())
            .send()
            .await
            .map_err(|_| false)?;
        if !resp.status().is_success() {
            return Err(true);
        }
        let text = resp.text().await.map_err(|_| true)?;
        serde_json::from_str(&text).map_err(|_| true)
    }

    /// The runtime at this address, by the shape of its own answer, with
    /// that answer; and whether anything answered at all.
    async fn detect(&self, base_url: &str) -> (Option<(LocalRuntime, Value)>, bool) {
        let mut reachable = false;
        for r in order(base_url) {
            let got = match r {
                LocalRuntime::Ollama => self.get("/api/version").await,
                LocalRuntime::LmStudio => self.get("/api/v0/models").await,
                LocalRuntime::LlamaCpp => self.get("/props").await,
            };
            match got {
                Ok(v) if is_shape(r, &v) => return (Some((r, v)), true),
                Ok(_) | Err(true) => reachable = true,
                // Nothing listens there: no other runtime will either.
                Err(false) => return (None, reachable),
            }
        }
        (None, reachable)
    }

    /// Ollama's loaded models, from `/api/ps`: each name, with the length
    /// it runs at where Ollama says (`context_length`, newer versions).
    async fn ollama_loaded(&self) -> Option<Vec<(String, Option<u64>)>> {
        let v = self.get("/api/ps").await.ok()?;
        Some(
            v.get("models")?
                .as_array()?
                .iter()
                .filter_map(|m| {
                    let name = m
                        .get("name")
                        .or_else(|| m.get("model"))
                        .and_then(Value::as_str)?;
                    let ctx = m
                        .get("context_length")
                        .and_then(Value::as_u64)
                        .filter(|n| *n > 0);
                    Some((name.to_string(), ctx))
                })
                .collect(),
        )
    }
}

/// Whether `v` is `r`'s own answer to the question [`Asker::detect`] asks it.
fn is_shape(r: LocalRuntime, v: &Value) -> bool {
    match r {
        LocalRuntime::Ollama => v.get("version").is_some_and(Value::is_string),
        LocalRuntime::LmStudio => v.get("data").and_then(Value::as_array).is_some_and(|d| {
            d.iter()
                .all(|m| m.get("max_context_length").is_some() || m.get("state").is_some())
        }),
        LocalRuntime::LlamaCpp => v
            .get("default_generation_settings")
            .is_some_and(Value::is_object),
    }
}

/// Ollama's window for a model, from its `/api/show`: the `num_ctx` its
/// parameters set, which is what Ollama runs it at. Without one Ollama runs
/// it at the server's default (`OLLAMA_CONTEXT_LENGTH`, often 4096), which
/// no API says, not at the model's own `*.context_length`: that is only the
/// most it was trained for, so it is not taken as the window.
pub(crate) fn ollama_window(show: &Value) -> Option<(u64, &'static str)> {
    let num_ctx = show
        .get("parameters")
        .and_then(Value::as_str)
        .and_then(|p| {
            p.lines().find_map(|l| {
                let mut w = l.split_whitespace();
                (w.next() == Some("num_ctx"))
                    .then(|| {
                        w.next()
                            .and_then(|n| n.trim_matches('"').parse::<u64>().ok())
                    })
                    .flatten()
            })
        })
        .filter(|n| *n > 0);
    num_ctx.map(|n| (n, "num_ctx"))
}

/// LM Studio's window for a row of `/api/v0/models`: the length it is
/// loaded at, and whether it is loaded. A model that is not loaded has no
/// window yet: LM Studio loads it at its own default length when asked,
/// not at `max_context_length`, the most it can take.
pub(crate) fn lmstudio_window(row: &Value) -> Option<(u64, &'static str, Option<bool>)> {
    let loaded = row
        .get("state")
        .and_then(Value::as_str)
        .map(|s| s == "loaded");
    if loaded == Some(false) {
        return None;
    }
    row.get("loaded_context_length")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
        .map(|n| (n, "loaded_context_length", loaded))
}

/// llama-server's window, from `/props`.
pub(crate) fn llamacpp_window(props: &Value) -> Option<u64> {
    props
        .get("default_generation_settings")
        .and_then(|d| d.get("n_ctx"))
        .or_else(|| props.get("n_ctx"))
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
}

/// Fill each listed model's window from its runtime, where `conn` is a
/// local runtime that says what it runs the model at. A model the runtime
/// does not say that of keeps what the list said, and its window stays the
/// assumed one until it does (an Ollama model once it is loaded, through
/// `/api/ps`). Nothing is asked of a connection that is not local.
pub async fn inspect(conn: &ConnectionConfig, api_key: &str, models: &mut [ModelInfo]) {
    if models.is_empty() || !may_be_local(conn) {
        return;
    }
    let Some(ask) = Asker::new(&crate::net::current(), conn, api_key) else {
        return;
    };
    let Some((runtime, first)) = ask.detect(&conn.base_url).await.0 else {
        return;
    };
    let set = |m: &mut ModelInfo, n: u64, source: &str, loaded: Option<bool>| {
        m.context_length = Some(n);
        m.runtime = Some(RuntimeFacts::new(runtime, source, loaded));
    };
    match runtime {
        LocalRuntime::Ollama => {
            let loaded = ask.ollama_loaded().await;
            let shows = futures_util::future::join_all(
                models
                    .iter()
                    .map(|m| ask.post("/api/show", json!({ "model": m.id }))),
            )
            .await;
            for (m, show) in models.iter_mut().zip(shows) {
                let running = loaded.as_ref().map(|l| {
                    l.iter().find(|(x, _)| {
                        x == &m.id
                            || x.strip_suffix(":latest") == Some(&m.id)
                            || m.id.strip_suffix(":latest") == Some(x)
                    })
                });
                let is_loaded = running.map(|r| r.is_some());
                // Loaded: the length Ollama says it runs at, first.
                if let Some(n) = running.flatten().and_then(|(_, ctx)| *ctx) {
                    set(m, n, "ps", Some(true));
                    continue;
                }
                if let Some((n, source)) = show.ok().as_ref().and_then(ollama_window) {
                    set(m, n, source, is_loaded);
                }
            }
        }
        LocalRuntime::LmStudio => {
            let rows = first
                .get("data")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for m in models.iter_mut() {
                let found = rows
                    .iter()
                    .find(|r| r.get("id").and_then(Value::as_str) == Some(m.id.as_str()))
                    .and_then(lmstudio_window);
                if let Some((n, source, loaded)) = found {
                    set(m, n, source, loaded);
                }
            }
        }
        LocalRuntime::LlamaCpp => {
            // One model per server: what it serves is loaded, at its n_ctx.
            if let Some(n) = llamacpp_window(&first) {
                for m in models.iter_mut() {
                    set(m, n, "n_ctx", Some(true));
                }
            }
        }
    }
}

/// How `conn`'s local server stands, or `None` for a connection that is not
/// local.
pub async fn state(conn: &ConnectionConfig, api_key: &str) -> Option<RuntimeState> {
    state_with(&crate::net::current(), conn, api_key).await
}

/// [`state`], with the network settings in `net`.
async fn state_with(
    net: &crate::net::Net,
    conn: &ConnectionConfig,
    api_key: &str,
) -> Option<RuntimeState> {
    if !may_be_local(conn) {
        return None;
    }
    // A client the settings can't build reaches nothing.
    let Some(ask) = Asker::new(net, conn, api_key) else {
        return Some(RuntimeState::new(
            port_guess(&conn.base_url),
            false,
            Vec::new(),
        ));
    };
    let (found, reachable) = ask.detect(&conn.base_url).await;
    Some(match found {
        None => RuntimeState::new(
            if reachable {
                None
            } else {
                port_guess(&conn.base_url)
            },
            reachable,
            Vec::new(),
        ),
        Some((r, first)) => {
            let loaded = match r {
                LocalRuntime::Ollama => ask
                    .ollama_loaded()
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect(),
                LocalRuntime::LmStudio => first
                    .get("data")
                    .and_then(Value::as_array)
                    .map(|d| {
                        d.iter()
                            .filter(|m| m.get("state").and_then(Value::as_str) == Some("loaded"))
                            .filter_map(|m| m.get("id").and_then(Value::as_str))
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default(),
                LocalRuntime::LlamaCpp => {
                    // The served model, by its file's name where it says.
                    let path = first
                        .get("model_path")
                        .and_then(Value::as_str)
                        .and_then(|p| p.rsplit(['/', '\\']).next())
                        .filter(|p| !p.is_empty())
                        .unwrap_or("its model");
                    vec![path.to_string()]
                }
            };
            RuntimeState::new(Some(r), true, loaded)
        }
    })
}

/// [`state`] on a runtime of its own, for a screen's thread.
pub fn state_blocking(conn: &ConnectionConfig, api_key: &str) -> Option<RuntimeState> {
    if !may_be_local(conn) {
        return None;
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    rt.block_on(state(conn, api_key))
}

/// A fake local server for the tests: answers `METHOD /path` from a table,
/// 404 for anything else, and keeps what it was asked.
#[cfg(test)]
pub(crate) mod fake {
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    /// `(method, path, body)` it answers 200 with.
    pub(crate) type Route = (&'static str, &'static str, String);

    /// Requests seen: `METHOD /path body`.
    pub(crate) type Seen = Arc<Mutex<Vec<String>>>;

    /// Start one. Returns its address (`http://127.0.0.1:port`) and what it
    /// sees. `show` answers `POST /api/show` by the model in the body.
    pub(crate) fn serve(routes: Vec<Route>, show: Vec<(&'static str, String)>) -> (String, Seen) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen: Seen = Arc::default();
        let log = seen.clone();
        std::thread::spawn(move || {
            for sock in listener.incoming() {
                let Ok(mut sock) = sock else { continue };
                let req = read_request(&mut sock);
                let line = req.lines().next().unwrap_or_default().to_string();
                let mut parts = line.split_whitespace();
                let (method, path) = (
                    parts.next().unwrap_or_default().to_string(),
                    parts.next().unwrap_or_default().to_string(),
                );
                let body = req.split("\r\n\r\n").nth(1).unwrap_or_default().to_string();
                log.lock().unwrap().push(format!("{method} {path} {body}"));
                let answer = if method == "POST" && path == "/api/show" {
                    let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
                    let model = v["model"].as_str().unwrap_or_default().to_string();
                    show.iter()
                        .find(|(m, _)| *m == model)
                        .map(|(_, b)| b.clone())
                } else {
                    routes
                        .iter()
                        .find(|(m, p, _)| *m == method && *p == path)
                        .map(|(_, _, b)| b.clone())
                };
                let resp = match answer {
                    Some(b) => format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{b}",
                        b.len()
                    ),
                    None => "HTTP/1.1 404 Not Found\r\ncontent-length: 9\r\nconnection: close\r\n\r\nnot found".into(),
                };
                let _ = sock.write_all(resp.as_bytes());
            }
        });
        (format!("http://{addr}"), seen)
    }

    fn read_request(sock: &mut std::net::TcpStream) -> String {
        let mut buf = vec![0u8; 65_536];
        let mut req = String::new();
        loop {
            let Ok(n) = sock.read(&mut buf) else { break };
            req.push_str(&String::from_utf8_lossy(&buf[..n]));
            if let Some(h) = req.find("\r\n\r\n") {
                let len = req[..h]
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse::<usize>().ok())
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
        req
    }

    /// An Ollama: `qwen3:8b` with `num_ctx 8192` set over a 40k model,
    /// loaded (an older Ollama's `/api/ps`, with no length); `llama3:70b`
    /// with no num_ctx over its own 128k, not loaded; `gemma3:4b` with no
    /// num_ctx, loaded at the server's default 4096, which `/api/ps` says.
    pub(crate) fn ollama() -> (String, Seen) {
        serve(
            vec![
                ("GET", "/api/version", r#"{"version":"0.12.3"}"#.into()),
                (
                    "GET",
                    "/api/ps",
                    r#"{"models":[{"name":"qwen3:8b","model":"qwen3:8b","size":1},{"name":"gemma3:4b","model":"gemma3:4b","size":1,"context_length":4096}]}"#.into(),
                ),
                (
                    "GET",
                    "/v1/models",
                    r#"{"object":"list","data":[{"id":"qwen3:8b","object":"model"},{"id":"llama3:70b","object":"model"},{"id":"gemma3:4b","object":"model"}]}"#.into(),
                ),
            ],
            vec![
                (
                    "qwen3:8b",
                    r#"{"parameters":"stop                           \"<|im_end|>\"\nnum_ctx                        8192\ntemperature                    0.6","model_info":{"general.architecture":"qwen3","qwen3.context_length":40960}}"#.into(),
                ),
                (
                    "llama3:70b",
                    r#"{"parameters":"stop \"<|eot_id|>\"","model_info":{"llama.context_length":131072}}"#.into(),
                ),
                (
                    "gemma3:4b",
                    r#"{"parameters":"stop \"<end_of_turn>\"","model_info":{"gemma3.context_length":131072}}"#.into(),
                ),
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(base: &str) -> ConnectionConfig {
        let mut c = crate::config::connection_template("ollama").unwrap();
        c.base_url = format!("{base}/v1");
        c
    }

    fn listed(ids: &[&str]) -> Vec<ModelInfo> {
        ids.iter().map(|id| ModelInfo::named(*id, None)).collect()
    }

    /// Ollama runs a model at its `num_ctx`; without one, at the server's
    /// default, which `/api/show` does not say. The model's own
    /// `context_length` is the most it was trained for, not what it runs at,
    /// so it is never the window (#222's review).
    #[test]
    fn ollama_takes_num_ctx_and_never_the_trained_length() {
        let show = json!({
            "parameters": "num_ctx                        8192\nstop \"x\"",
            "model_info": {"qwen3.context_length": 40960}
        });
        assert_eq!(ollama_window(&show), Some((8192, "num_ctx")));
        let show =
            json!({"parameters": "stop \"x\"", "model_info": {"llama.context_length": 131072}});
        assert_eq!(ollama_window(&show), None);
        assert_eq!(ollama_window(&json!({})), None);
    }

    /// LM Studio says the length a loaded model runs at. One not loaded has
    /// none yet: it loads at LM Studio's default, not at its most.
    #[test]
    fn lmstudio_says_only_the_loaded_length() {
        let row = json!({"id":"m","state":"loaded","max_context_length":32768,"loaded_context_length":4096});
        assert_eq!(
            lmstudio_window(&row),
            Some((4096, "loaded_context_length", Some(true)))
        );
        let row = json!({"id":"m","state":"not-loaded","max_context_length":32768});
        assert_eq!(lmstudio_window(&row), None);
        let row = json!({"id":"m","state":"loaded","max_context_length":32768});
        assert_eq!(lmstudio_window(&row), None, "loaded, but at no said length");
    }

    #[test]
    fn only_local_connections_are_asked() {
        let mut c = local("http://127.0.0.1:9");
        assert!(may_be_local(&c));
        c.kind = "openai_compat".into();
        assert!(may_be_local(&c), "a compatible server on loopback");
        c.base_url = "http://[::1]:8080/v1".into();
        assert!(may_be_local(&c));
        c.base_url = "https://api.example.com/v1".into();
        assert!(!may_be_local(&c));
        let cloud = crate::config::connection_template("openrouter").unwrap();
        assert!(!may_be_local(&cloud));
        let mut tricked = crate::config::connection_template("openai").unwrap();
        tricked.base_url = "http://localhost:11434/v1".into();
        assert!(!may_be_local(&tricked), "a cloud kind is never asked");
    }

    #[test]
    fn the_port_sets_who_is_asked_first() {
        assert_eq!(order("http://localhost:1234/v1")[0], LocalRuntime::LmStudio);
        assert_eq!(order("http://localhost:8080/v1")[0], LocalRuntime::LlamaCpp);
        assert_eq!(order("http://localhost:11434/v1")[0], LocalRuntime::Ollama);
        assert_eq!(order("http://localhost:5000/v1").len(), 3);
        assert_eq!(root_of("http://h:1/v1/"), "http://h:1");
    }

    #[tokio::test]
    async fn an_ollama_model_takes_its_num_ctx() {
        let (base, seen) = fake::ollama();
        let mut models = listed(&["qwen3:8b", "llama3:70b", "gone:1b", "gemma3:4b"]);
        inspect(&local(&base), "", &mut models).await;
        assert_eq!(models[0].context_length, Some(8192));
        let f = models[0].runtime.as_ref().unwrap();
        assert_eq!(f.runtime, "Ollama");
        assert_eq!(f.loaded, Some(true));
        assert_eq!(f.note, "from Ollama's num_ctx · loaded");
        // No num_ctx and not loaded: Ollama will run it at its server
        // default, which it does not say. Not its trained 128k: the window
        // stays unsaid, and so assumed.
        assert_eq!(models[1].context_length, None);
        assert!(models[1].runtime.is_none());
        // One the runtime says nothing of keeps what the list said.
        assert_eq!(models[2].context_length, None);
        assert!(models[2].runtime.is_none());
        // Loaded with no num_ctx: /api/ps says the length it runs at.
        assert_eq!(models[3].context_length, Some(4096));
        assert_eq!(
            models[3].runtime.as_ref().unwrap().note,
            "from Ollama's ps · loaded"
        );
        let seen = seen.lock().unwrap();
        assert!(
            seen.iter()
                .any(|r| r.starts_with("POST /api/show") && r.contains("qwen3:8b"))
        );
    }

    #[tokio::test]
    async fn lm_studio_says_its_loaded_length() {
        let (base, _) = fake::serve(
            vec![(
                "GET",
                "/api/v0/models",
                r#"{"object":"list","data":[{"id":"qwen2.5-7b","type":"llm","state":"loaded","max_context_length":32768,"loaded_context_length":16384},{"id":"phi-4","type":"llm","state":"not-loaded","max_context_length":16384},{"id":"nomic-embed","type":"embeddings","state":"not-loaded","max_context_length":2048}]}"#.into(),
            )],
            vec![],
        );
        let mut c = local(&base);
        c.kind = "openai_compat".into();
        let mut models = listed(&["qwen2.5-7b", "phi-4"]);
        inspect(&c, "", &mut models).await;
        assert_eq!(models[0].context_length, Some(16_384));
        assert_eq!(
            models[0].runtime.as_ref().unwrap().note,
            "from LM Studio's loaded_context_length · loaded"
        );
        // Not loaded: no window yet, not its most (16k).
        assert_eq!(models[1].context_length, None);
        assert!(models[1].runtime.is_none());
        let st = state(&c, "").await.unwrap();
        assert_eq!(st.line, "LM Studio · running · qwen2.5-7b loaded");
    }

    /// #250: a runtime's id with spaces in it is never put in a URL: LM
    /// Studio's window comes from its list, matched by the whole id, and
    /// Ollama is asked about a model in the request's body, a JSON string.
    #[tokio::test]
    async fn an_id_with_spaces_is_asked_about_in_the_body_never_the_path() {
        let (base, seen) = fake::serve(
            vec![(
                "GET",
                "/api/v0/models",
                r#"{"object":"list","data":[{"id":"Qwen 3 8B Instruct","type":"llm","state":"loaded","loaded_context_length":8192}]}"#.into(),
            )],
            vec![],
        );
        let mut c = local(&base);
        c.kind = "openai_compat".into();
        let mut models = listed(&["Qwen 3 8B Instruct", "Qwen 3"]);
        inspect(&c, "", &mut models).await;
        assert_eq!(models[0].context_length, Some(8192));
        assert_eq!(models[1].context_length, None, "a whole id, not a prefix");
        let (base, seen_ollama) = fake::ollama();
        let mut models = listed(&["Qwen 3 8B Instruct"]);
        inspect(&local(&base), "", &mut models).await;
        for r in seen
            .lock()
            .unwrap()
            .iter()
            .chain(seen_ollama.lock().unwrap().iter())
        {
            let path = r.split(' ').nth(1).unwrap_or_default();
            assert!(!path.contains("Qwen") && !path.contains("%20"), "{r}");
        }
        assert!(
            seen_ollama
                .lock()
                .unwrap()
                .iter()
                .any(|r| r.starts_with("POST /api/show")
                    && r.contains(r#""model":"Qwen 3 8B Instruct""#))
        );
    }

    #[tokio::test]
    async fn llama_cpp_says_n_ctx() {
        let (base, _) = fake::serve(
            vec![(
                "GET",
                "/props",
                r#"{"default_generation_settings":{"n_ctx":4096,"params":{}},"total_slots":1,"model_path":"/models/gemma-3-4b-q4.gguf"}"#.into(),
            )],
            vec![],
        );
        let mut models = listed(&["gemma"]);
        inspect(&local(&base), "", &mut models).await;
        assert_eq!(models[0].context_length, Some(4096));
        assert_eq!(
            models[0].runtime.as_ref().unwrap().note,
            "from llama.cpp's n_ctx · loaded"
        );
        let st = state(&local(&base), "").await.unwrap();
        assert_eq!(st.line, "llama.cpp · running · gemma-3-4b-q4.gguf loaded");
    }

    #[tokio::test]
    async fn the_state_says_who_runs_and_what_is_loaded() {
        let (base, _) = fake::ollama();
        let st = state(&local(&base), "").await.unwrap();
        assert!(st.reachable);
        assert_eq!(st.runtime.as_deref(), Some("Ollama"));
        assert_eq!(
            st.loaded,
            vec!["qwen3:8b".to_string(), "gemma3:4b".to_string()]
        );
        assert_eq!(st.line, "Ollama · running · 2 models loaded");
        // A server that is none of the three answers, and is said to.
        let (other, _) = fake::serve(vec![], vec![]);
        let st = state(&local(&other), "").await.unwrap();
        assert!(st.reachable);
        assert_eq!(st.runtime, None);
        // Nothing listening: not reachable, named by its port where it can.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let st = state(&local(&format!("http://127.0.0.1:{port}")), "")
            .await
            .unwrap();
        assert!(!st.reachable);
        assert_eq!(st.line, "local server · not reachable");
        // A cloud connection is never asked.
        let cloud = crate::config::connection_template("openrouter").unwrap();
        assert!(state(&cloud, "").await.is_none());
    }

    #[tokio::test]
    async fn the_list_from_an_ollama_carries_the_runtime_window() {
        let (base, _) = fake::ollama();
        let p = crate::llm::HttpProvider::new(&local(&base), String::new());
        let models = crate::llm::Provider::list_models(&p).await.unwrap();
        let q = models.iter().find(|m| m.id == "qwen3:8b").unwrap();
        assert_eq!(q.context_length, Some(8192));
        assert_eq!(q.runtime.as_ref().unwrap().source, "num_ctx");
    }

    /// A plain HTTP proxy that answers every request 502 and keeps each
    /// request's head; its address.
    fn recording_proxy() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let heads = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = heads.clone();
        std::thread::spawn(move || {
            for sock in listener.incoming().flatten() {
                let mut reader = BufReader::new(sock.try_clone().unwrap());
                let mut head = String::new();
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) if line == "\r\n" => break,
                        Ok(_) => head.push_str(&line),
                    }
                }
                log.lock().unwrap().push(head);
                let mut sock = sock;
                let _ = sock.write_all(
                    b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                );
            }
        });
        (format!("http://{addr}"), heads)
    }

    /// With `[network] proxy = "none"`, the runtime's questions and the
    /// model list, each carrying the connection's key, go straight to the
    /// server and never through the environment's proxy (#243's review).
    /// The environment is the child process's own, set by this test: never
    /// the machine's, and never changed under tests running beside it.
    /// The servers are asked at `0.0.0.0`, this machine but not loopback
    /// by name or range, since loopback never goes through a proxy.
    #[tokio::test]
    async fn proxy_none_keeps_the_key_off_the_environments_proxy() {
        const CHILD: &str = "RYTER_RUNTIME_PROXY_CHILD";
        const MARK: &str = "RUNTIME-PROXY-B=";
        if std::env::var_os(CHILD).is_none() {
            let (proxy, heads) = recording_proxy();
            let home = tempfile::tempdir().unwrap();
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "llm::runtime::tests::proxy_none_keeps_the_key_off_the_environments_proxy",
                    "--nocapture",
                ])
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .env("HOME", home.path())
                .env("HTTP_PROXY", &proxy)
                .env("HTTPS_PROXY", &proxy)
                .env("ALL_PROXY", &proxy)
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success(),
                "{stdout}\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let b = stdout
                .lines()
                .find_map(|l| l.split(MARK).nth(1))
                .expect("the child names its server")
                .trim()
                .to_string();
            let heads = heads.lock().unwrap().join("\n");
            // The control: with no setting, the environment's proxy is used.
            assert!(heads.contains("control-key"), "{heads}");
            // With proxy none, nothing of B's, nor its key, reached the proxy.
            assert!(!heads.contains("secret-key"), "{heads}");
            assert!(!heads.contains(&b), "{b}: {heads}");
            return;
        }
        // The child: no setting yet, so the environment's proxy is used.
        let away = |base: String| base.replace("127.0.0.1", "0.0.0.0");
        let (a, a_seen) = fake::ollama();
        let a = away(a);
        let st = state(&local(&a), "control-key").await.unwrap();
        assert_ne!(st.runtime.as_deref(), Some("Ollama"), "{st:?}");
        assert!(a_seen.lock().unwrap().is_empty());
        crate::net::configure(&crate::config::NetworkConfig {
            proxy: Some(crate::net::PROXY_OFF.into()),
            ..Default::default()
        });
        let (b, b_seen) = fake::ollama();
        let b = away(b);
        println!("{MARK}{}", b.trim_start_matches("http://"));
        let st = state(&local(&b), "secret-key").await.unwrap();
        assert_eq!(st.runtime.as_deref(), Some("Ollama"), "{st:?}");
        let p = crate::llm::HttpProvider::new(&local(&b), "secret-key".into());
        let models = crate::llm::Provider::list_models(&p).await.unwrap();
        let q = models.iter().find(|m| m.id == "qwen3:8b").unwrap();
        assert_eq!(q.context_length, Some(8192));
        let seen = b_seen.lock().unwrap().join("\n");
        assert!(seen.contains("GET /v1/models"), "{seen}");
        assert!(seen.contains("POST /api/show"), "{seen}");
    }

    /// A proxy in settings, with no `no_proxy`, is for the world: a
    /// runtime on this machine is asked directly, and its key never
    /// reaches the proxy (#243's review).
    #[tokio::test]
    async fn a_settings_proxy_leaves_a_loopback_runtime_direct() {
        let (proxy, heads) = recording_proxy();
        let net = crate::net::Net::build(
            &crate::config::NetworkConfig {
                proxy: Some(proxy),
                ..Default::default()
            },
            &crate::net::ProcessEnv::default(),
            None,
        );
        assert!(net.proxied());
        let (base, seen) = fake::ollama();
        let st = state_with(&net, &local(&base), "secret-key").await.unwrap();
        assert!(st.reachable, "{st:?}");
        assert_eq!(st.runtime.as_deref(), Some("Ollama"), "{st:?}");
        assert!(!seen.lock().unwrap().is_empty());
        // `localhost` too.
        let port = base.rsplit(':').next().unwrap().trim_end_matches('/');
        let st = state_with(
            &net,
            &local(&format!("http://localhost:{port}")),
            "secret-key",
        )
        .await
        .unwrap();
        assert_eq!(st.runtime.as_deref(), Some("Ollama"), "{st:?}");
        let heads = heads.lock().unwrap().join("\n");
        assert!(heads.is_empty(), "the proxy was asked: {heads}");
    }

    /// The runtime's questions trust the CA file in the network settings:
    /// a server its CA signed is refused without it and answers with it.
    #[tokio::test]
    async fn the_runtime_trusts_the_settings_ca_file() {
        use crate::config::NetworkConfig;
        use crate::net::{Net, ProcessEnv};
        let pki = crate::net::tests::pki();
        let port = crate::net::tests::https_server(&pki);
        let conn = local(&format!("https://127.0.0.1:{port}"));
        let off = Some(crate::net::PROXY_OFF.to_string());
        let without = Net::build(
            &NetworkConfig {
                proxy: off.clone(),
                ..Default::default()
            },
            &ProcessEnv::default(),
            None,
        );
        let st = state_with(&without, &conn, "k").await.unwrap();
        assert!(!st.reachable, "{st:?}");
        let dir = tempfile::tempdir().unwrap();
        let ca = dir.path().join("corp-ca.pem");
        std::fs::write(&ca, &pki.ca_pem).unwrap();
        let with = Net::build(
            &NetworkConfig {
                ca_file: Some(ca.display().to_string()),
                proxy: off,
                ..Default::default()
            },
            &ProcessEnv::default(),
            None,
        );
        // It answers (`hello`, none of the three runtimes): reachable.
        let st = state_with(&with, &conn, "k").await.unwrap();
        assert!(st.reachable, "{st:?}");
    }
}
