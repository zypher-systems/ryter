//! `web_fetch` and `web_search` (`[features] web`), for the plan mode.
//! The search goes through a provider of the user's choosing
//! (`[search]`): Tavily with a key, or a SearXNG server of their own.

use serde_json::{Value, json};
use std::net::IpAddr;
use std::time::Duration;

use crate::config::SearchConfig;
use crate::error::{Error, Result};
use crate::tools::{ToolContext, ToolOutput};

const MAX_BYTES: usize = 1_000_000;
const MAX_CHARS: usize = 24_000;
const TIMEOUT: Duration = Duration::from_secs(15);
/// The most of a result's text the model is shown.
const MAX_SNIPPET: usize = 400;
const DEFAULT_RESULTS: u8 = 5;
const MAX_RESULTS: u8 = 10;
const TAVILY: &str = "https://api.tavily.com/search";

/// Where `web_search` looks, with its key read once when the session is
/// made.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Search {
    pub provider: Provider,
    pub max_results: u8,
}

/// A search provider.
#[derive(Clone, PartialEq, Eq, Default)]
pub enum Provider {
    /// `[search]` names none: `web_search` says how to set one.
    #[default]
    None,
    /// Tavily, with the key stored as `tavily` (or `TAVILY_API_KEY`).
    Tavily { key: Option<String> },
    /// A SearXNG server of the user's, by its address.
    Searxng { url: String },
    /// A `provider` word the gate does not know.
    Unknown(String),
}

/// The key never prints: a `{:?}` of the context once would have.
impl std::fmt::Debug for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => write!(f, "None"),
            Self::Tavily { key } => write!(
                f,
                "Tavily {{ key: {} }}",
                if key.is_some() { "Some(…)" } else { "None" }
            ),
            Self::Searxng { url } => write!(f, "Searxng {{ url: {url:?} }}"),
            Self::Unknown(p) => write!(f, "Unknown({p:?})"),
        }
    }
}

/// The variable a Tavily key may be read from. Hidden from every child in
/// [`crate::config::load_at`], before any MCP server starts; the call in
/// [`Search::from_config`] is for a `Search` built without a config load.
pub(crate) const TAVILY_KEY_VAR: &str = "TAVILY_API_KEY";

impl Search {
    /// From `[search]`, reading the key where there is one. The variable
    /// is hidden from every shell and MCP child, set or not, as a
    /// connection's `env_key` is.
    pub fn from_config(cfg: &SearchConfig) -> Self {
        crate::tools::shell::hide_env(TAVILY_KEY_VAR);
        let key = std::env::var(TAVILY_KEY_VAR)
            .ok()
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty())
            .or_else(|| crate::config::stored_secret("tavily"));
        Self::from_parts(cfg, key)
    }

    /// [`Self::from_config`] with the key already in hand.
    pub fn from_parts(cfg: &SearchConfig, tavily_key: Option<String>) -> Self {
        let provider = match cfg.provider.trim().to_ascii_lowercase().as_str() {
            "" | "none" | "off" => Provider::None,
            "tavily" => Provider::Tavily { key: tavily_key },
            "searxng" | "searx" => Provider::Searxng {
                url: cfg
                    .url
                    .clone()
                    .unwrap_or_else(|| "http://localhost:8080".to_string())
                    .trim_end_matches('/')
                    .to_string(),
            },
            other => Provider::Unknown(other.to_string()),
        };
        Self {
            provider,
            max_results: match cfg.max_results {
                0 => DEFAULT_RESULTS,
                n => n.min(MAX_RESULTS),
            },
        }
    }
}

/// One result, whichever provider found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hit {
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub date: Option<String>,
}

pub fn web_fetch(args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    if !ctx.web {
        return Ok(ToolOutput::err(
            "web_fetch disabled ([features] web = false)",
        ));
    }
    let url = args
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Config("web_fetch: missing url".into()))?;
    let page = Page::of(args);
    Ok(match fetch(url, &blocked_host, true) {
        Ok(fetched) => page.render(&fetched),
        Err(e) => ToolOutput::err(e.to_string()),
    })
}

pub fn web_search(args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    if !ctx.web {
        return Ok(ToolOutput::err(
            "web_search disabled ([features] web = false)",
        ));
    }
    let q = args
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .ok_or_else(|| Error::Config("web_search: missing query".into()))?;
    let n = args
        .get("max_results")
        .and_then(Value::as_u64)
        .map_or(ctx.search.max_results, |n| {
            n.clamp(1, u64::from(MAX_RESULTS)) as u8
        });
    let hits = match &ctx.search.provider {
        Provider::None => {
            return Ok(ToolOutput::err(
                "web_search: no search provider is set. Tell the user: in ~/.ryter/config.toml, \
                 `[search] provider = \"tavily\"` with a key (`ryter connections set-key tavily`, \
                 or /provider set-key tavily), or `provider = \"searxng\"` with `url = \
                 \"http://localhost:8080\"` for a server of their own.",
            ));
        }
        Provider::Unknown(p) => {
            return Ok(ToolOutput::err(format!(
                "web_search: unknown provider {p:?} in [search]; tavily or searxng"
            )));
        }
        Provider::Tavily { key: None } => {
            return Ok(ToolOutput::err(
                "web_search: Tavily is set but has no key. Tell the user: `ryter connections \
                 set-key tavily`, /provider set-key tavily, or TAVILY_API_KEY in the environment.",
            ));
        }
        Provider::Tavily { key: Some(key) } => tavily(key, q, n),
        Provider::Searxng { url } => searxng(url, q, n),
    };
    match hits {
        Ok(hits) if hits.is_empty() => Ok(ToolOutput::ok(format!("no results for {q:?}"))),
        Ok(hits) => Ok(ToolOutput::ok(render(&hits))),
        Err(e) => Ok(ToolOutput::err(format!("web_search: {e}"))),
    }
}

fn client(redirects: reqwest::redirect::Policy) -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .timeout(TIMEOUT)
        .redirect(redirects)
        .user_agent(format!("ryter/{}", crate::VERSION))
        .build()
        .map_err(|e| Error::Io(e.to_string()))
}

/// Whether a SearXNG redirect may be followed: back to the server the user
/// named, or to any public host; never to a private or metadata address
/// the user did not name. The server itself may be private by the user's
/// configuration; a redirect from it is not theirs.
fn searxng_redirect_allowed(base_host: Option<&str>, next_host: &str) -> bool {
    base_host.is_some_and(|b| b.eq_ignore_ascii_case(next_host)) || !blocked_host(next_host)
}

/// A client for the user's SearXNG: at most three redirects, each judged
/// by [`searxng_redirect_allowed`].
fn searxng_client(base_host: Option<String>) -> Result<reqwest::blocking::Client> {
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 3 {
            return attempt.error("too many redirects");
        }
        let host = attempt.url().host_str().unwrap_or("").to_string();
        if searxng_redirect_allowed(base_host.as_deref(), &host) {
            attempt.follow()
        } else {
            attempt.error(format!("redirected to a private address ({host})"))
        }
    });
    client(policy)
}

fn json_body(resp: reqwest::blocking::Response, who: &str) -> Result<Value> {
    use std::io::Read;
    let status = resp.status();
    // Read to the cap and one byte more, not the whole answer first.
    let mut raw = Vec::new();
    resp.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(|e| Error::Io(e.to_string()))?;
    if raw.len() > MAX_BYTES {
        return Err(Error::Io(format!("{who}: the answer is too large")));
    }
    if !status.is_success() {
        let text = String::from_utf8_lossy(&raw);
        let line = text
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(200)
            .collect::<String>();
        return Err(Error::Io(format!("{who}: HTTP {} {line}", status.as_u16())));
    }
    serde_json::from_slice(&raw).map_err(|e| Error::Io(format!("{who}: not JSON ({e})")))
}

fn tavily(key: &str, q: &str, n: u8) -> Result<Vec<Hit>> {
    let resp = client(reqwest::redirect::Policy::limited(3))?
        .post(TAVILY)
        .bearer_auth(key)
        .json(&json!({
            "query": q,
            "max_results": n,
            "search_depth": "basic",
            "include_answer": false,
            "include_raw_content": false,
        }))
        .send()
        .map_err(|e| Error::Io(e.to_string()))?;
    Ok(parse_tavily(&json_body(resp, "Tavily")?))
}

/// A SearXNG server of the user's: its address is theirs to choose, a
/// private one included.
fn searxng(base: &str, q: &str, n: u8) -> Result<Vec<Hit>> {
    let url = format!("{base}/search?q={}&format=json", urlencoding(q));
    let base_host = reqwest::Url::parse(base)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string));
    let resp = searxng_client(base_host.clone())?
        .get(&url)
        .send()
        .map_err(|e| Error::Io(e.to_string()))?;
    // The policy judged each hop; the last answer's host once more, as
    // `web_fetch` does.
    if let Some(h) = resp.url().host_str() {
        if !searxng_redirect_allowed(base_host.as_deref(), h) {
            return Err(Error::Config(format!(
                "SearXNG: redirected to a private address ({h})"
            )));
        }
    }
    let mut hits = parse_searxng(&json_body(resp, "SearXNG")?);
    hits.truncate(usize::from(n));
    Ok(hits)
}

fn hit(title: &Value, url: &Value, content: &Value, date: &Value) -> Option<Hit> {
    let url = url.as_str()?.trim();
    if url.is_empty() {
        return None;
    }
    let snippet: String = content
        .as_str()
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let snippet = if snippet.chars().count() > MAX_SNIPPET {
        let cut: String = snippet.chars().take(MAX_SNIPPET).collect();
        format!("{}…", cut.trim_end())
    } else {
        snippet
    };
    Some(Hit {
        title: title.as_str().unwrap_or("").trim().to_string(),
        url: url.to_string(),
        snippet,
        date: date
            .as_str()
            .map(|d| d.chars().take(10).collect())
            .filter(|d: &String| !d.is_empty()),
    })
}

/// Tavily's answer: `results[]` of `title`, `url`, `content`,
/// `published_date`.
pub(crate) fn parse_tavily(v: &Value) -> Vec<Hit> {
    v["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| hit(&r["title"], &r["url"], &r["content"], &r["published_date"]))
        .collect()
}

/// SearXNG's JSON: `results[]` of `title`, `url`, `content`,
/// `publishedDate`.
pub(crate) fn parse_searxng(v: &Value) -> Vec<Hit> {
    v["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| hit(&r["title"], &r["url"], &r["content"], &r["publishedDate"]))
        .collect()
}

/// What the model reads: a numbered list, one result in three lines.
pub(crate) fn render(hits: &[Hit]) -> String {
    let mut out = String::new();
    for (i, h) in hits.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&format!(
            "{}. {}",
            i + 1,
            if h.title.is_empty() { &h.url } else { &h.title }
        ));
        if let Some(d) = &h.date {
            out.push_str(&format!(" ({d})"));
        }
        out.push_str(&format!("\n   {}", h.url));
        if !h.snippet.is_empty() {
            out.push_str(&format!("\n   {}", h.snippet));
        }
    }
    out
}

/// The most bytes of text one page of `web_fetch` returns, under the
/// output cap with room for its last line: a page of wide characters is
/// cut by bytes before it is cut in the middle by the cap.
const PAGE_BYTES: usize = 28_000;

/// The part of a page a `web_fetch` call asks for, in characters of the
/// page's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Page {
    pub offset: usize,
    pub max_chars: usize,
}

impl Page {
    /// `offset` (0) and `max_chars` (24000, and at most that) from the
    /// call; anything unreadable is the default.
    pub(crate) fn of(args: &Value) -> Self {
        let n = |key: &str| {
            args.get(key)
                .and_then(|v| v.as_u64().or_else(|| v.as_str()?.trim().parse().ok()))
                .map(|n| usize::try_from(n).unwrap_or(usize::MAX))
        };
        Self {
            offset: n("offset").unwrap_or(0),
            max_chars: n("max_chars")
                .filter(|n| *n > 0)
                .map_or(MAX_CHARS, |n| n.clamp(200, MAX_CHARS)),
        }
    }

    /// What the call asks beyond the page itself, as both screens show it.
    pub(crate) fn words(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.offset > 0 {
            out.push(format!("from char {}", self.offset));
        }
        if self.max_chars != MAX_CHARS {
            out.push(format!("{} chars", self.max_chars));
        }
        out
    }

    /// The asked part of a fetched page, with a last line saying which
    /// part it is and where the next starts when there is more.
    fn render(&self, fetched: &Fetched) -> ToolOutput {
        let text = if fetched.html {
            html_text(&fetched.body)
        } else {
            fetched.body.trim().to_string()
        };
        let total = text.chars().count();
        if self.offset > 0 && self.offset >= total {
            return ToolOutput::err(format!(
                "web_fetch: offset {} is past the end; the page has {total} characters",
                self.offset
            ));
        }
        let start = text
            .char_indices()
            .nth(self.offset)
            .map_or(text.len(), |(i, _)| i);
        let mut end = start;
        let mut taken = 0usize;
        for (i, c) in text[start..].char_indices() {
            if taken == self.max_chars || i + c.len_utf8() > PAGE_BYTES {
                break;
            }
            end = start + i + c.len_utf8();
            taken += 1;
        }
        // A part that stops short of the end stops at a word's end, when
        // there is one near: the next starts at the next word.
        if end < text.len() {
            let part = &text[start..end];
            if let Some(cut) = part.rfind(char::is_whitespace) {
                let kept = part[..cut].chars().count();
                if kept * 10 >= taken * 9 {
                    taken = kept;
                    end = start + cut;
                }
            }
        }
        let last = self.offset + taken;
        let mut out = String::new();
        if !fetched.status.is_success() {
            out.push_str(&format!("HTTP {}\n", fetched.status));
        }
        out.push_str(&text[start..end]);
        if self.offset > 0 || last < total {
            let rest = if last < total {
                format!("more at offset {last}")
            } else {
                "the end of the page".to_string()
            };
            out.push_str(&format!(
                "\n\n[chars {}–{last} of {total}; {rest}]",
                self.offset
            ));
        }
        ToolOutput::ok(out)
    }
}

/// The part of a page a `web_fetch` output holds, from its last line:
/// `chars 24000–48000 of 95000`. `None` for a page returned whole.
pub(crate) fn page_range(output: &str) -> Option<String> {
    let line = output.trim_end().lines().last()?;
    let inner = line.strip_prefix("[chars ")?.strip_suffix(']')?;
    let (range, _) = inner.split_once(';')?;
    Some(format!("chars {range}"))
}

/// A fetched answer: its status, its body as text, and whether it is HTML.
struct Fetched {
    status: reqwest::StatusCode,
    body: String,
    html: bool,
}

/// GET `url` unless `blocked` refuses its host, before the request or
/// after its redirects. `proxies`: the machine's proxy settings apply, as
/// they do to every request Ryter makes; the tests' own server is reached
/// directly.
fn fetch(url: &str, blocked: &dyn Fn(&str) -> bool, proxies: bool) -> Result<Fetched> {
    use std::io::Read;
    let parsed = reqwest::Url::parse(url).map_err(|e| Error::Config(format!("url: {e}")))?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(Error::Config("only http/https URLs are allowed".into()));
    }
    let host = parsed.host_str().unwrap_or("");
    if blocked(host) {
        return Err(Error::Config(format!("blocked host {host}")));
    }
    let mut builder = reqwest::blocking::Client::builder()
        .timeout(TIMEOUT)
        .redirect(reqwest::redirect::Policy::limited(5))
        .user_agent(format!("ryter/{}", crate::VERSION));
    if !proxies {
        builder = builder.no_proxy();
    }
    let client = builder.build().map_err(|e| Error::Io(e.to_string()))?;
    let resp = client
        .get(parsed)
        .send()
        .map_err(|e| Error::Io(e.to_string()))?;
    if let Some(h) = resp.url().host_str() {
        if blocked(h) {
            return Err(Error::Config(format!("redirected to blocked host {h}")));
        }
    }
    let status = resp.status();
    let kind = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_ascii_lowercase);
    // Read to the cap and one byte more, not the whole answer first.
    let mut raw = Vec::new();
    resp.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(|e| Error::Io(e.to_string()))?;
    if raw.len() > MAX_BYTES {
        return Err(Error::Io("response larger than 1MB".into()));
    }
    let body = String::from_utf8_lossy(&raw).into_owned();
    let html = match &kind {
        Some(k) => k.contains("html"),
        None => body.trim_start().starts_with('<'),
    };
    Ok(Fetched { status, body, html })
}

/// An HTML page as text a model reads well: paragraphs and headings on
/// lines of their own (`## Install`), list items as `- `, table cells
/// between ` | `, code in backticks and fences, links as `[text](href)`;
/// scripts, styles and other markup left out, and character references
/// decoded. When the page marks its content with `<main>`, that is what is
/// returned, under the page's title; `<article>` likewise, but only when
/// the articles hold at least half the page's text, since a page also uses
/// them for teasers, related posts and comments beside a body in a `<div>`. The WHATWG tokenizer reads
/// it, so broken markup reads as a browser would read it.
pub(crate) fn html_text(html: &str) -> String {
    use html5ever::tendril::StrTendril;
    use html5ever::tokenizer::{BufferQueue, Tokenizer, TokenizerOpts};
    let input = BufferQueue::default();
    input.push_back(StrTendril::from(html));
    let tok = Tokenizer::new(Reader::default(), TokenizerOpts::default());
    // Only a sink that asks for a script's run stops the tokenizer early,
    // and this one never does; bounded all the same.
    for _ in 0..16 {
        if matches!(tok.feed(&input), html5ever::TokenizerResult::Done) || input.is_empty() {
            break;
        }
    }
    tok.end();
    tok.sink.0.take().finish()
}

/// Elements whose content is not text to read.
const SKIPPED: &[&str] = &[
    "script", "style", "noscript", "template", "svg", "math", "iframe", "canvas", "select",
    "button",
];
// `<object>` is not left out: what it holds besides void `<param>`s is
// the fallback a reader is shown, and an unclosed one would hide the rest
// of the page.
/// Elements the tokenizer must read as raw text, or their content would be
/// read as markup.
const RAW: &[&str] = &[
    "script", "style", "noscript", "iframe", "xmp", "noembed", "noframes",
];
/// Elements that stand as a paragraph: a blank line before and after.
const PARAGRAPHS: &[&str] = &[
    "p",
    "ul",
    "ol",
    "dl",
    "table",
    "blockquote",
    "section",
    "article",
    "main",
    "header",
    "footer",
    "nav",
    "aside",
    "figure",
    "form",
    "fieldset",
    "details",
    "address",
];
/// Elements that start a line of their own.
const LINES: &[&str] = &[
    "div",
    "li",
    "tr",
    "dt",
    "dd",
    "summary",
    "figcaption",
    "caption",
    "label",
    "legend",
];

#[derive(Default)]
struct Reader(std::cell::RefCell<Text>);

#[derive(Default)]
struct Text {
    out: String,
    /// Blank lines owed before the next text: 1 a line end, 2 a paragraph.
    breaks: usize,
    space: bool,
    /// What the next text on its line starts with (`## `, `- `).
    prefix: String,
    /// The open elements whose content is left out, innermost last. A
    /// stack, not a count, so an end tag closes what a browser would close
    /// and a start tag that implies an end (a `<button>` in a `<button>`)
    /// does not leave the rest of the page hidden.
    skip: Vec<String>,
    pre: usize,
    /// Each open list: `None` for bullets, the next number for `<ol>`.
    lists: Vec<Option<u32>>,
    /// Cells so far in the row, for the ` | ` between them.
    cells: usize,
    /// An open link's address, and whether its text has started.
    link: Option<(String, bool)>,
    title: Option<String>,
    in_title: bool,
    /// What `<main>` and `<article>` hold of `out`.
    main: Region,
    article: Region,
}

/// An element marking content: how deep it is open, where the open one
/// began in `out`, and the parts of `out` it held.
#[derive(Default)]
struct Region {
    depth: usize,
    from: usize,
    parts: Vec<(usize, usize)>,
}

impl Region {
    fn close(&mut self, at: usize) {
        if self.depth > 0 {
            self.depth -= 1;
            if self.depth == 0 {
                self.parts.push((self.from, at));
            }
        }
    }

    /// The text it held, its parts a paragraph apart.
    fn text(&self, out: &str) -> String {
        self.parts
            .iter()
            .map(|(a, b)| out[*a..*b].trim())
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

impl Text {
    fn block(&mut self, n: usize) {
        self.breaks = self.breaks.max(n);
        self.space = false;
    }

    /// Settle what is owed before visible text: line ends, a prefix, a space.
    fn settle(&mut self) {
        if self.breaks > 0 {
            if !self.out.is_empty() {
                while self.out.ends_with([' ', '\t']) {
                    self.out.pop();
                }
                let have = self.out.len() - self.out.trim_end_matches('\n').len();
                for _ in have..self.breaks {
                    self.out.push('\n');
                }
            }
            self.breaks = 0;
            self.space = false;
            if !self.lists.is_empty() && self.prefix.is_empty() {
                // A line inside a list item lines up under its text.
                self.out.push_str(&"  ".repeat(self.lists.len()));
            }
            let prefix = std::mem::take(&mut self.prefix);
            self.out.push_str(&prefix);
        } else if self.space {
            if !self.out.is_empty() && !self.out.ends_with([' ', '\n']) {
                self.out.push(' ');
            }
            self.space = false;
        }
        if let Some((_, started @ false)) = &mut self.link {
            *started = true;
            self.out.push('[');
        }
    }

    fn word(&mut self, s: &str) {
        self.settle();
        self.out.push_str(s);
    }

    fn chars(&mut self, s: &str) {
        if self.in_title {
            self.title.get_or_insert_with(String::new).push_str(s);
            return;
        }
        if !self.skip.is_empty() {
            return;
        }
        if self.pre > 0 {
            for line in s.split_inclusive('\n') {
                self.settle();
                self.out.push_str(line);
            }
            return;
        }
        if s.starts_with(char::is_whitespace) {
            self.space = true;
        }
        for (i, w) in s.split_whitespace().enumerate() {
            if i > 0 {
                self.space = true;
            }
            self.word(w);
        }
        if s.ends_with(char::is_whitespace) {
            self.space = true;
        }
    }

    fn start(&mut self, name: &str, tag: &html5ever::tokenizer::Tag) {
        // A `<select>` or a form control in an open `<select>` ends it, as
        // a browser's parser does, and is itself left out.
        if matches!(name, "select" | "input" | "textarea" | "keygen")
            && self.skip.last().is_some_and(|s| s == "select")
        {
            self.skip.pop();
            return;
        }
        if SKIPPED.contains(&name) {
            // A `<button>` in an open `<button>` closes it and opens itself:
            // still one deep.
            let reopens = name == "button" && self.skip.last().is_some_and(|s| s == "button");
            if !tag.self_closing && !reopens {
                self.skip.push(name.to_string());
            }
            return;
        }
        if !self.skip.is_empty() {
            return;
        }
        if name == "title" && self.title.is_none() {
            self.in_title = true;
            return;
        }
        let attr = |key: &str| {
            tag.attrs
                .iter()
                .find(|a| &*a.name.local == key)
                .map(|a| a.value.to_string())
        };
        if matches!(name, "main" | "article") {
            if self.region(name).depth == 0 {
                self.block(2);
                self.settle_breaks_only();
                let at = self.out.len();
                self.region(name).from = at;
            }
            self.region(name).depth += 1;
        }
        match name {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.block(2);
                let level = name[1..].parse::<usize>().unwrap_or(1);
                self.prefix = format!("{} ", "#".repeat(level));
            }
            "ul" | "ol" => {
                self.block(if self.lists.is_empty() { 2 } else { 1 });
                self.lists.push((name == "ol").then_some(1));
            }
            "li" => {
                self.block(1);
                let depth = self.lists.len().saturating_sub(1);
                let mark = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        format!("{}. ", *n - 1)
                    }
                    _ => "- ".to_string(),
                };
                self.prefix = format!("{}{mark}", "  ".repeat(depth));
            }
            "tr" => {
                self.block(1);
                self.cells = 0;
            }
            "td" | "th" => {
                if self.cells > 0 {
                    self.settle();
                    self.out.push_str(" | ");
                }
                self.cells += 1;
            }
            "br" => {
                self.block(1);
                // Two in a row are a blank line.
                if self.out.ends_with('\n') && !self.out.ends_with("\n\n") {
                    self.out.push('\n');
                }
            }
            "hr" => {
                self.block(2);
                self.word("---");
                self.block(2);
            }
            "pre" => {
                self.block(2);
                self.word("```");
                self.block(1);
                self.pre += 1;
            }
            "code" if self.pre == 0 => self.word("`"),
            "a" => {
                self.link = attr("href")
                    .map(|h| h.trim().to_string())
                    .filter(|h| {
                        !h.is_empty() && !h.starts_with('#') && !h.starts_with("javascript:")
                    })
                    .map(|h| (h, false));
            }
            "img" => {
                if let Some(alt) = attr("alt").filter(|a| !a.trim().is_empty()) {
                    self.space = true;
                    self.word(&format!("[image: {}]", alt.trim()));
                    self.space = true;
                }
            }
            n if PARAGRAPHS.contains(&n) => self.block(2),
            n if LINES.contains(&n) => self.block(1),
            _ => {}
        }
    }

    fn region(&mut self, name: &str) -> &mut Region {
        if name == "main" {
            &mut self.main
        } else {
            &mut self.article
        }
    }

    /// Owed line ends written, with no prefix or space: where a content
    /// part starts.
    fn settle_breaks_only(&mut self) {
        if self.breaks > 0 && !self.out.is_empty() {
            let have = self.out.len() - self.out.trim_end_matches('\n').len();
            for _ in have..self.breaks {
                self.out.push('\n');
            }
        }
    }

    fn end(&mut self, name: &str) {
        if SKIPPED.contains(&name) {
            // Closes the innermost one of its name and what is open inside
            // it; an end tag with none open is nothing.
            if let Some(i) = self.skip.iter().rposition(|s| s == name) {
                self.skip.truncate(i);
            }
            return;
        }
        if name == "title" {
            self.in_title = false;
            return;
        }
        if !self.skip.is_empty() {
            return;
        }
        match name {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.prefix.clear();
                self.block(2);
            }
            "ul" | "ol" => {
                self.lists.pop();
                self.block(if self.lists.is_empty() { 2 } else { 1 });
            }
            "li" => {
                self.prefix.clear();
                self.block(1);
            }
            "pre" => {
                self.pre = self.pre.saturating_sub(1);
                if !self.out.ends_with('\n') {
                    self.out.push('\n');
                }
                self.out.push_str("```");
                self.block(2);
            }
            "code" if self.pre == 0 => {
                self.out.push('`');
            }
            "a" => {
                if let Some((href, true)) = self.link.take() {
                    self.out.push_str(&format!("]({href})"));
                }
            }
            n if PARAGRAPHS.contains(&n) => self.block(2),
            n if LINES.contains(&n) => self.block(1),
            _ => {}
        }
        if matches!(name, "main" | "article") {
            let at = self.out.len();
            self.region(name).close(at);
        }
    }

    fn finish(mut self) -> String {
        let end = self.out.len();
        for r in [&mut self.main, &mut self.article] {
            if r.depth > 0 {
                r.depth = 1;
                r.close(end);
            }
        }
        let whole = self.out.trim();
        let main = self.main.text(&self.out);
        let article = self.article.text(&self.out);
        let body = if !main.is_empty() {
            main
        } else if !article.is_empty() && article.len() * 2 >= whole.len() {
            article
        } else {
            whole.to_string()
        };
        let body = body
            .lines()
            .map(str::trim_end)
            .collect::<Vec<_>>()
            .join("\n");
        let title = self
            .title
            .take()
            .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|t| !t.is_empty());
        match title {
            // The title, unless the text already opens with it.
            Some(t)
                if !body
                    .chars()
                    .take(t.chars().count() + 200)
                    .collect::<String>()
                    .contains(&t) =>
            {
                if body.is_empty() {
                    format!("# {t}")
                } else {
                    format!("# {t}\n\n{body}")
                }
            }
            _ => body,
        }
    }
}

impl html5ever::tokenizer::TokenSink for Reader {
    type Handle = ();

    fn process_token(
        &self,
        token: html5ever::tokenizer::Token,
        _line: u64,
    ) -> html5ever::tokenizer::TokenSinkResult<()> {
        use html5ever::tokenizer::states::RawKind;
        use html5ever::tokenizer::{TagKind, Token, TokenSinkResult};
        let mut text = self.0.borrow_mut();
        match token {
            Token::CharacterTokens(s) => text.chars(&s),
            Token::TagToken(tag) => {
                let name = tag.name.to_string();
                match tag.kind {
                    TagKind::StartTag => {
                        text.start(&name, &tag);
                        if !tag.self_closing {
                            if name == "title" {
                                return TokenSinkResult::RawData(RawKind::Rcdata);
                            }
                            if name == "textarea" {
                                return TokenSinkResult::RawData(RawKind::Rcdata);
                            }
                            if name == "script" {
                                return TokenSinkResult::RawData(RawKind::ScriptData);
                            }
                            if RAW.contains(&name.as_str()) {
                                return TokenSinkResult::RawData(RawKind::Rawtext);
                            }
                            if name == "plaintext" {
                                return TokenSinkResult::Plaintext;
                            }
                        }
                    }
                    TagKind::EndTag => text.end(&name),
                }
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

/// Hostnames that never resolve anywhere useful, plus the well-known cloud
/// metadata names. Checked before resolution so they fail even if DNS lies.
const BLOCKED_NAMES: &[&str] = &[
    "localhost",
    "metadata",
    "metadata.google.internal",
    "metadata.goog",
    "instance-data",
];

fn blocked_host(host: &str) -> bool {
    blocked_host_by(host, resolve_host)
}

/// `blocked_host` with the resolver handed in, so the rule on what a name
/// resolves to is tested without the machine's DNS. A box behind a DNS
/// proxy once answered `example.com` with a benchmarking address and the
/// test that looked it up for real failed there.
fn blocked_host_by(host: &str, resolve: impl Fn(&str) -> std::io::Result<Vec<IpAddr>>) -> bool {
    let h = host.trim_matches(['[', ']']).to_ascii_lowercase();
    let h = h.trim_end_matches('.');
    if BLOCKED_NAMES.contains(&h)
        || h.ends_with(".localhost")
        || h.ends_with(".local")
        || h.ends_with(".internal")
        || h.ends_with(".arpa")
    {
        return true;
    }
    if let Ok(ip) = h.parse::<IpAddr>() {
        return is_nonpublic(ip);
    }
    // A name is only safe if every address it resolves to is public. Checking
    // the string alone let `metadata.google.internal` and any attacker-owned
    // name pointing at 169.254.169.254 straight through.
    match resolve(h) {
        Ok(ips) => ips.is_empty() || ips.iter().any(|ip| is_nonpublic(*ip)),
        // Refuse what cannot be checked.
        Err(_) => true,
    }
}

/// Every address `host` resolves to. The port is irrelevant to the check.
fn resolve_host(host: &str) -> std::io::Result<Vec<IpAddr>> {
    use std::net::ToSocketAddrs;
    Ok((host, 80u16).to_socket_addrs()?.map(|sa| sa.ip()).collect())
}

fn is_nonpublic(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_multicast()
                || v.is_broadcast()
                || v.is_documentation()
                || v.octets()[0] == 0
                // Carrier-grade NAT and benchmarking ranges.
                || (v.octets()[0] == 100 && (64..128).contains(&v.octets()[1]))
                || (v.octets()[0] == 198 && (18..20).contains(&v.octets()[1]))
                // Reserved / shared address space.
                || v.octets()[0] >= 240
        }
        IpAddr::V6(v) => {
            // An IPv4-mapped address is an IPv4 address wearing a hat:
            // `::ffff:169.254.169.254` is not loopback, private, or unique
            // local, so it walked past the old check.
            if let Some(v4) = v.to_ipv4_mapped() {
                return is_nonpublic(IpAddr::V4(v4));
            }
            v.is_loopback()
                || v.is_multicast()
                || v.is_unique_local()
                || v.is_unspecified()
                || v.is_unicast_link_local()
        }
    }
}

fn urlencoding(s: &str) -> String {
    let mut o = String::new();
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                o.push(*b as char);
            }
            b' ' => o.push('+'),
            _ => o.push_str(&format!("%{b:02X}")),
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_localhost_and_metadata() {
        // Literals and names, decided without touching the network.
        for host in [
            "localhost",
            "LOCALHOST",
            "foo.localhost",
            "db.local",
            "metadata",
            "metadata.google.internal",
            "metadata.google.internal.",
            "anything.internal",
            "169.254.169.254.in-addr.arpa",
            "127.0.0.1",
            "169.254.169.254",
            "10.0.0.1",
            "192.168.1.1",
            "172.16.0.1",
            "0.0.0.0",
            "100.64.0.1",
            "[::1]",
            "[fe80::1]",
            "[fd00::1]",
        ] {
            assert!(blocked_host(host), "{host} should be blocked");
        }
    }

    /// `::ffff:169.254.169.254` is an IPv4 address in an IPv6 suit: none of
    /// `is_loopback` / `is_private` / `is_unique_local` catch it.
    #[test]
    fn ipv4_mapped_ipv6_is_unwrapped() {
        for host in [
            "[::ffff:127.0.0.1]",
            "[::ffff:169.254.169.254]",
            "[::ffff:10.0.0.1]",
        ] {
            assert!(blocked_host(host), "{host} should be blocked");
        }
        assert!(is_nonpublic("::ffff:169.254.169.254".parse().unwrap()));
        assert!(!is_nonpublic("::ffff:93.184.216.34".parse().unwrap()));
    }

    #[test]
    fn public_literals_are_allowed() {
        for host in ["93.184.216.34", "1.1.1.1", "[2606:4700:4700::1111]"] {
            assert!(!blocked_host(host), "{host} should be allowed");
        }
    }

    /// A name that resolves only to public addresses is allowed; one that
    /// resolves to any non-public address, to nothing, or not at all is
    /// refused rather than assumed safe. The resolver is handed in: the
    /// machine's DNS plays no part.
    #[test]
    fn names_are_judged_by_what_they_resolve_to() {
        let public: IpAddr = "93.184.215.14".parse().unwrap();
        let metadata: IpAddr = "169.254.169.254".parse().unwrap();
        let benchmarking: IpAddr = "198.18.0.1".parse().unwrap();
        let to = |ips: Vec<IpAddr>| move |_: &str| Ok(ips.clone());
        assert!(!blocked_host_by("example.com", to(vec![public])));
        assert!(blocked_host_by("example.com", to(vec![public, metadata])));
        assert!(
            blocked_host_by("example.com", to(vec![benchmarking])),
            "a name a proxy answers with a benchmarking address is refused"
        );
        assert!(blocked_host_by("example.com", to(vec![])));
        assert!(
            blocked_host_by("nowhere.invalid", |_| Err(std::io::Error::other(
                "no such host"
            ))),
            "unresolvable names must be refused"
        );
        // The rule on the literal address and the name list needs no resolver.
        let never = |_: &str| -> std::io::Result<Vec<IpAddr>> { panic!("not resolved") };
        assert!(blocked_host_by("127.0.0.1", never));
        assert!(blocked_host_by("metadata.google.internal", never));
    }

    /// `[search]` picks the provider; the key comes with it or is missing,
    /// and the tool says so instead of searching nowhere.
    #[test]
    fn the_search_provider_is_read_from_config() {
        let none = Search::from_parts(&SearchConfig::default(), None);
        assert_eq!(none.provider, Provider::None);
        assert_eq!(none.max_results, DEFAULT_RESULTS);
        let tav = SearchConfig {
            provider: "tavily".into(),
            url: None,
            max_results: 20,
        };
        let s = Search::from_parts(&tav, Some("tvly-x".into()));
        assert_eq!(
            s.provider,
            Provider::Tavily {
                key: Some("tvly-x".into())
            }
        );
        assert_eq!(s.max_results, MAX_RESULTS);
        assert_eq!(
            Search::from_parts(&tav, None).provider,
            Provider::Tavily { key: None }
        );
        let sx = SearchConfig {
            provider: "SearXNG".into(),
            url: Some("http://localhost:8080/".into()),
            max_results: 3,
        };
        assert_eq!(
            Search::from_parts(&sx, None).provider,
            Provider::Searxng {
                url: "http://localhost:8080".into()
            }
        );
        let sx = SearchConfig {
            provider: "searxng".into(),
            url: None,
            max_results: 0,
        };
        assert_eq!(
            Search::from_parts(&sx, None).provider,
            Provider::Searxng {
                url: "http://localhost:8080".into()
            }
        );
        assert_eq!(
            Search::from_parts(
                &SearchConfig {
                    provider: "bing".into(),
                    ..Default::default()
                },
                None
            )
            .provider,
            Provider::Unknown("bing".into())
        );
        // Without a provider or a key, the tool says what to set.
        let dir = tempfile::TempDir::new().unwrap();
        let mut ctx = crate::tools::tests::ctx(crate::Role::Plan, dir.path());
        ctx.web = true;
        let out = web_search(&json!({"query": "fastify cookies"}), &ctx).unwrap();
        assert!(
            out.is_error && out.text.contains("no search provider is set"),
            "{out:?}"
        );
        ctx.search = Search::from_parts(&tav, None);
        let out = web_search(&json!({"query": "fastify cookies"}), &ctx).unwrap();
        assert!(out.is_error && out.text.contains("has no key"), "{out:?}");
    }

    /// The key read from the environment is hidden from every child, and
    /// never printed; a SearXNG redirect goes back to the user's server or
    /// to a public host, never to a private one.
    #[test]
    fn the_key_stays_out_of_children_and_debug_and_redirects_stay_public() {
        let s = Search::from_config(&SearchConfig {
            provider: "tavily".into(),
            ..Default::default()
        });
        assert!(
            crate::tools::shell::hidden_vars()
                .iter()
                .any(|v| v == "TAVILY_API_KEY")
        );
        let _ = s;
        let shown = format!(
            "{:?}",
            Provider::Tavily {
                key: Some("tvly-secret-value".into())
            }
        );
        assert!(!shown.contains("secret"), "{shown}");
        assert!(shown.contains("Some(…)"), "{shown}");
        assert_eq!(
            format!("{:?}", Provider::Tavily { key: None }),
            "Tavily { key: None }"
        );
        // Literal addresses only: a name would resolve.
        assert!(searxng_redirect_allowed(Some("10.0.0.5"), "10.0.0.5"));
        assert!(searxng_redirect_allowed(Some("10.0.0.5"), "93.184.216.34"));
        assert!(!searxng_redirect_allowed(
            Some("10.0.0.5"),
            "169.254.169.254"
        ));
        assert!(!searxng_redirect_allowed(Some("10.0.0.5"), "127.0.0.1"));
        assert!(!searxng_redirect_allowed(Some("10.0.0.5"), "localhost"));
        assert!(!searxng_redirect_allowed(Some("93.184.216.34"), "10.0.0.5"));
        assert!(!searxng_redirect_allowed(None, "169.254.169.254"));
    }

    /// Both providers' answers read as the same list.
    #[test]
    fn results_from_either_provider_read_the_same() {
        let tav = json!({"query": "x", "results": [
            {"title": "Fastify cookie plugin", "url": "https://github.com/fastify/fastify-cookie", "content": "  A plugin for  Fastify that adds support for reading and setting cookies. ", "score": 0.9, "published_date": "2024-03-01T00:00:00Z"},
            {"title": "", "url": "https://example.com/x", "content": ""},
            {"title": "no url", "content": "dropped"}
        ]});
        let hits = parse_tavily(&tav);
        assert_eq!(hits.len(), 2);
        assert_eq!(
            hits[0].snippet,
            "A plugin for Fastify that adds support for reading and setting cookies."
        );
        assert_eq!(hits[0].date.as_deref(), Some("2024-03-01"));
        let sx = json!({"results": [
            {"title": "Fastify cookie plugin", "url": "https://github.com/fastify/fastify-cookie", "content": "A plugin for Fastify that adds support for reading and setting cookies.", "publishedDate": "2024-03-01", "engine": "duckduckgo"}
        ]});
        let same = parse_searxng(&sx);
        assert_eq!(same[0], hits[0]);
        let text = render(&hits);
        assert_eq!(
            text,
            "1. Fastify cookie plugin (2024-03-01)\n   https://github.com/fastify/fastify-cookie\n   A plugin for Fastify that adds support for reading and setting cookies.\n2. https://example.com/x\n   https://example.com/x"
        );
        let long = json!({"results": [{"title": "t", "url": "https://e.com", "content": "word ".repeat(200)}]});
        let h = parse_tavily(&long);
        assert!(h[0].snippet.ends_with('…') && h[0].snippet.chars().count() <= MAX_SNIPPET + 1);
    }

    #[test]
    fn html_reads_as_text() {
        let t = html_text("<html><script>x < y && alert('no')</script><p>Hello <b>world</b></p>");
        assert_eq!(t, "Hello world");
    }

    /// A page with the furniture a real one has reads as its content:
    /// headings, lists, a table, code, links, references decoded; the
    /// scripts, styles, menus outside `<main>` and the markup gone.
    #[test]
    fn a_page_reads_as_its_content() {
        let page = r#"<!doctype html><html><head><title>Fastify &amp; cookies</title>
<style>body { color: red }</style><script>var a = "<p>not text</p>";</script></head>
<body><nav><a href="/">Home</a> <a href="/docs">Docs</a></nav>
<main><h1>Cookies</h1><p>Set a cookie with <code>reply.setCookie</code>,
   see <a href="https://example.com/api">the API</a>.</p>
<ul><li>signed</li><li>plain<ul><li>nested</li></ul></li></ul>
<ol><li>one</li><li>two</li></ol>
<table><tr><th>Name</th><th>Type</th></tr><tr><td>path</td><td>string</td></tr></table>
<pre>fn main() {
    println!("hi");
}</pre>
<p>a&lt;b &copy; 2026<br>next line</p><svg><text>drawn</text></svg></main>
<footer>© footer</footer></body></html>"#;
        let t = html_text(page);
        assert_eq!(
            t,
            "# Fastify & cookies\n\n# Cookies\n\nSet a cookie with `reply.setCookie`, see [the API](https://example.com/api).\n\n- signed\n- plain\n  - nested\n\n1. one\n2. two\n\nName | Type\npath | string\n\n```\nfn main() {\n    println!(\"hi\");\n}\n```\n\na<b © 2026\nnext line"
        );
        // An <article> beside the body (a teaser, a comment) does not
        // stand for the page: the whole of it is read.
        let t = html_text(
            "<body><div><h1>Real</h1><p>Real content here</p></div><aside><article>teaser</article></aside></body>",
        );
        assert_eq!(t, "# Real\n\nReal content here\n\nteaser");
        // One that holds most of the text does.
        let t = html_text(
            "<body><nav>Home</nav><article><h1>Post</h1><p>The body of the post, long enough to be the page.</p></article></body>",
        );
        assert_eq!(
            t,
            "# Post\n\nThe body of the post, long enough to be the page."
        );
        // Without <main>, the whole body, the scripts still left out.
        let t = html_text(
            "<body><div>first</div><div>second <a href='#top'>top</a></div><script>gone()</script></body>",
        );
        assert_eq!(t, "first\nsecond top");
    }

    /// Markup a browser closes without an end tag does not hide the rest
    /// of the page.
    #[test]
    fn unclosed_markup_hides_nothing_after_it() {
        assert_eq!(
            html_text("<p>x</p><button>A<button>B</button><p>later content</p>"),
            "x\n\nlater content"
        );
        assert_eq!(html_text("<object data=x><p>fallback</p>"), "fallback");
        assert_eq!(html_text("<select><option>a<select><p>after</p>"), "after");
        assert_eq!(
            html_text("<p>a</p><select><option>b</option><input name=q><p>after</p>"),
            "a\n\nafter"
        );
        // A stray end tag closes nothing it shouldn't.
        assert_eq!(
            html_text("<p>a</button></p><svg><g><text>no</text></svg><p>b</p>"),
            "a\n\nb"
        );
    }

    /// A one-shot HTTP server on the loopback for the tests: each
    /// connection gets the next answer. No network leaves the machine.
    fn serve(answers: Vec<(&'static str, String)>) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for (kind, body) in answers {
                let Ok((mut conn, _)) = listener.accept() else {
                    return;
                };
                let mut buf = [0u8; 4096];
                let _ = conn.read(&mut buf);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = conn.write_all(head.as_bytes());
                let _ = conn.write_all(body.as_bytes());
            }
        });
        format!("http://{addr}/page")
    }

    fn get(url: &str, args: Value) -> ToolOutput {
        let fetched = fetch(url, &|_| false, false).unwrap();
        Page::of(&args).render(&fetched)
    }

    /// A long page comes a part at a time; each ends saying which part it
    /// is and where the next starts, and the parts put together are the
    /// page.
    #[test]
    fn a_long_page_is_read_in_parts() {
        let words: Vec<String> = (0..12_000).map(|i| format!("w{i}")).collect();
        let body = format!("<html><body><p>{}</p></body></html>", words.join(" "));
        let url = serve(vec![("text/html; charset=utf-8", body); 8]);
        let whole = words.join(" ");
        let total = whole.chars().count();
        let first = get(&url, json!({}));
        assert!(!first.is_error, "{first:?}");
        let tail = first.text.lines().last().unwrap().to_string();
        assert!(tail.starts_with("[chars 0–"), "{tail}");
        assert!(
            tail.contains(&format!(" of {total}; more at offset ")),
            "{tail}"
        );
        // Put the parts together by following each "more at offset N".
        let mut read = String::new();
        let mut offset = 0usize;
        let mut calls = 0;
        loop {
            calls += 1;
            let out = get(&url, json!({"offset": offset, "max_chars": 20000}));
            assert!(!out.is_error, "{out:?}");
            let (part, last) = out.text.rsplit_once("\n\n[chars ").unwrap();
            read.push_str(part);
            assert_eq!(
                page_range(&out.text).unwrap(),
                format!("chars {}", last.split(';').next().unwrap())
            );
            match last.split("more at offset ").nth(1) {
                Some(n) => offset = n.trim_end_matches(']').parse().unwrap(),
                None => {
                    assert!(last.ends_with("the end of the page]"), "{last}");
                    break;
                }
            }
        }
        assert!(calls >= 4, "{calls}");
        assert_eq!(read.split_whitespace().collect::<Vec<_>>(), words);
        // A part stops at a word's end.
        assert!(page_range(&first.text).is_some());
        // Past the end is said, not returned empty.
        let past = get(&url, json!({"offset": total + 5}));
        assert!(
            past.is_error && past.text.contains("past the end"),
            "{past:?}"
        );
    }

    /// A short page comes whole, with no part line, as it always has; a
    /// page that is not HTML comes as it is.
    #[test]
    fn a_short_page_and_plain_text_come_whole() {
        let url = serve(vec![
            ("text/html", "<p>short &amp; sweet</p>".to_string()),
            (
                "application/json",
                "{\n  \"a\": \"<b>1</b>\"\n}".to_string(),
            ),
        ]);
        let out = get(&url, json!({}));
        assert_eq!(out.text, "short & sweet");
        assert_eq!(page_range(&out.text), None);
        let out = get(&url, json!({}));
        assert_eq!(out.text, "{\n  \"a\": \"<b>1</b>\"\n}");
    }

    /// The SSRF rules hold for the paged fetch: the loopback server is
    /// refused through the tool as it always was.
    #[test]
    fn the_tool_still_refuses_the_loopback() {
        let url = serve(vec![("text/html", "<p>private</p>".to_string())]);
        let dir = tempfile::TempDir::new().unwrap();
        let mut ctx = crate::tools::tests::ctx(crate::Role::Plan, dir.path());
        ctx.web = true;
        let out = web_fetch(&json!({"url": url, "offset": 10}), &ctx).unwrap();
        assert!(out.is_error && out.text.contains("blocked host"), "{out:?}");
    }

    /// What the row shows, the same words on both screens.
    #[test]
    fn the_row_words() {
        assert_eq!(Page::of(&json!({})).words(), Vec::<String>::new());
        assert_eq!(
            Page::of(&json!({"offset": 24000, "max_chars": 8000})).words(),
            vec!["from char 24000", "8000 chars"]
        );
        assert_eq!(Page::of(&json!({"max_chars": 999999})).max_chars, MAX_CHARS);
        assert_eq!(
            page_range("text\n\n[chars 24000–48000 of 95000; more at offset 48000]").as_deref(),
            Some("chars 24000–48000 of 95000")
        );
        assert_eq!(page_range("text [chars in the middle]"), None);
    }
}
