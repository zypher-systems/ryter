//! 0.77.0's reasoning and cache controls in the agent loop: the effort for
//! the next message or the session, the session's id as the cache key, the
//! TTL from `[cache]`, and keeping the cache warm, priced as its own kind.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A provider whose cache Ryter keeps warm for `ttl`, which keeps every
/// request it is sent and counts its pings.
struct Warmable {
    inner: ReplayProvider,
    ttl: std::time::Duration,
    sent: Mutex<Vec<CompletionRequest>>,
    pings: AtomicUsize,
}

impl Warmable {
    fn new(ttl: std::time::Duration) -> Arc<Self> {
        Arc::new(Self {
            inner: ReplayProvider::new(vec![
                StreamDelta::Text("done".into()),
                StreamDelta::Usage(Usage {
                    input_tokens: 2_000,
                    output_tokens: 10,
                    cached_tokens: 0,
                    cache_write_tokens: 2_000,
                }),
                StreamDelta::Done,
            ]),
            ttl,
            sent: Mutex::new(Vec::new()),
            pings: AtomicUsize::new(0),
        })
    }
}

#[async_trait::async_trait]
impl Provider for Warmable {
    async fn stream(&self, req: CompletionRequest) -> Result<crate::llm::DeltaStream> {
        self.sent.lock().unwrap().push(req.clone());
        self.inner.stream(req).await
    }
    async fn list_models(&self) -> Result<Vec<crate::ModelInfo>> {
        Ok(Vec::new())
    }
    fn warm_ttl(&self, _req: &CompletionRequest) -> Option<std::time::Duration> {
        Some(self.ttl)
    }
    async fn warm(&self, req: CompletionRequest) -> Result<crate::llm::Warmed> {
        self.sent.lock().unwrap().push(req);
        self.pings.fetch_add(1, Ordering::SeqCst);
        Ok(crate::llm::Warmed {
            usage: Some(Usage {
                input_tokens: 2_000,
                output_tokens: 0,
                cached_tokens: 2_000,
                cache_write_tokens: 0,
            }),
            reported_cost: None,
            host: None,
        })
    }
}

fn with(provider: Arc<Warmable>, keep_warm: bool) -> (TempDir, TempDir, Agent) {
    let (home, cwd, mut agent) = setup(ReplayProvider::new(Vec::new()));
    agent.provider = provider;
    let mut cfg = crate::Config::default();
    cfg.cache.keep_warm = keep_warm;
    cfg.cache.ttl = "1h".into();
    agent.cfg = Some(cfg);
    (home, cwd, agent)
}

fn kinds(agent: &Agent) -> Vec<crate::session::CallKind> {
    agent
        .session
        .spend_log()
        .unwrap()
        .iter()
        .map(|r| r.kind())
        .collect()
}

#[tokio::test]
async fn keep_warm_pings_when_on_priced_as_cache_warm() {
    let provider = Warmable::new(std::time::Duration::ZERO);
    let (_home, _cwd, mut agent) = with(provider.clone(), true);
    assert!(!agent.warm_due(), "nothing sent yet: nothing to keep");
    agent.turn("hello").await.unwrap();
    assert!(agent.warm_due());
    assert!(agent.keep_warm().await.unwrap());
    let rows = agent.session.spend_log().unwrap();
    let ping = rows.last().unwrap();
    assert_eq!(ping.kind(), crate::session::CallKind::CacheWarm);
    assert_eq!(ping.kind().label(), "cache warm");
    assert_eq!(ping.cached_tokens, 2_000);
    assert!(ping.total_usd.is_some_and(|c| c > 0.0), "priced: {ping:?}");
    // The ping is the last request again, its prefix whole.
    let sent = provider.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].messages, sent[0].messages);
    assert_eq!(sent[1].system, sent[0].system);
    // Up to PINGS in a row, then no more until the next message.
    while agent.keep_warm().await.unwrap() {}
    assert_eq!(
        provider.pings.load(Ordering::SeqCst),
        crate::warm::PINGS as usize
    );
    assert!(!agent.warm_due());
    agent.turn("again").await.unwrap();
    assert!(agent.warm_due(), "a message starts the count again");
    // A new session's cache is not the old one's.
    let session = crate::session::Session::create(
        &agent.home,
        &agent.ctx.workspace,
        "spacexsi".into(),
        "grok-4.6".into(),
    )
    .unwrap();
    agent.swap_session(session);
    assert!(!agent.warm_due());
}

#[tokio::test]
async fn keep_warm_sends_nothing_when_off() {
    let provider = Warmable::new(std::time::Duration::ZERO);
    let (_home, _cwd, mut agent) = with(provider.clone(), false);
    agent.turn("hello").await.unwrap();
    assert!(!agent.warm_due());
    assert!(!agent.keep_warm().await.unwrap());
    assert_eq!(provider.pings.load(Ordering::SeqCst), 0);
    assert_eq!(kinds(&agent), vec![crate::session::CallKind::Turn]);
    // On, but not yet due: the cache holds the prefix a while yet.
    let provider = Warmable::new(std::time::Duration::from_secs(300));
    let (_home, _cwd, mut agent) = with(provider.clone(), true);
    agent.turn("hello").await.unwrap();
    assert!(!agent.warm_due());
    assert!(!agent.keep_warm().await.unwrap());
    assert_eq!(provider.pings.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_turn_carries_the_cache_key_the_ttl_and_the_chosen_effort() {
    use crate::llm::effort::Scope;
    let provider = Warmable::new(std::time::Duration::from_secs(300));
    let (_home, _cwd, mut agent) = with(provider.clone(), false);
    let (tx, rx) = std::sync::mpsc::channel();
    agent.sink = Some(tx);
    agent.set_effort(Scope::Session, Some("low".into()));
    agent.set_effort(Scope::Next, Some("max".into()));
    agent.turn("one").await.unwrap();
    agent.turn("two").await.unwrap();
    agent.set_effort(Scope::Session, Some("default".into()));
    agent.turn("three").await.unwrap();
    agent.set_effort(Scope::Session, None);
    agent.turn("four").await.unwrap();
    let sent = provider.sent.lock().unwrap().clone();
    let efforts: Vec<_> = sent.iter().map(|r| r.reasoning.clone()).collect();
    assert_eq!(
        efforts,
        [
            Some("max".to_string()),
            Some("low".to_string()),
            None,
            // The build mode's own.
            Some("medium".to_string()),
        ]
    );
    let id = agent.session.meta.id.to_string();
    assert!(
        sent.iter()
            .all(|r| r.cache_key.as_deref() == Some(id.as_str()))
    );
    assert!(
        sent.iter()
            .all(|r| r.cache_ttl == crate::llm::CacheTtl::OneHour)
    );
    // The screens heard each choice, and the next message's used up.
    let said: Vec<_> = rx
        .try_iter()
        .filter_map(|e| match e {
            AgentEvent::Effort { next, session } => Some((next, session)),
            _ => None,
        })
        .collect();
    assert_eq!(
        said[..3],
        [
            (None, Some("low".to_string())),
            (Some("max".to_string()), Some("low".to_string())),
            (None, Some("low".to_string())),
        ]
    );
}

/// An hour's cache writes on Anthropic's own wire are priced at twice the
/// input, not the book's five minutes' 1.25×; elsewhere as before.
#[test]
fn an_hours_writes_are_priced_as_an_hour() {
    let (_home, _cwd, mut agent) = setup(ReplayProvider::new(Vec::new()));
    let usage = Usage {
        input_tokens: 1_000_000,
        cache_write_tokens: 1_000_000,
        ..Usage::default()
    };
    let rates = agent.book.rates("claude-opus-5-5").expect("shipped");
    let mut cfg = crate::Config::default();
    agent.cfg = Some(cfg.clone());
    let five = agent
        .book_cost("anthropic", "claude-opus-5-5", usage)
        .unwrap();
    assert!((five - rates.cost(usage)).abs() < 1e-9);
    cfg.cache.ttl = "1h".into();
    agent.cfg = Some(cfg);
    let hour = agent
        .book_cost("anthropic", "claude-opus-5-5", usage)
        .unwrap();
    assert!(
        (hour - rates.input_per_million * 2.0).abs() < 1e-9,
        "{hour}"
    );
    // OpenRouter says what it charged; another wire's book is the book's.
    let other = agent
        .book_cost("spacexsi", "claude-opus-5-5", usage)
        .unwrap();
    assert!((other - five).abs() < 1e-9);
}

/// The turn's request carries what the connection's model list says of
/// whether the model reasons: the body is fitted to the levels the screens
/// offer with it, not to the family's guess.
#[tokio::test]
async fn a_turn_carries_what_the_model_list_says_of_reasoning() {
    let provider = Warmable::new(std::time::Duration::from_secs(300));
    let (home, _cwd, mut agent) = with(provider.clone(), false);
    let info: crate::ModelInfo =
        serde_json::from_value(serde_json::json!({"id": agent.model, "reasoning": false})).unwrap();
    crate::llm::model_cache::save(home.path(), &agent.connection, &[info]);
    agent.turn("one").await.unwrap();
    // `auto` with nothing to send: no catalog is read, nothing is said.
    agent.set_effort(crate::llm::effort::Scope::Session, Some("default".into()));
    agent.turn("two").await.unwrap();
    let sent = provider.sent.lock().unwrap().clone();
    assert_eq!(sent[0].reasons, Some(false), "{:?}", sent[0].reasoning);
    assert_eq!(sent[1].reasons, None);
}
