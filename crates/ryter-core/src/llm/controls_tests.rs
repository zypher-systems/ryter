//! 0.77.0's controls on the wire, each through the real HTTP client to a
//! server on this machine: the effort each level sends on each wire,
//! `prompt_cache_key` only where it is taken, the hour's TTL, and the
//! keep-warm request. Nothing here reaches a real provider.

use std::io::{Read, Write};

use futures_util::StreamExt;
use serde_json::{Value, json};

use super::effort::{Level, levels_for};
use super::{CacheTtl, CompletionRequest, Message, Provider};
use crate::config::{ConnectionConfig, connection_template};

/// A one-request server: answers `body` as `content_type`, and hands back
/// the request it read, headers and body.
fn serve(content_type: &'static str, body: String) -> (String, std::thread::JoinHandle<String>) {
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
            "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        sock.write_all(resp.as_bytes()).unwrap();
        req
    });
    (format!("http://{addr}/v1"), handle)
}

/// The request's headers (lowercased names) and its JSON body.
fn split(raw: &str) -> (String, Value) {
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    (
        head.to_ascii_lowercase(),
        serde_json::from_str(body).unwrap(),
    )
}

/// A connection like the built-in `template`, aimed at `base`.
fn conn(template: &str, base: &str) -> ConnectionConfig {
    let mut c = connection_template(template).unwrap();
    c.base_url = base.into();
    c
}

/// A finished reply in each wire's own stream.
fn finished(backend: &str) -> String {
    match backend {
        "messages" => "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":3,\"output_tokens\":1}}}\n\n\
                       event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
            .into(),
        "responses" => "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":3,\"output_tokens\":1}}}\n\n".into(),
        _ => "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":1}}\n\ndata: [DONE]\n\n".into(),
    }
}

fn request(model: &str) -> CompletionRequest {
    CompletionRequest {
        model: model.into(),
        system: Some("sys".into()),
        messages: vec![Message::plain("user", "hi")],
        max_tokens: Some(64_000),
        cache_key: Some("session-1".into()),
        ..Default::default()
    }
}

/// What `req` sent to a server for a connection like `template`.
async fn sent(
    template: &str,
    kind: Option<&str>,
    backend: Option<&str>,
    req: CompletionRequest,
) -> (String, Value) {
    let mut c = conn(template, "");
    if let Some(k) = kind {
        c.kind = k.into();
    }
    if let Some(b) = backend {
        c.api_backend = b.into();
    }
    let (base, handle) = serve("text/event-stream", finished(&c.api_backend));
    c.base_url = base;
    let p = super::HttpProvider::new(&c, "k".into());
    let mut stream = p.stream(req).await.unwrap();
    while let Some(d) = stream.next().await {
        d.unwrap();
    }
    split(&handle.join().unwrap())
}

#[tokio::test]
async fn each_level_goes_out_as_each_wire_takes_it() {
    // Anthropic, Claude 4.6 and later: adaptive thinking at the effort.
    let model = "claude-opus-5-5";
    let levels = levels_for(&conn("anthropic", ""), model);
    assert_eq!(levels.first(), Some(&Level::Low));
    for level in levels {
        let mut req = request(model);
        req.reasoning = Some(level.as_str().into());
        let (_, body) = sent("anthropic", None, None, req).await;
        assert_eq!(body["thinking"], json!({"type": "adaptive"}), "{level}");
        assert_eq!(body["output_config"]["effort"], level.as_str());
    }
    // `none` on a model that runs without thinking when it is left out.
    let mut req = request("claude-opus-4-7");
    req.reasoning = Some("none".into());
    let (_, body) = sent("anthropic", None, None, req).await;
    assert!(body.get("thinking").is_none() && body.get("output_config").is_none());
    // Earlier Claude: a token budget per level.
    for (level, budget) in [
        ("low", 1024),
        ("medium", 8192),
        ("high", 16384),
        ("max", 32768),
    ] {
        let mut req = request("claude-sonnet-4-5");
        req.reasoning = Some(level.into());
        let (_, body) = sent("anthropic", None, None, req).await;
        assert_eq!(body["thinking"]["budget_tokens"], budget, "{level}");
    }
    // A level the model lacks is sent as the nearest it takes.
    let mut req = request("claude-sonnet-4-6");
    req.reasoning = Some("xhigh".into());
    let (_, body) = sent("anthropic", None, None, req).await;
    assert_eq!(body["output_config"]["effort"], "high");
    // OpenAI's Responses wire and its Chat Completions.
    for level in levels_for(&conn("openai", ""), "gpt-5.2") {
        let mut req = request("gpt-5.2");
        req.reasoning = Some(level.as_str().into());
        let (_, body) = sent("openai", None, None, req.clone()).await;
        assert_eq!(body["reasoning"]["effort"], level.as_str());
        let (_, body) = sent("openai", None, Some("chat_completions"), req).await;
        assert_eq!(body["reasoning_effort"], level.as_str());
        assert!(body.get("reasoning").is_none());
    }
    let mut req = request("gpt-5");
    req.reasoning = Some("none".into());
    let (_, body) = sent("openai", None, None, req).await;
    assert_eq!(body["reasoning"]["effort"], "minimal", "gpt-5 has no none");
    // OpenRouter: `reasoning.effort`, which it maps per host; no `max`.
    for level in levels_for(&conn("openrouter", ""), "anthropic/claude-opus-5-5") {
        let mut req = request("anthropic/claude-opus-5-5");
        req.reasoning = Some(level.as_str().into());
        let (_, body) = sent("openrouter", None, None, req).await;
        assert_eq!(body["reasoning"]["effort"], level.as_str());
    }
    let mut req = request("anthropic/claude-opus-5-5");
    req.reasoning = Some("max".into());
    let (_, body) = sent("openrouter", None, None, req).await;
    assert_eq!(body["reasoning"]["effort"], "xhigh");
    // SpaceXSI (gated on #134) and any other server: nothing.
    for (template, kind) in [("spacexsi", None), ("openrouter", Some("openai_compat"))] {
        let mut req = request("some-model");
        req.reasoning = Some("high".into());
        let (_, body) = sent(template, kind, None, req).await;
        let text = body.to_string();
        assert!(
            !text.contains("effort") && !text.contains("thinking"),
            "{template}: {text}"
        );
    }
}

#[tokio::test]
async fn the_cache_key_goes_only_where_it_is_taken() {
    let (_, body) = sent("openai", None, None, request("gpt-5.2")).await;
    assert_eq!(body["prompt_cache_key"], "session-1");
    let (_, body) = sent("openai", None, Some("chat_completions"), request("gpt-5.2")).await;
    assert_eq!(body["prompt_cache_key"], "session-1");
    for (template, kind) in [
        ("anthropic", None),
        ("openrouter", None),
        ("spacexsi", None),
        ("openrouter", Some("openai_compat")),
        ("openrouter", Some("local")),
    ] {
        let model = if template == "anthropic" {
            "claude-opus-5-5"
        } else {
            "m"
        };
        let (_, body) = sent(template, kind, None, request(model)).await;
        assert!(
            body.get("prompt_cache_key").is_none(),
            "{template} {kind:?}"
        );
    }
}

#[tokio::test]
async fn an_hours_ttl_marks_every_breakpoint() {
    let mut req = request("claude-opus-5-5");
    req.tools = vec![super::ToolSpec {
        name: "read_file".into(),
        description: "read".into(),
        parameters: json!({"type": "object"}),
    }];
    let (head, body) = sent("anthropic", None, None, req.clone()).await;
    let text = body.to_string();
    assert!(
        !text.contains("\"ttl\""),
        "five minutes says nothing: {text}"
    );
    assert!(!head.contains("anthropic-beta"), "no beta header: {head}");
    req.cache_ttl = CacheTtl::OneHour;
    let (head, body) = sent("anthropic", None, None, req.clone()).await;
    let hour = json!({"type": "ephemeral", "ttl": "1h"});
    assert_eq!(body["system"][0]["cache_control"], hour);
    assert_eq!(body["tools"][0]["cache_control"], hour);
    assert_eq!(body["messages"][0]["content"][0]["cache_control"], hour);
    assert!(!head.contains("anthropic-beta"), "the hour is GA: {head}");
    // Claude through OpenRouter: its marks too; another model has none.
    req.model = "anthropic/claude-opus-5-5".into();
    let (_, body) = sent("openrouter", None, None, req.clone()).await;
    assert_eq!(body["messages"][0]["content"][0]["cache_control"], hour);
    req.model = "z-ai/glm-5.3".into();
    let (_, body) = sent("openrouter", None, None, req).await;
    assert!(!body.to_string().contains("cache_control"));
}

#[tokio::test]
async fn a_warm_ping_is_a_cache_read_that_answers_nothing() {
    // Anthropic: not streamed, `max_tokens: 0`, budget thinking left out.
    let reply = json!({
        "id": "msg_1", "type": "message", "content": [], "stop_reason": "max_tokens",
        "usage": {"input_tokens": 5, "cache_read_input_tokens": 9000, "cache_creation_input_tokens": 0, "output_tokens": 0}
    })
    .to_string();
    let (base, handle) = serve("application/json", reply);
    let p = super::HttpProvider::new(&conn("anthropic", &base), "k".into());
    let mut req = request("claude-sonnet-4-5");
    req.reasoning = Some("high".into());
    req.cache_ttl = CacheTtl::OneHour;
    assert_eq!(p.warm_ttl(&req), Some(std::time::Duration::from_secs(3600)));
    let warmed = p.warm(req).await.unwrap();
    let u = warmed.usage.unwrap();
    assert_eq!(
        (u.input_tokens, u.cached_tokens, u.output_tokens),
        (9005, 9000, 0)
    );
    let (_, body) = split(&handle.join().unwrap());
    assert_eq!(body["stream"], false);
    assert_eq!(body["max_tokens"], 0);
    assert!(
        body.get("thinking").is_none(),
        "max_tokens 0 refuses budget thinking"
    );
    assert_eq!(
        body["system"][0]["cache_control"]["ttl"], "1h",
        "the same prefix"
    );
    // Adaptive thinking stays: it is part of what is cached.
    let reply =
        json!({"usage": {"input_tokens": 5, "cache_read_input_tokens": 100, "output_tokens": 0}})
            .to_string();
    let (base, handle) = serve("application/json", reply);
    let p = super::HttpProvider::new(&conn("anthropic", &base), "k".into());
    let mut req = request("claude-opus-5-5");
    req.reasoning = Some("high".into());
    p.warm(req).await.unwrap();
    let (_, body) = split(&handle.join().unwrap());
    assert_eq!(body["thinking"]["type"], "adaptive");
    // Claude through OpenRouter: one token, its own cost read.
    let reply = json!({
        "choices": [{"message": {"content": "o"}}], "provider": "Anthropic",
        "usage": {"prompt_tokens": 9000, "completion_tokens": 1, "prompt_tokens_details": {"cached_tokens": 8990}, "cost": 0.0012}
    })
    .to_string();
    let (base, handle) = serve("application/json", reply);
    let p = super::HttpProvider::new(&conn("openrouter", &base), "k".into());
    let req = request("anthropic/claude-opus-5-5");
    assert_eq!(p.warm_ttl(&req), Some(std::time::Duration::from_secs(300)));
    let warmed = p.warm(req).await.unwrap();
    assert_eq!(warmed.usage.unwrap().cached_tokens, 8990);
    assert_eq!(warmed.reported_cost, Some(0.0012));
    assert_eq!(warmed.host.as_deref(), Some("Anthropic"));
    let (_, body) = split(&handle.join().unwrap());
    assert_eq!(
        (body["stream"].clone(), body["max_tokens"].clone()),
        (json!(false), json!(1))
    );
    assert!(body.get("stream_options").is_none());
    // Nothing to keep where Ryter doesn't mark the cache.
    let p = super::HttpProvider::new(&conn("openai", "http://127.0.0.1:9/v1"), "k".into());
    assert_eq!(p.warm_ttl(&request("gpt-5.2")), None);
    assert!(p.warm(request("gpt-5.2")).await.is_err());
    let p = super::HttpProvider::new(&conn("openrouter", "http://127.0.0.1:9/v1"), "k".into());
    assert_eq!(p.warm_ttl(&request("z-ai/glm-5.3")), None);
}

#[test]
fn the_responses_wire_asks_for_no_encrypted_reasoning_until_134() {
    const { assert!(!super::effort::RESPONSES_REASONING_CARRY_PROVEN) };
    const { assert!(!super::effort::SPACEXSI_EFFORT_PROVEN) };
    let p = super::HttpProvider::new(&conn("openai", "http://127.0.0.1:9/v1"), "k".into());
    let mut req = request("gpt-5.2");
    req.reasoning = Some("high".into());
    let body = p.body(&req).to_string();
    assert!(
        !body.contains("encrypted_content") && !body.contains("\"include\""),
        "{body}"
    );
}

#[test]
fn the_body_fits_the_effort_to_the_levels_the_screens_offer() {
    use super::effort::{Wire, fit, levels_on};
    let c = conn("openrouter", "http://127.0.0.1:9/v1");
    let p = super::HttpProvider::new(&c, "k".into());
    let model = "z-ai/glm-5.3";
    // The catalog says it reasons: every level the screens offer for it
    // goes out as chosen, `none` and `xhigh` included.
    let offered = levels_on(Wire::of(&c), model, Some(true));
    assert!(offered.contains(&Level::None) && offered.contains(&Level::XHigh));
    for level in Level::ALL {
        let mut req = request(model);
        req.reasoning = Some(level.as_str().into());
        req.reasons = Some(true);
        let body = p.body(&req);
        let want = fit(level, &offered).unwrap();
        assert_eq!(body["reasoning"]["effort"], want.as_str(), "{level}");
    }
    let mut req = request(model);
    req.reasoning = Some("none".into());
    req.reasons = Some(true);
    assert_eq!(p.body(&req)["reasoning"]["effort"], "none");
    // The catalog says it doesn't: the screens offer nothing and say none
    // is sent, so none is, whatever the mode's default.
    assert!(levels_on(Wire::of(&c), model, Some(false)).is_empty());
    let mut req = request(model);
    req.reasoning = Some("high".into());
    req.reasons = Some(false);
    let body = p.body(&req);
    assert!(body.get("reasoning").is_none(), "{body}");
    // Nothing said: the levels every reasoning model there takes.
    let mut req = request(model);
    req.reasoning = Some("none".into());
    assert_eq!(p.body(&req)["reasoning"]["effort"], "low");
}
