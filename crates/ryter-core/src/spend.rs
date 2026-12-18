//! Token → USD pricing. Unknown rates yield `None` (`$?.??`), never a fake `$0.00`.

use std::collections::HashMap;

use std::path::Path;

use crate::config::{Config, PriceOverride};

/// Token counts from a provider.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    /// Prompt / input tokens.
    pub input_tokens: u64,
    /// Completion / output tokens.
    pub output_tokens: u64,
    /// Cached input tokens (billed at the cached rate when known).
    pub cached_tokens: u64,
    /// Input tokens written to the provider's cache this call, billed at the
    /// cache-write rate (Anthropic: 1.25× input). Part of `input_tokens`.
    pub cache_write_tokens: u64,
}

impl Usage {
    /// Fold a later usage report into this one. Anthropic reports input at
    /// `message_start` and only output at `message_delta`; keeping just the
    /// last report priced every Anthropic round at zero input tokens.
    /// Counts are cumulative, so the larger of each wins.
    #[must_use]
    pub fn merge(self, later: Self) -> Self {
        Self {
            input_tokens: self.input_tokens.max(later.input_tokens),
            output_tokens: self.output_tokens.max(later.output_tokens),
            cached_tokens: self.cached_tokens.max(later.cached_tokens),
            cache_write_tokens: self.cache_write_tokens.max(later.cache_write_tokens),
        }
    }
}

/// USD per million tokens for one model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rates {
    /// Input.
    pub input_per_million: f64,
    /// Cached input. Falls back to input if unset.
    pub cached_per_million: f64,
    /// Output.
    pub output_per_million: f64,
    /// Input written to the cache. Falls back to input if unset.
    pub cache_write_per_million: Option<f64>,
    /// When prompt tokens reach this, use the long-context rates for the whole request.
    pub long_threshold: Option<u64>,
    /// Long-context input.
    pub long_input_per_million: Option<f64>,
    /// Long-context cached input.
    pub long_cached_per_million: Option<f64>,
    /// Long-context output.
    pub long_output_per_million: Option<f64>,
    /// Long-context cache write. Falls back to long-context input if unset.
    pub long_cache_write_per_million: Option<f64>,
}

impl Rates {
    /// Catalog row with only the two rates the sidebar shows. A cache read
    /// is billed as input: no discount is claimed that the row does not give.
    pub fn per_million(input: f64, output: f64) -> Self {
        Self {
            input_per_million: input,
            cached_per_million: input,
            output_per_million: output,
            cache_write_per_million: None,
            long_threshold: None,
            long_input_per_million: None,
            long_cached_per_million: None,
            long_output_per_million: None,
            long_cache_write_per_million: None,
        }
    }

    /// Whether the row says what a cache read costs, as against assuming
    /// the input rate.
    pub fn knows_cache(self) -> bool {
        self.cached_per_million != self.input_per_million || self.cache_write_per_million.is_some()
    }

    /// `(input, cached, write, output)` per million for this request.
    fn effective(self, usage: Usage) -> (f64, f64, f64, f64) {
        let long = self.long_threshold.is_some_and(|t| usage.input_tokens >= t);
        if long {
            let input = self
                .long_input_per_million
                .unwrap_or(self.input_per_million);
            (
                input,
                self.long_cached_per_million
                    .unwrap_or(self.cached_per_million),
                self.long_cache_write_per_million.unwrap_or(input),
                self.long_output_per_million
                    .unwrap_or(self.output_per_million),
            )
        } else {
            (
                self.input_per_million,
                self.cached_per_million,
                self.cache_write_per_million
                    .unwrap_or(self.input_per_million),
                self.output_per_million,
            )
        }
    }

    /// These rates with cache writes at twice the input price: what
    /// Anthropic charges for an hour's cache (`[cache] ttl = "1h"`), where
    /// the tables hold the five minutes' 1.25×.
    pub fn hour_writes(self) -> Self {
        Self {
            cache_write_per_million: Some(self.input_per_million * 2.0),
            long_cache_write_per_million: self.long_input_per_million.map(|i| i * 2.0),
            ..self
        }
    }

    /// USD for `usage`. `input_tokens` is the whole prompt: cache reads and
    /// writes are the parts of it billed at their own rates.
    pub fn cost(self, usage: Usage) -> f64 {
        let (input, cached, write, output) = self.effective(usage);
        let plain = usage
            .input_tokens
            .saturating_sub(usage.cached_tokens)
            .saturating_sub(usage.cache_write_tokens);
        (plain as f64) * input / 1_000_000.0
            + (usage.cached_tokens as f64) * cached / 1_000_000.0
            + (usage.cache_write_tokens as f64) * write / 1_000_000.0
            + (usage.output_tokens as f64) * output / 1_000_000.0
    }
}

/// Looks up rates: TOML override → the connection's own model list → the
/// shipped tables → the pulled catalog (`prices.json`, see [`crate::prices`]).
/// The shipped row wins over the pulled one for the same model: it was read
/// by a person against the provider's page.
#[derive(Debug, Clone, Default)]
pub struct PriceBook {
    overrides: HashMap<String, Option<Rates>>,
    catalog: HashMap<String, Rates>,
    pulled: HashMap<String, Rates>,
}

/// The provider a built-in connection kind is listed under in the pulled
/// catalog. Other kinds take any provider's row for the exact id, when the
/// providers that have one agree on it.
pub fn catalog_provider(kind: &str) -> Option<&'static str> {
    match kind {
        "spacexsi" | "spacexai" => Some("xai"),
        "anthropic" => Some("anthropic"),
        "openai" => Some("openai"),
        "openrouter" => Some("openrouter"),
        _ => None,
    }
}

impl PriceBook {
    /// Empty book; still has the shipped tables on lookup.
    pub fn new() -> Self {
        Self::default()
    }

    /// Load TOML `[pricing]` overrides from config.
    pub fn from_config(cfg: &Config) -> Self {
        let mut book = Self::new();
        for (model, o) in &cfg.pricing {
            book.overrides.insert(model.clone(), override_rates(o));
        }
        book
    }

    /// The book for a run: the config's overrides plus the pulled catalog
    /// under `home`, when one has been fetched.
    pub fn load(cfg: &Config, home: &Path) -> Self {
        let mut book = Self::from_config(cfg);
        // `[spend] catalog = false` leaves a file pulled earlier unread too.
        if cfg.spend.catalog {
            if let Ok(text) = std::fs::read_to_string(crate::prices::cache_path(home)) {
                book.ingest_pulled(cfg, &text);
            }
        }
        book
    }

    /// Merge a pulled catalog (the file [`crate::prices::refresh`] writes).
    /// Each configured connection takes the rows of its provider; a kind
    /// with no provider of its own takes a row any providers agree on.
    /// Returns how many rows were taken.
    pub fn ingest_pulled(&mut self, cfg: &Config, json: &str) -> usize {
        let Ok(catalog) = serde_json::from_str::<crate::prices::Catalog>(json) else {
            return 0;
        };
        let mut n = 0;
        let kinds: Vec<&str> = cfg.connections.values().map(|c| c.kind.as_str()).collect();
        let named: Vec<&str> = kinds.iter().filter_map(|k| catalog_provider(k)).collect();
        let open = kinds.iter().any(|k| catalog_provider(k).is_none());
        for provider in &named {
            if let Some(models) = catalog.providers.get(*provider) {
                for (id, row) in models {
                    if let Some(rates) = row.rates() {
                        self.pulled.insert(id.clone(), rates);
                        n += 1;
                    }
                }
            }
        }
        if open {
            let mut seen: HashMap<&str, Option<Rates>> = HashMap::new();
            for (provider, models) in &catalog.providers {
                if named.contains(&provider.as_str()) {
                    continue;
                }
                for (id, row) in models {
                    let Some(rates) = row.rates() else { continue };
                    seen.entry(id)
                        .and_modify(|r| {
                            if *r != Some(rates) {
                                *r = None;
                            }
                        })
                        .or_insert(Some(rates));
                }
            }
            for (id, rates) in seen {
                if let Some(rates) = rates {
                    if !self.pulled.contains_key(id) {
                        self.pulled.insert(id.to_string(), rates);
                        n += 1;
                    }
                }
            }
        }
        n
    }

    /// Rates for `model`, if known.
    pub fn rates(&self, model: &str) -> Option<Rates> {
        if let Some(r) = self.overrides.get(model) {
            return *r;
        }
        if let Some(r) = self.catalog.get(model) {
            return Some(*r);
        }
        self.known(model)
    }

    /// What is known of `model` outside its connection's own list: the
    /// shipped tables, else the pulled catalog.
    fn known(&self, model: &str) -> Option<Rates> {
        shipped_rates(model).or_else(|| self.pulled.get(model).copied())
    }

    /// USD cost, or `None` when the model has no rates (`$?.??`).
    ///
    /// Zero tokens with known rates is `$0.00`. Unknown rates never become `$0.00`.
    pub fn cost(&self, model: &str, usage: Usage) -> Option<f64> {
        self.rates(model)
            .map(|r| r.cost(usage))
            .filter(|v| v.is_finite() && *v >= 0.0)
    }

    /// `$2/M input / $6/M output`, or `$?.??` when unknown.
    pub fn format_model_rates(&self, model: &str) -> String {
        format_rates(self.rates(model))
    }

    /// Fill missing catalog rows from a live `/models` list.
    ///
    /// A list that prices its cache reads (OpenRouter) is taken as it is. One
    /// that gives only input and output keeps the cache rates and tiers the
    /// book already knows for that model; it never turns a known cache
    /// discount back into the input rate.
    pub fn ingest_model_info(&mut self, models: &[crate::llm::ModelInfo]) {
        for m in models {
            let Some(input) = m.input_per_million else {
                continue;
            };
            let Some(output) = m.output_per_million else {
                continue;
            };
            if self.catalog.contains_key(&m.id) {
                continue;
            }
            let row = match m.cached_per_million {
                Some(cached) => Rates {
                    cached_per_million: cached,
                    cache_write_per_million: m.cache_write_per_million,
                    ..Rates::per_million(input, output)
                },
                None => match self.known(&m.id) {
                    Some(known) if known.knows_cache() => known,
                    _ => Rates::per_million(input, output),
                },
            };
            self.catalog.insert(m.id.clone(), row);
        }
    }
}

/// Sidebar price line. Unknown is `$?.??/M`, never a fake `$0`.
pub fn format_rates(rates: Option<Rates>) -> String {
    match rates {
        Some(r) => format!(
            "${}/M input / ${}/M output",
            trim_rate(r.input_per_million),
            trim_rate(r.output_per_million)
        ),
        None => "$?.??/M input / $?.??/M output".into(),
    }
}

/// Compact picker label: `$2/$6`.
pub fn format_rates_short(input: f64, output: f64) -> String {
    format!("${}/${}", trim_rate(input), trim_rate(output))
}

/// A rate per million as people write it: `2`, `0.5`, `0.035`. Four
/// places, so a cheap model's `0.035` is not shown as `0.04`, and a list's
/// `0.8999999999999999` is `0.9`.
fn trim_rate(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{v:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn override_rates(o: &PriceOverride) -> Option<Rates> {
    // An override is a complete base-rate row, not permission to make an
    // unspecified direction free. Explicit zero remains valid for local models.
    let input = o.input_per_million?;
    let output = o.output_per_million?;
    if [
        Some(input),
        Some(output),
        o.cached_per_million,
        o.cache_write_per_million,
    ]
    .into_iter()
    .flatten()
    .any(|v| !v.is_finite() || v < 0.0)
    {
        return None;
    }
    Some(Rates {
        input_per_million: input,
        cached_per_million: o.cached_per_million.unwrap_or(input),
        output_per_million: output,
        cache_write_per_million: o.cache_write_per_million,
        long_threshold: None,
        long_input_per_million: None,
        long_cached_per_million: None,
        long_output_per_million: None,
        long_cache_write_per_million: None,
    })
}

/// What one call or turn cost: `$0.004`, `<$0.001`, `$0.12`. A turn is
/// often a fraction of a cent, which `$0.00` would hide.
pub fn format_usd_fine(c: f64) -> String {
    let c = c.max(0.0);
    if c == 0.0 {
        "$0".into()
    } else if c < 0.001 {
        "<$0.001".into()
    } else if c < 0.1 {
        format!("${c:.3}")
    } else {
        format_usd(Some(c))
    }
}

/// Format a priced total for the status line. Unknown is `$?.??`, never `$0.00` unless the value is actually zero.
pub fn format_usd(total: Option<f64>) -> String {
    match total {
        // An empty f64 sum is -0.0, and a difference of totals can land a
        // hair below zero; either printed as "$-0.00".
        Some(v) if v.abs() < 0.005 => "$0.00".into(),
        Some(v) => format!("${v:.2}"),
        None => "$?.??".into(),
    }
}

/// Rates shipped for the built-in connections' models, from the providers'
/// price pages on 2026-10-19. Refresh at release.
fn shipped_rates(model: &str) -> Option<Rates> {
    grok_rates(model)
        .or_else(|| claude_rates(model))
        .or_else(|| gpt_rates(model))
}

/// A row with a higher rate from `threshold` input tokens. `write` is the
/// cache write as a multiple of input (`None`: writes are not charged, or
/// not reported, and bill as input).
fn tiered(
    (input, cached, output): (f64, f64, f64),
    threshold: u64,
    (long_in, long_cached, long_out): (f64, f64, f64),
    write: Option<f64>,
) -> Rates {
    Rates {
        input_per_million: input,
        cached_per_million: cached,
        output_per_million: output,
        cache_write_per_million: write.map(|w| w * input),
        long_threshold: Some(threshold),
        long_input_per_million: Some(long_in),
        long_cached_per_million: Some(long_cached),
        long_output_per_million: Some(long_out),
        long_cache_write_per_million: write.map(|w| w * long_in),
    }
}

/// A dated id (`claude-haiku-4-5-20251001`) prices as its model.
fn undated(model: &str) -> &str {
    match model.rsplit_once('-') {
        Some((base, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => model,
    }
}

fn grok_rates(model: &str) -> Option<Rates> {
    // https://docs.x.ai/developers/models — a prompt of 200k tokens or more
    // is billed at the higher rate throughout.
    let (short, long) = match model {
        "grok-4.7" | "grok-4.7-latest" | "grok-4.6" | "grok-4.6-latest" => {
            ((2.00, 0.50, 6.00), (4.00, 1.00, 12.00))
        }
        "grok-4.5" | "grok-4.5-latest" | "grok-build-latest" => {
            ((2.00, 0.30, 6.00), (4.00, 0.60, 12.00))
        }
        "grok-4.3" | "grok-4.3-latest" => ((1.25, 0.20, 2.50), (2.50, 0.40, 5.00)),
        "grok-build-0.1" => ((1.00, 0.20, 2.00), (2.00, 0.40, 4.00)),
        _ => return None,
    };
    // SpaceXSI does not charge for writing the cache.
    Some(tiered(short, 200_000, long, None))
}

fn claude_rates(model: &str) -> Option<Rates> {
    // https://platform.claude.com/docs/en/about-claude/pricing, read
    // 2026-10-19. Ryter writes five-minute cache entries, which cost five
    // quarters of input on every model; the whole 1M window is at the
    // standard rate, except Haiku 5.5 past 100k tokens of prompt.
    let (input, cached, output) = match undated(model) {
        "claude-fable-5-1" | "claude-mythos-5-1" => (10.0, 0.25, 50.0),
        "claude-fable-5" | "claude-mythos-5" => (10.0, 1.0, 50.0),
        "claude-opus-5-5" => (4.0, 0.20, 20.0),
        "claude-opus-5" | "claude-opus-4-8" | "claude-opus-4-7" | "claude-opus-4-6"
        | "claude-opus-4-5" => (5.0, 0.50, 25.0),
        "claude-opus-4-1" | "claude-opus-4" => (15.0, 1.50, 75.0),
        "claude-sonnet-5-5" => (2.0, 0.10, 10.0),
        "claude-sonnet-5" => (2.0, 0.20, 10.0),
        "claude-sonnet-4-6" | "claude-sonnet-4-5" | "claude-sonnet-4" => (3.0, 0.30, 15.0),
        "claude-haiku-4-5" => (1.0, 0.10, 5.0),
        "claude-haiku-3-5" => (0.80, 0.08, 4.0),
        "claude-haiku-5-5" => {
            return Some(tiered(
                (0.10, 0.01, 0.50),
                100_000 + 1,
                (0.50, 0.05, 2.50),
                Some(1.25),
            ));
        }
        _ => return None,
    };
    Some(Rates {
        input_per_million: input,
        cached_per_million: cached,
        output_per_million: output,
        cache_write_per_million: Some(input * 1.25),
        long_threshold: None,
        long_input_per_million: None,
        long_cached_per_million: None,
        long_output_per_million: None,
        long_cache_write_per_million: None,
    })
}

fn gpt_rates(model: &str) -> Option<Rates> {
    // https://developers.openai.com/api/docs/pricing, read 2026-10-19:
    // standard tier; a prompt over 272k tokens is billed at the long-context
    // rate; a cache write is five quarters of input from GPT-5.6 on.
    let (short, long) = match model {
        "gpt-6-astra" => ((10.0, 1.0, 50.0), (20.0, 2.0, 75.0)),
        "gpt-6.1-sol" => ((2.0, 0.10, 10.0), (4.0, 0.20, 15.0)),
        "gpt-6-sol" => ((2.0, 0.20, 10.0), (4.0, 0.40, 15.0)),
        "gpt-6-luna" => ((0.10, 0.01, 0.50), (0.20, 0.02, 0.75)),
        "gpt-5.6-sol" => ((4.0, 0.40, 20.0), (8.0, 0.80, 30.0)),
        "gpt-5.6-terra" => ((2.0, 0.20, 12.0), (4.0, 0.40, 18.0)),
        "gpt-5.6-luna" => ((0.20, 0.02, 1.20), (0.40, 0.04, 1.80)),
        _ => return None,
    };
    Some(tiered(short, 272_000 + 1, long, Some(1.25)))
}

/// What Ryter changed in the prompt between two calls of one conversation,
/// as written on a spend row's `cache_change` (0.75.0). A provider caches a
/// prompt by its prefix: any of these sends the next call in uncached, or
/// partly so. Ryter knows them because it built both requests:
///
/// - [`Self::FIRST_CALL`]: no call of this conversation before it in this
///   process (a new or resumed session, or a new session swapped in).
/// - [`Self::MODEL_CHANGED`]: another model answered the call before; each
///   model has a cache of its own.
/// - [`Self::COMPACTION`] / [`Self::REWIND`]: the conversation was compacted
///   or rewound since, which rewrites it (and, for compaction, the map in
///   the system prompt).
/// - [`Self::SYSTEM_CHANGED`]: the system prompt's text differs (memory,
///   rules or the project map changed between turns).
/// - [`Self::TOOLS_CHANGED`]: the tools offered differ (a mode with other
///   tools, an MCP server connected or gone, web search turned on).
/// - [`Self::CONVERSATION_CHANGED`]: the messages sent before are not the
///   start of this call's messages, for a reason none of the above names.
///
/// A miss with none of these written (the cache expired, or the provider
/// evicted it) is said as [`Self::UNKNOWN`], or [`Self::NONE_REPORTED`]
/// when the model has reported no cached tokens in the session at all.
pub struct CacheChange;

impl CacheChange {
    /// No call of this conversation before it.
    pub const FIRST_CALL: &'static str = "first call";
    /// Another model answered the call before.
    pub const MODEL_CHANGED: &'static str = "model changed";
    /// The conversation was compacted since the call before.
    pub const COMPACTION: &'static str = "compaction";
    /// The conversation was rewound since the call before.
    pub const REWIND: &'static str = "rewind";
    /// The system prompt changed.
    pub const SYSTEM_CHANGED: &'static str = "system prompt changed";
    /// The tools offered changed.
    pub const TOOLS_CHANGED: &'static str = "tools changed";
    /// The earlier messages changed, for no reason named above.
    pub const CONVERSATION_CHANGED: &'static str = "conversation changed";
    /// Nothing Ryter changed: the provider's cache expired or was evicted.
    pub const UNKNOWN: &'static str = "unknown";
    /// Nothing Ryter changed, and this model has reported no cached tokens
    /// in the session at all: it may not cache, or not say so.
    pub const NONE_REPORTED: &'static str = "no cached tokens reported";
}

/// What the conversation's last call sent, kept to say what the next one
/// changed ([`CacheChange`]). Hashes only, nothing of the text is kept.
#[derive(Debug, Clone, Default)]
pub struct PromptCache {
    last: Option<PromptSig>,
    broke: Option<&'static str>,
}

#[derive(Debug, Clone)]
struct PromptSig {
    model: String,
    system: u64,
    tools: u64,
    messages: Vec<u64>,
}

fn hash_of<T: serde::Serialize + ?Sized>(v: &T) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(v).unwrap_or_default().hash(&mut h);
    h.finish()
}

impl PromptCache {
    /// The conversation was rewritten (`CacheChange::COMPACTION` or
    /// `CacheChange::REWIND`): its next call says so.
    pub fn broke(&mut self, why: &'static str) {
        self.broke = Some(why);
    }

    /// Another conversation from here on (a session swapped in): its next
    /// call is its first.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// What changed since the call before, for the call about to be sent,
    /// which becomes the one the next is compared with. `None`: nothing
    /// Ryter knows of; the prompt sent before is the start of this one.
    pub fn change(
        &mut self,
        model: &str,
        system: &str,
        tools: &[crate::llm::ToolSpec],
        messages: &[crate::llm::Message],
    ) -> Option<&'static str> {
        let sig = PromptSig {
            model: model.to_string(),
            system: hash_of(system),
            tools: hash_of(tools),
            messages: messages.iter().map(hash_of).collect(),
        };
        let broke = self.broke.take();
        let change = match &self.last {
            None => Some(CacheChange::FIRST_CALL),
            Some(last) if last.model != sig.model => Some(CacheChange::MODEL_CHANGED),
            Some(_) if broke.is_some() => broke,
            Some(last) if last.system != sig.system => Some(CacheChange::SYSTEM_CHANGED),
            Some(last) if last.tools != sig.tools => Some(CacheChange::TOOLS_CHANGED),
            Some(last) if !sig.messages.starts_with(&last.messages) => {
                Some(CacheChange::CONVERSATION_CHANGED)
            }
            Some(_) => None,
        };
        self.last = Some(sig);
        change
    }
}

/// The middle value of `values` (the mean of the two middle ones for an
/// even count); `None` for none.
pub fn median_ms(values: &mut [u64]) -> Option<u64> {
    values.sort_unstable();
    match values.len() {
        0 => None,
        n if n % 2 == 1 => Some(values[n / 2]),
        n => Some((values[n / 2 - 1] + values[n / 2]) / 2),
    }
}

/// Output tokens a second while the answer streamed: the tokens over the
/// time from the first token to the end (`duration - ttft`), so a slow
/// start is the TTFT's and not the speed's. `None` without that time.
pub fn tokens_per_second(output_tokens: u64, generating_ms: u64) -> Option<f64> {
    (generating_ms > 0 && output_tokens > 0)
        .then(|| output_tokens as f64 * 1000.0 / generating_ms as f64)
}

/// The streaming time a call's speed is measured over: from its first
/// token to its end, when both were measured.
pub fn generating_ms(ttft_ms: Option<u64>, duration_ms: Option<u64>) -> Option<u64> {
    match (ttft_ms, duration_ms) {
        (Some(t), Some(d)) if d > t => Some(d - t),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    /// What changed between two calls, in the order the causes are told.
    #[test]
    fn the_prompt_cache_says_what_changed() {
        use crate::llm::Message;
        let msg = |t: &str| Message {
            role: "user".into(),
            content: t.into(),
            tool_call_id: None,
            tool_calls: None,
            messages_blocks: None,
            reasoning_details: None,
            parts: Vec::new(),
        };
        let a = vec![msg("a")];
        let ab = vec![msg("a"), msg("b")];
        let mut c = PromptCache::default();
        assert_eq!(c.change("m", "s", &[], &a), Some(CacheChange::FIRST_CALL));
        assert_eq!(c.change("m", "s", &[], &ab), None);
        assert_eq!(
            c.change("n", "s", &[], &ab),
            Some(CacheChange::MODEL_CHANGED)
        );
        assert_eq!(
            c.change("n", "t", &[], &ab),
            Some(CacheChange::SYSTEM_CHANGED)
        );
        let tool = crate::llm::ToolSpec {
            name: "grep".into(),
            description: String::new(),
            parameters: serde_json::json!({}),
        };
        assert_eq!(
            c.change("n", "t", std::slice::from_ref(&tool), &ab),
            Some(CacheChange::TOOLS_CHANGED)
        );
        assert_eq!(
            c.change("n", "t", std::slice::from_ref(&tool), &a),
            Some(CacheChange::CONVERSATION_CHANGED)
        );
        // Compaction rewrote it, system prompt and all: said as compaction.
        c.broke(CacheChange::COMPACTION);
        assert_eq!(
            c.change("n", "u", std::slice::from_ref(&tool), &a),
            Some(CacheChange::COMPACTION)
        );
        // Once.
        assert_eq!(c.change("n", "u", std::slice::from_ref(&tool), &a), None);
        c.reset();
        assert_eq!(c.change("n", "u", &[], &a), Some(CacheChange::FIRST_CALL));
    }

    #[test]
    fn medians_and_speeds() {
        assert_eq!(median_ms(&mut []), None);
        assert_eq!(median_ms(&mut [5, 1, 3]), Some(3));
        assert_eq!(median_ms(&mut [4, 1, 3, 2]), Some(2));
        assert_eq!(generating_ms(Some(400), Some(2_400)), Some(2_000));
        assert_eq!(generating_ms(Some(400), Some(400)), None);
        assert_eq!(generating_ms(None, Some(400)), None);
        assert_eq!(tokens_per_second(100, 2_000), Some(50.0));
        assert_eq!(tokens_per_second(0, 2_000), None);
    }

    #[test]
    fn zero_never_prints_negative() {
        let empty: f64 = Vec::<f64>::new().into_iter().sum();
        assert_eq!(format_usd(Some(empty)), "$0.00");
        assert_eq!(format_usd(Some(1.25 - 1.25000000001)), "$0.00");
        assert_eq!(
            format_usd(Some(-2.0)),
            "$-2.00",
            "a real negative still shows"
        );
    }

    use super::*;

    #[test]
    fn grok_46_short_context() {
        let book = PriceBook::new();
        let cost = book
            .cost(
                "grok-4.6",
                Usage {
                    input_tokens: 50_000,
                    output_tokens: 10_000,
                    cached_tokens: 0,
                    cache_write_tokens: 0,
                },
            )
            .unwrap();
        let expected = 50_000.0 * 2.0 / 1e6 + 10_000.0 * 6.0 / 1e6;
        assert!((cost - expected).abs() < 1e-9, "{cost}");
    }

    /// The shipped tables price the built-ins' models: Grok, Claude and
    /// GPT, each with its provider's long-context tier where it has one.
    #[test]
    fn the_shipped_tables_price_claude_and_gpt_too() {
        let book = PriceBook::new();
        // A tenth of a million each way, under every long-context line.
        let small = Usage {
            input_tokens: 100_000,
            output_tokens: 100_000,
            ..Usage::default()
        };
        let cost = |model: &str, usage: Usage| book.cost(model, usage).unwrap();
        assert!((cost("grok-4.7", small) - 0.8).abs() < 1e-9);
        assert!((cost("claude-opus-5-5", small) - 2.4).abs() < 1e-9);
        assert!((cost("claude-sonnet-5-5", small) - 1.2).abs() < 1e-9);
        assert!((cost("gpt-6.1-sol", small) - 1.2).abs() < 1e-9);
        // Over 272k tokens of prompt OpenAI doubles the input rate.
        let long = Usage {
            input_tokens: 300_000,
            output_tokens: 0,
            ..Usage::default()
        };
        assert!(
            (cost("gpt-6.1-sol", long) - 1.2).abs() < 1e-9,
            "{}",
            cost("gpt-6.1-sol", long)
        );
        let under = Usage {
            input_tokens: 272_000,
            ..long
        };
        assert!((cost("gpt-6.1-sol", under) - 0.544).abs() < 1e-9);
        // A cache read on Opus 5.5 is $0.20 per million; a write $5.
        let cached = Usage {
            input_tokens: 100_000,
            cached_tokens: 100_000,
            output_tokens: 0,
            ..Usage::default()
        };
        assert!((cost("claude-opus-5-5", cached) - 0.02).abs() < 1e-9);
        let written = Usage {
            input_tokens: 100_000,
            cache_write_tokens: 100_000,
            output_tokens: 0,
            ..Usage::default()
        };
        assert!((cost("claude-opus-5-5", written) - 0.5).abs() < 1e-9);
        // The page's own numbers, read 2026-10-19: Fable 5 reads at $1,
        // Sonnet 5.5 at $0.10, Haiku 5.5 past 100k at $0.05.
        assert!((cost("claude-fable-5", cached) - 0.1).abs() < 1e-9);
        assert!((cost("claude-sonnet-5-5", cached) - 0.01).abs() < 1e-9);
        let haiku_long = Usage {
            input_tokens: 100_001,
            cached_tokens: 100_001,
            ..Usage::default()
        };
        assert!((cost("claude-haiku-5-5", haiku_long) - 0.00500005).abs() < 1e-9);
        assert!(
            (cost("claude-haiku-5-5-20260301", cached) - 0.001).abs() < 1e-9,
            "a dated id"
        );
        // OpenAI writes at five quarters, from GPT-5.6 on; doubled over 272k.
        assert!((cost("gpt-6.1-sol", written) - 0.25).abs() < 1e-9);
        let long_written = Usage {
            input_tokens: 300_000,
            cache_write_tokens: 300_000,
            ..Usage::default()
        };
        assert!((cost("gpt-6.1-sol", long_written) - 1.5).abs() < 1e-9);
        // SpaceXSI reports no writes; a write would bill as input.
        assert_eq!(
            book.rates("grok-4.7").unwrap().cache_write_per_million,
            None
        );
        // A model the tables don't know is still unpriced, never free.
        assert_eq!(book.cost("claude-opus-9", small), None);
        assert_eq!(book.cost("gpt-7", small), None);
    }

    #[test]
    fn grok_46_long_context_uses_higher_rates_for_all_tokens() {
        let book = PriceBook::new();
        let cost = book
            .cost(
                "grok-4.6",
                Usage {
                    input_tokens: 200_000,
                    output_tokens: 1_000,
                    cached_tokens: 0,
                    cache_write_tokens: 0,
                },
            )
            .unwrap();
        let expected = 200_000.0 * 4.0 / 1e6 + 1_000.0 * 12.0 / 1e6;
        assert!((cost - expected).abs() < 1e-9, "{cost} vs {expected}");
    }

    #[test]
    fn unknown_model_is_none_not_zero() {
        let book = PriceBook::new();
        assert_eq!(
            book.cost(
                "mystery-model",
                Usage {
                    input_tokens: 100,
                    output_tokens: 100,
                    cached_tokens: 0,
                    cache_write_tokens: 0,
                },
            ),
            None
        );
        assert_eq!(format_usd(None), "$?.??");
        assert_eq!(format_usd(Some(0.0)), "$0.00");
        assert_eq!(format_usd(Some(0.42)), "$0.42");
        assert_eq!(
            book.format_model_rates("grok-4.6"),
            "$2/M input / $6/M output"
        );
        assert_eq!(format_rates(None), "$?.??/M input / $?.??/M output");
        assert_eq!(format_rates_short(2.0, 6.0), "$2/$6");
        assert_eq!(format_rates_short(3.0, 15.0), "$3/$15");
        // A cheap model's rate is kept, and a list's float noise is not.
        assert_eq!(format_rates_short(0.035, 0.5), "$0.035/$0.5");
        assert_eq!(
            format_rates_short(0.21559999999999999, 0.8999999999999999),
            "$0.2156/$0.9"
        );
    }

    #[test]
    fn toml_override_wins() {
        let mut cfg = Config::default();
        cfg.pricing.insert(
            "grok-4.6".into(),
            PriceOverride {
                input_per_million: Some(10.0),
                cached_per_million: None,
                output_per_million: Some(20.0),
                cache_write_per_million: None,
            },
        );
        let book = PriceBook::from_config(&cfg);
        let cost = book
            .cost(
                "grok-4.6",
                Usage {
                    input_tokens: 1_000_000,
                    output_tokens: 1_000_000,
                    cached_tokens: 0,
                    cache_write_tokens: 0,
                },
            )
            .unwrap();
        assert!((cost - 30.0).abs() < 1e-9);
    }

    #[test]
    fn openrouter_catalog_fixture() {
        let json = include_str!("../fixtures/openrouter_models.json");
        let mut book = PriceBook::new();
        let models = crate::llm::parse_models_json(json).unwrap();
        book.ingest_model_info(&models);
        assert!(!models.is_empty());
        // prompt 0.000003 / token = $3 / M; completion 0.000015 = $15 / M
        let cost = book
            .cost(
                "anthropic/claude-sonnet-4.6",
                Usage {
                    input_tokens: 1_000_000,
                    output_tokens: 1_000_000,
                    cached_tokens: 0,
                    cache_write_tokens: 0,
                },
            )
            .unwrap();
        assert!((cost - 18.0).abs() < 1e-6, "{cost}");
    }

    /// Anthropic bills a prompt in three parts: plain input, cache reads
    /// (0.1×), and cache writes (1.25×). Before, writes were not counted and
    /// reads were subtracted from a count that already left them out.
    #[test]
    fn cache_reads_and_writes_are_priced_at_their_own_rates() {
        let mut cfg = Config::default();
        cfg.pricing.insert(
            "claude-sonnet-5".into(),
            PriceOverride {
                input_per_million: Some(3.0),
                cached_per_million: Some(0.3),
                output_per_million: Some(15.0),
                cache_write_per_million: Some(3.75),
            },
        );
        let book = PriceBook::from_config(&cfg);
        let cost = book
            .cost(
                "claude-sonnet-5",
                Usage {
                    input_tokens: 1_000_000 + 2_000_000 + 400_000,
                    output_tokens: 100_000,
                    cached_tokens: 2_000_000,
                    cache_write_tokens: 400_000,
                },
            )
            .unwrap();
        let expected = 3.0 + 2.0 * 0.3 + 0.4 * 3.75 + 0.1 * 15.0;
        assert!((cost - expected).abs() < 1e-9, "{cost} vs {expected}");
    }

    #[test]
    fn openrouter_cache_rates_are_read() {
        let json = r#"{"data":[{"id":"anthropic/claude-sonnet-5","pricing":{
            "prompt":"0.000003","completion":"0.000015",
            "input_cache_read":"0.0000003","input_cache_write":"0.00000375"}}]}"#;
        let mut book = PriceBook::new();
        book.ingest_model_info(&crate::llm::parse_models_json(json).unwrap());
        let r = book.rates("anthropic/claude-sonnet-5").unwrap();
        assert!((r.cached_per_million - 0.3).abs() < 1e-9);
        assert!((r.cache_write_per_million.unwrap() - 3.75).abs() < 1e-9);
    }

    fn row(id: &str, input: f64, output: f64) -> crate::llm::ModelInfo {
        crate::llm::ModelInfo {
            input_per_million: Some(input),
            output_per_million: Some(output),
            ..crate::llm::ModelInfo::named(id, None)
        }
    }

    /// The user's own audit turn on 0.31.0: Opus 5.5 read 26,478 of 27,691
    /// prompt tokens from the cache and Ryter said $0.16, every token at
    /// the input rate, because the model list (input and output only) had
    /// been laid over the shipped row and its cached rate. The list fills
    /// what the book does not know; it never undoes a cache discount.
    #[test]
    fn a_list_without_cache_prices_keeps_the_known_cache_rate() {
        let usage = Usage {
            input_tokens: 27_691,
            output_tokens: 2_642,
            cached_tokens: 26_478,
            cache_write_tokens: 0,
        };
        let mut book = PriceBook::new();
        book.ingest_model_info(&[row("claude-opus-5-5", 4.0, 20.0)]);
        let cost = book.cost("claude-opus-5-5", usage).unwrap();
        let expected = 1_213.0 * 4.0 / 1e6 + 26_478.0 * 0.20 / 1e6 + 2_642.0 * 20.0 / 1e6;
        assert!(
            (cost - expected).abs() < 1e-9,
            "{cost} vs {expected}, not 0.163604"
        );
        let r = book.rates("claude-opus-5-5").unwrap();
        assert_eq!(
            r.cache_write_per_million,
            Some(5.0),
            "the write rate rides too"
        );

        // A model nobody prices the cache of: no discount is invented.
        book.ingest_model_info(&[row("vendor/new-model", 1.0, 2.0)]);
        let r = book.rates("vendor/new-model").unwrap();
        assert_eq!(
            (r.cached_per_million, r.cache_write_per_million),
            (1.0, None)
        );
    }

    const PULLED: &str = r#"{"fetched": 1, "source": "test", "providers": {
        "anthropic": {"claude-opus-9": {"input": 1.0, "output": 5.0, "cache_read": 0.1, "cache_write": 1.25}},
        "xai": {"grok-9": {"input": 2.0, "output": 6.0, "cache_read": 0.5,
            "tiers": [{"size": 200000, "input": 4.0, "output": 12.0, "cache_read": 1.0}]}},
        "deepseek": {"deepseek-chat": {"input": 0.28, "output": 0.42, "cache_read": 0.028},
                     "shared-id": {"input": 1.0, "output": 1.0}},
        "other": {"shared-id": {"input": 2.0, "output": 2.0},
                  "claude-opus-9": {"input": 9.0, "output": 9.0}}
    }}"#;

    /// The pulled catalog prices what the shipped tables don't know, by
    /// the provider of each configured connection; a kind with no provider
    /// of its own takes any row the providers agree on.
    #[test]
    fn the_pulled_catalog_prices_by_the_connections_providers() {
        // The four built-ins: anthropic's and xai's rows, nobody else's.
        let mut cfg = Config::default();
        let mut book = PriceBook::from_config(&cfg);
        assert_eq!(
            book.ingest_pulled(&cfg, PULLED),
            2,
            "anthropic's and xai's rows"
        );
        let r = book.rates("claude-opus-9").unwrap();
        assert_eq!((r.input_per_million, r.cached_per_million), (1.0, 0.1));
        assert_eq!(book.rates("grok-9").unwrap().long_threshold, Some(200_001));
        assert!(book.rates("deepseek-chat").is_none(), "no open kind");
        assert!(book.rates("shared-id").is_none());

        cfg.connections.insert(
            "local".into(),
            crate::config::connection_template("openai_compat").unwrap(),
        );
        let mut book = PriceBook::from_config(&cfg);
        assert_eq!(
            book.ingest_pulled(&cfg, PULLED),
            3,
            "the built-ins' rows and deepseek-chat"
        );
        assert_eq!(
            book.rates("deepseek-chat").unwrap().cached_per_million,
            0.028
        );
        assert!(book.rates("shared-id").is_none(), "two providers disagree");
        assert_eq!(
            book.rates("claude-opus-9").unwrap().input_per_million,
            1.0,
            "the named provider's row, not other's"
        );

        // A list with only input and output defers to the pulled row.
        book.ingest_model_info(&[row("claude-opus-9", 1.0, 5.0)]);
        assert_eq!(book.rates("claude-opus-9").unwrap().cached_per_million, 0.1);
        // Garbage is no catalog.
        assert_eq!(PriceBook::new().ingest_pulled(&cfg, "nope"), 0);
    }

    #[test]
    fn load_reads_the_pulled_file_under_home() {
        let home = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.connections.insert(
            "spacexsi".into(),
            crate::config::connection_template("spacexsi").unwrap(),
        );
        assert!(PriceBook::load(&cfg, home.path()).rates("grok-9").is_none());
        std::fs::write(crate::prices::cache_path(home.path()), PULLED).unwrap();
        let r = PriceBook::load(&cfg, home.path()).rates("grok-9").unwrap();
        assert_eq!(r.long_threshold, Some(200_001));
        assert_eq!(r.long_cached_per_million, Some(1.0));
        // Off: the file on disk is not read either.
        cfg.spend.catalog = false;
        assert!(PriceBook::load(&cfg, home.path()).rates("grok-9").is_none());
    }

    /// A model both sources know is priced by the shipped table, read by a
    /// person against the provider's page; a wrong or stale pulled row
    /// never overrides it, and a list without cache rates keeps it too.
    #[test]
    fn the_shipped_row_wins_over_the_pulled_one() {
        let pulled = r#"{"fetched": 1, "source": "test", "providers": {
            "anthropic": {"claude-opus-5-5": {"input": 99.0, "output": 199.0, "cache_read": 98.0},
                          "claude-opus-9": {"input": 1.0, "output": 5.0, "cache_read": 0.1}}}}"#;
        let cfg = Config::default();
        let mut book = PriceBook::from_config(&cfg);
        assert_eq!(book.ingest_pulled(&cfg, pulled), 2);
        let r = book.rates("claude-opus-5-5").unwrap();
        assert_eq!(
            (
                r.input_per_million,
                r.cached_per_million,
                r.output_per_million
            ),
            (4.0, 0.20, 20.0),
            "the shipped Opus 5.5 row, not the pulled one"
        );
        assert_eq!(book.rates("claude-opus-9").unwrap().input_per_million, 1.0);
        // A list row with input and output only keeps the shipped row.
        book.ingest_model_info(&[crate::llm::ModelInfo {
            id: "claude-opus-5-5".into(),
            context_length: None,
            input_per_million: Some(4.0),
            output_per_million: Some(20.0),
            cached_per_million: None,
            cache_write_per_million: None,
            connection: None,
            created: None,
            tools: None,
            images: None,
            runtime: None,
            reasoning: None,
        }]);
        let r = book.rates("claude-opus-5-5").unwrap();
        assert_eq!(r.cached_per_million, 0.20);
        assert_eq!(r.cache_write_per_million, Some(5.0));
    }
}
#[test]
fn missing_or_invalid_override_rates_never_become_free() {
    for model in ["fixture-unknown", "grok-4.6"] {
        for (input, output) in [
            (Some(1.0), None),
            (None, Some(1.0)),
            (Some(-1.0), Some(1.0)),
            (Some(f64::NAN), Some(1.0)),
            (Some(1.0), Some(f64::INFINITY)),
        ] {
            let mut cfg = Config::default();
            cfg.pricing.insert(
                model.into(),
                PriceOverride {
                    input_per_million: input,
                    output_per_million: output,
                    ..PriceOverride::default()
                },
            );
            let book = PriceBook::from_config(&cfg);
            assert_eq!(
                book.cost(
                    model,
                    Usage {
                        output_tokens: 1_000,
                        ..Usage::default()
                    }
                ),
                None,
                "{model}: {input:?}/{output:?}"
            );
        }
    }
    let mut cfg = Config::default();
    cfg.pricing.insert(
        "free-fixture".into(),
        PriceOverride {
            input_per_million: Some(0.0),
            output_per_million: Some(0.0),
            ..PriceOverride::default()
        },
    );
    assert_eq!(
        PriceBook::from_config(&cfg).cost(
            "free-fixture",
            Usage {
                input_tokens: 100,
                output_tokens: 100,
                ..Usage::default()
            }
        ),
        Some(0.0)
    );
}

/// An hour's cache writes cost twice the input price, where the book
/// holds the five minutes' 1.25× (0.77.0).
#[test]
fn an_hours_cache_writes_cost_twice_the_input() {
    let five = Rates {
        cache_write_per_million: Some(6.25),
        ..Rates::per_million(5.0, 25.0)
    };
    let usage = Usage {
        input_tokens: 1_000_000,
        cache_write_tokens: 1_000_000,
        ..Usage::default()
    };
    assert!((five.cost(usage) - 6.25).abs() < 1e-9);
    assert!((five.hour_writes().cost(usage) - 10.0).abs() < 1e-9);
}
