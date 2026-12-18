//! Images and PDFs in a conversation (0.70.0).
//!
//! A [`crate::llm::Message`]'s content is its text followed by its
//! [`Part`]s. Text stays in `content`, so everything that reads a message's
//! words reads them as before; an image or a PDF is a part. A session that
//! holds one is marked [`crate::schema::PARTS`], so an older Ryter refuses it
//! instead of saving it back without them.
//!
//! Where a part goes is decided per request, by [`for_wire`]:
//!
//! - the wire has to take it ([`Takes`]): Anthropic Messages takes images
//!   and PDFs, Chat Completions (OpenRouter included) takes images, and the
//!   Responses wire takes neither until #134's provider proof;
//! - the model has to see images ([`takes_images`]): the catalog says so, or
//!   it is a Claude 3 or later. A model the catalog says is text-only gets a
//!   plain line in the image's place. Ryter never picks another model.
//!
//! What a part costs is what the provider reports. Before it is sent, the
//! context gauge counts each image with [`image_tokens`], the larger of
//! Anthropic's and OpenAI's own formulas.

use std::path::{Path, PathBuf};

use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::llm::Message;

/// The largest image sent, in bytes: 5 MB once base64-encoded, the most
/// Anthropic takes for one image.
pub const IMAGE_MAX_BYTES: u64 = 5 * 1024 * 1024 * 3 / 4;
/// The most any one part may be, image or PDF: what a reader of bytes of
/// a kind it doesn't know yet stops at.
pub const LARGEST_BYTES: u64 = if PDF_MAX_BYTES > IMAGE_MAX_BYTES {
    PDF_MAX_BYTES
} else {
    IMAGE_MAX_BYTES
};
/// The widest or tallest image sent, in pixels (Anthropic's limit).
pub const IMAGE_MAX_SIDE: u32 = 8_000;
/// The largest PDF sent, in bytes. Anthropic takes a request of up to 32 MB
/// and 100 pages; a PDF this size leaves room for the rest of it.
pub const PDF_MAX_BYTES: u64 = 10 * 1024 * 1024;
/// The most pages a PDF is sent with: Anthropic refuses a request whose
/// PDFs come to more.
pub const PDF_MAX_PAGES: u32 = 100;
/// The most a request carries in images and PDFs, base64-encoded. Anthropic
/// refuses a request over 32 MB and OpenAI one over about 50 MB; this
/// leaves room for the text. Older parts past it are lines instead.
pub const REQUEST_PARTS_MAX_BYTES: u64 = 20 * 1024 * 1024;
/// About what a PDF page costs on Anthropic: its text, and the page as an
/// image (1,500 to 3,000 tokens a page, by Anthropic's account).
pub const PDF_PAGE_TOKENS: u64 = 3_000;

/// A whole 1×1 PNG, one grey pixel: for tests, and a screen's fake
/// clipboard.
pub const SAMPLE_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x3A, 0x7E, 0x9B,
    0x55, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x68, 0x00, 0x00, 0x00,
    0x82, 0x00, 0x81, 0x77, 0xCD, 0x72, 0xB6, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

/// One non-text part of a message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Part {
    /// A PNG, JPEG, GIF or WebP image.
    Image(Media),
    /// A PDF.
    Document(Media),
}

/// A file carried in a message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Media {
    /// What the user or the tool called it: a file name, `pasted image 1`.
    pub name: String,
    /// `image/png`, `image/jpeg`, `image/gif`, `image/webp`, `application/pdf`.
    pub media_type: String,
    /// The file's size.
    pub bytes: u64,
    /// The bytes, base64 (standard alphabet, padded). Always set for what
    /// Ryter makes; a part may instead name a file by [`Self::path`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    /// A file read when the part is sent, in place of [`Self::data`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// An image's width in pixels, when its header says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// An image's height in pixels, when its header says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// A PDF's page count, as counted from its page objects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<u32>,
}

/// What a part is, without its bytes: for an [`crate::AgentEvent::Media`]
/// and a screen's chip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaInfo {
    /// `image` or `document`.
    pub kind: String,
    /// Its name; empty for an MCP tool's image.
    pub name: String,
    /// Its media type.
    pub media_type: String,
    /// Its size.
    pub bytes: u64,
    /// An image's size in pixels, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// An image's size in pixels, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// A PDF's pages, when counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<u32>,
}

impl MediaInfo {
    /// How the conversation shows the part, in both screens:
    /// `[image: shot.png · 212 KB]`, `[pdf: spec.pdf · 1.2 MB]`, and
    /// `[image · 40 KB]` for an MCP tool's image, which has no name.
    pub fn tag(&self) -> String {
        let kind = if self.kind == "document" {
            "pdf"
        } else {
            "image"
        };
        let size = size_label(self.bytes);
        if self.name.is_empty() {
            format!("[{kind} · {size}]")
        } else {
            format!("[{kind}: {} · {size}]", self.name)
        }
    }
}

/// The parts of the message an [`crate::AgentEvent::Media`] tells of: the
/// result of tool call `id`, or with `id` none the newest user message
/// that has parts. Empty when compaction has dropped them.
pub fn parts_of<'a>(transcript: &'a [Message], id: Option<&str>) -> &'a [Part] {
    let found = match id {
        Some(id) => transcript
            .iter()
            .rev()
            .find(|m| m.role == "tool" && m.tool_call_id.as_deref() == Some(id)),
        None => transcript
            .iter()
            .rev()
            .find(|m| m.role == "user" && !m.parts.is_empty()),
    };
    found.map_or(&[], |m| m.parts.as_slice())
}

impl Part {
    /// What the part is, without its bytes.
    pub fn info(&self) -> MediaInfo {
        let m = self.media();
        MediaInfo {
            kind: self.kind().into(),
            name: m.name.clone(),
            media_type: m.media_type.clone(),
            bytes: m.bytes,
            width: m.width,
            height: m.height,
            pages: m.pages,
        }
    }

    /// The file inside.
    pub fn media(&self) -> &Media {
        match self {
            Self::Image(m) | Self::Document(m) => m,
        }
    }

    /// Whether this is an image.
    pub fn is_image(&self) -> bool {
        matches!(self, Self::Image(_))
    }

    /// About how many tokens the part costs a model to read.
    pub fn estimate_tokens(&self) -> u64 {
        match self {
            Self::Image(m) => image_tokens(m.width, m.height),
            Self::Document(m) => u64::from(m.pages.unwrap_or(1).max(1)) * PDF_PAGE_TOKENS,
        }
    }

    /// What is said in the part's place when it is not sent: `[image:
    /// shot.png, 120 KB — dropped by compaction]`.
    pub fn placeholder(&self, why: &str) -> String {
        format!("[{}: {} — {why}]", self.kind(), self.media().label())
    }

    /// `image` or `document`.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Image(_) => "image",
            Self::Document(_) => "document",
        }
    }
}

impl Media {
    /// `shot.png, 120 KB`, or `120 KB` for a part with no name.
    pub fn label(&self) -> String {
        if self.name.is_empty() {
            size_label(self.bytes)
        } else {
            format!("{}, {}", self.name, size_label(self.bytes))
        }
    }

    /// How long the part is once base64-encoded, as a request carries it.
    pub fn encoded_bytes(&self) -> u64 {
        self.data
            .as_ref()
            .map_or(self.bytes.div_ceil(3) * 4, |d| d.len() as u64)
    }

    /// The bytes as base64, read from [`Self::path`] when the part names a
    /// file instead of holding them.
    pub fn base64(&self) -> Result<String, String> {
        if let Some(data) = &self.data {
            return Ok(data.clone());
        }
        let Some(path) = &self.path else {
            return Err("it holds no data".into());
        };
        std::fs::read(path)
            .map(|bytes| base64::engine::general_purpose::STANDARD.encode(bytes))
            .map_err(|e| format!("{} can't be read: {e}", path.display()))
    }

    /// The part as a `data:` URL, for an `<img>` or Chat Completions'
    /// `image_url`.
    pub fn data_url(&self) -> Result<String, String> {
        Ok(format!(
            "data:{};base64,{}",
            self.media_type,
            self.base64()?
        ))
    }
}

/// `120 KB`, or `4.2 MB` from a megabyte up. Never `0 KB`.
pub fn size_label(bytes: u64) -> String {
    const MB: u64 = 1024 * 1024;
    if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else {
        format!("{} KB", bytes.div_ceil(1024).max(1))
    }
}

/// What a file's first bytes say it is, when it is a kind Ryter sends.
pub fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"%PDF-") {
        Some("application/pdf")
    } else {
        None
    }
}

/// An image's width and height from its header. `None` for a header this
/// does not know or a file cut short.
pub fn dimensions(media_type: &str, b: &[u8]) -> Option<(u32, u32)> {
    let be16 = |i: usize| Some(u32::from(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?])));
    let le16 = |i: usize| Some(u32::from(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?])));
    let be32 = |i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?));
    let le24 = |i: usize| {
        let s = b.get(i..i + 3)?;
        Some(u32::from(s[0]) | u32::from(s[1]) << 8 | u32::from(s[2]) << 16)
    };
    match media_type {
        "image/png" => (b.get(12..16)? == b"IHDR")
            .then_some(())
            .and_then(|()| Some((be32(16)?, be32(20)?))),
        "image/gif" => Some((le16(6)?, le16(8)?)),
        "image/jpeg" => {
            let mut i = 2;
            while i + 9 < b.len() {
                if b[i] != 0xFF {
                    i += 1;
                    continue;
                }
                let marker = b[i + 1];
                // Fill bytes, and markers that stand alone.
                if marker == 0xFF || marker == 0x01 || (0xD0..=0xD9).contains(&marker) {
                    i += if marker == 0xFF { 1 } else { 2 };
                    continue;
                }
                let is_frame =
                    (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
                if is_frame {
                    return Some((be16(i + 7)?, be16(i + 5)?));
                }
                i += 2 + usize::try_from(be16(i + 2)?).ok()?;
            }
            None
        }
        "image/webp" => match b.get(12..16)? {
            b"VP8 " => Some((le16(26)? & 0x3FFF, le16(28)? & 0x3FFF)),
            b"VP8L" => {
                let bits = u32::from_le_bytes(b.get(21..25)?.try_into().ok()?);
                Some(((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1))
            }
            b"VP8X" => Some((le24(24)? + 1, le24(27)? + 1)),
            _ => None,
        },
        _ => None,
    }
}

/// A PDF's pages, counted from its `/Type /Page` objects (not `/Pages`).
/// An estimate: a compressed object stream hides them, and then it is 1.
pub fn pdf_pages(b: &[u8]) -> u32 {
    let mut n = 0u32;
    let mut i = 0;
    while let Some(at) = find(&b[i..], b"/Type") {
        let mut j = i + at + 5;
        while b.get(j).is_some_and(|c| c.is_ascii_whitespace()) {
            j += 1;
        }
        if b.get(j..j + 5) == Some(b"/Page") && b.get(j + 5) != Some(&b's') {
            n += 1;
        }
        i = j;
    }
    n.max(1)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// About what an image costs, in tokens: the larger of Anthropic's count
/// (width × height / 750, after it scales the long side to 1,568 pixels)
/// and OpenAI's high-detail tiles (85 plus 170 for each 512-pixel tile,
/// after it fits the image in 2,048 and its short side in 768). An image
/// whose size is unknown counts as Anthropic's largest, 1,600.
pub fn image_tokens(width: Option<u32>, height: Option<u32>) -> u64 {
    match (width, height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => {
            anthropic_image_tokens(w, h).max(openai_image_tokens(w, h))
        }
        _ => 1_600,
    }
}

/// Anthropic's estimate: an image over 1,568 pixels on its long side is
/// scaled down first, and then costs width × height / 750 tokens, at most
/// about 1,600.
pub fn anthropic_image_tokens(w: u32, h: u32) -> u64 {
    let (w, h) = (f64::from(w), f64::from(h));
    let scale = (1568.0 / w.max(h)).min(1.0);
    let tokens = (w * scale) * (h * scale) / 750.0;
    (tokens.ceil() as u64).min(1_600)
}

/// OpenAI's high-detail count: fit in 2,048 × 2,048, then scale the short
/// side to 768, and count 170 for each 512-pixel tile, plus 85.
pub fn openai_image_tokens(w: u32, h: u32) -> u64 {
    let (mut w, mut h) = (f64::from(w), f64::from(h));
    let fit = (2048.0 / w.max(h)).min(1.0);
    w *= fit;
    h *= fit;
    let short = (768.0 / w.min(h)).min(1.0);
    w *= short;
    h *= short;
    let tiles = (w / 512.0).ceil() * (h / 512.0).ceil();
    85 + 170 * tiles as u64
}

/// A file's bytes as a part, or why they can't be one: a kind Ryter does
/// not send, or over a limit, said with the size.
pub fn from_bytes(name: &str, bytes: &[u8]) -> Result<Part, String> {
    let Some(media_type) = sniff(bytes) else {
        return Err(format!("{name} is not a PNG, JPEG, GIF, WebP or PDF file"));
    };
    let size = bytes.len() as u64;
    // The limits first: nothing over them is encoded.
    if media_type == "application/pdf" {
        if size > PDF_MAX_BYTES {
            return Err(too_big(name, size, true));
        }
        let pages = pdf_pages(bytes);
        if pages > PDF_MAX_PAGES {
            return Err(format!(
                "{name} has {pages} pages; a PDF is sent up to {PDF_MAX_PAGES} pages"
            ));
        }
        return Ok(Part::Document(Media {
            name: name.into(),
            media_type: media_type.into(),
            bytes: size,
            data: Some(base64::engine::general_purpose::STANDARD.encode(bytes)),
            path: None,
            width: None,
            height: None,
            pages: Some(pages),
        }));
    }
    if size > IMAGE_MAX_BYTES {
        return Err(too_big(name, size, false));
    }
    let (width, height) = dimensions(media_type, bytes).unzip();
    if let (Some(w), Some(h)) = (width, height) {
        if w > IMAGE_MAX_SIDE || h > IMAGE_MAX_SIDE {
            return Err(format!(
                "{name} is {w}×{h} pixels; an image is sent up to {IMAGE_MAX_SIDE} on a side"
            ));
        }
    }
    Ok(Part::Image(Media {
        name: name.into(),
        media_type: media_type.into(),
        bytes: size,
        data: Some(base64::engine::general_purpose::STANDARD.encode(bytes)),
        path: None,
        width,
        height,
        pages: None,
    }))
}

/// Why `name`, of `size` bytes, is not sent: over the PDF's limit or the
/// image's. Every reader says it in these words.
pub fn too_big(name: &str, size: u64, pdf: bool) -> String {
    if pdf {
        format!(
            "{name} is {}; a PDF is sent up to {}",
            size_label(size),
            size_label(PDF_MAX_BYTES)
        )
    } else {
        format!(
            "{name} is {}; an image is sent up to {} (5 MB once encoded, the most Anthropic takes). \
             Make it smaller first",
            size_label(size),
            size_label(IMAGE_MAX_BYTES)
        )
    }
}

/// A file as a part, named by its file name. See [`from_bytes`].
pub fn from_path(path: &Path) -> Result<Part, String> {
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // A device or pipe reports no length and is never read: `/dev/zero`
    // would fill memory, a FIFO would block for good.
    if !meta.is_file() {
        return Err(format!("{name} is not a file; attach an image or a PDF"));
    }
    // Refuse a file that is far too big before reading it whole.
    if meta.len() > PDF_MAX_BYTES.max(IMAGE_MAX_BYTES) {
        let mut head = [0u8; 16];
        let n = std::fs::File::open(path)
            .and_then(|mut f| std::io::Read::read(&mut f, &mut head))
            .unwrap_or(0);
        let what = if sniff(&head[..n]) == Some("application/pdf") {
            format!("a PDF is sent up to {}", size_label(PDF_MAX_BYTES))
        } else {
            format!("an image is sent up to {}", size_label(IMAGE_MAX_BYTES))
        };
        return Err(format!("{name} is {}; {what}", size_label(meta.len())));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    from_bytes(&name, &bytes)
}

/// The image a tool returned (an MCP `image` block), base64 as it came.
///
/// One over the limit is refused by its decoded length, reckoned from the
/// base64's before anything is decoded: a server's huge block is never
/// held twice over.
pub fn from_base64(name: &str, media_type: &str, data: &str) -> Result<Part, String> {
    let data = data.trim();
    let pdf = media_type.eq_ignore_ascii_case("application/pdf");
    let cap = if pdf { PDF_MAX_BYTES } else { IMAGE_MAX_BYTES };
    let decoded = base64_decoded_len(data);
    if decoded > cap {
        let shown = if name.is_empty() { "the image" } else { name };
        return Err(too_big(shown, decoded, pdf));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|e| format!("the image's data is not base64: {e}"))?;
    match from_bytes(name, &bytes) {
        Ok(part) => Ok(part),
        // A kind sniffing doesn't know but the server named: say so.
        Err(_) if sniff(&bytes).is_none() => Err(format!(
            "an image of type {media_type}, which isn't sent ({})",
            size_label(bytes.len() as u64)
        )),
        Err(e) => Err(e),
    }
}

/// How many bytes standard base64 `data` decodes to: three for every
/// four characters, less its padding.
fn base64_decoded_len(data: &str) -> u64 {
    let len = data.len() as u64;
    let pad = data.bytes().rev().take_while(|b| *b == b'=').count().min(2) as u64;
    (len / 4 * 3 + (len % 4).saturating_sub(1)).saturating_sub(pad)
}

/// What a wire carries besides text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Takes {
    /// Image parts (Anthropic Messages, Chat Completions).
    pub images: bool,
    /// PDF document parts (Anthropic Messages).
    pub documents: bool,
    /// Why images are not taken, when they are not: said to the user.
    pub images_off: Option<&'static str>,
}

impl Takes {
    /// Text only.
    pub const TEXT: Self = Self {
        images: false,
        documents: false,
        images_off: None,
    };
    /// Anthropic Messages: images and PDFs.
    pub const MESSAGES: Self = Self {
        images: true,
        documents: true,
        images_off: None,
    };
    /// Chat Completions: images. A PDF is a note.
    pub const CHAT: Self = Self {
        images: true,
        documents: false,
        images_off: None,
    };
    /// Responses: off until #134's provider proof.
    pub const RESPONSES: Self = Self {
        images: false,
        documents: false,
        images_off: Some("Ryter sends no images on the Responses wire yet"),
    };
}

/// Whether `model` on `connection` sees images: what its connection's model
/// list said (OpenRouter's `input_modalities`), then the models.dev catalog,
/// then every Claude from 3 on. `None` when nothing says: the part is sent,
/// and a provider that refuses it says so.
pub fn takes_images(home: &Path, connection: &str, model: &str) -> Option<bool> {
    if let Some(said) = crate::llm::model_cache::load(home, connection)
        .and_then(|(models, _)| models.into_iter().find(|m| m.id == model))
        .and_then(|m| m.images)
    {
        return Some(said);
    }
    if let Some(said) = crate::prices::load(home).and_then(|c| c.takes_images(model)) {
        return Some(said);
    }
    known_images(model)
}

/// What an id alone says: every Claude from 3 on takes images, and one
/// before it does not.
pub fn known_images(model: &str) -> Option<bool> {
    crate::llm::claude_version(&model.to_ascii_lowercase()).map(|(major, _)| major >= 3)
}

/// The line a user's message with images gets when they can't go, instead
/// of being sent: `glm-4 doesn't take images; choose a model that does in
/// /models`. `None` when every part can go.
pub fn refusal(model: &str, parts: &[Part], takes: Takes, vision: Option<bool>) -> Option<String> {
    let short = model.rsplit('/').next().unwrap_or(model);
    let total: u64 = parts.iter().map(|p| p.media().encoded_bytes()).sum();
    if total > REQUEST_PARTS_MAX_BYTES {
        return Some(format!(
            "these images and PDFs come to {} once encoded, and one request carries up to {}; \
             send fewer at a time",
            size_label(total),
            size_label(REQUEST_PARTS_MAX_BYTES)
        ));
    }
    if parts.iter().any(Part::is_image) {
        if let Some(why) = takes.images_off {
            return Some(format!(
                "{short} doesn't take images here: {why}; choose a model that does in /models"
            ));
        }
        if vision == Some(false) || !takes.images {
            return Some(format!(
                "{short} doesn't take images; choose a model that does in /models"
            ));
        }
    }
    if !takes.documents {
        if let Some(pdf) = parts.iter().find(|p| !p.is_image()) {
            return Some(format!(
                "{short} doesn't take PDFs on this connection, and Ryter has no PDF text reader: \
                 {} wasn't sent. Choose an Anthropic connection in /models, or send the text",
                pdf.media().name
            ));
        }
    }
    None
}

/// The note a part sent to a model that can't take it gets, in its place:
/// `[image omitted: shot.png, 120 KB]`.
pub fn not_taken(part: &Part) -> String {
    match part {
        Part::Image(m) => format!("[image omitted: {}]", m.label()),
        Part::Document(m) => format!(
            "[document omitted: {} — this connection takes no PDF, and Ryter has no PDF text \
             reader; `pdftotext` prints its text, where it is installed]",
            m.label()
        ),
    }
}

/// The conversation as `model` is sent it: each part a file names is read
/// in, and a part the wire or the model can't take is a line in its place.
/// The parts sent come to at most [`REQUEST_PARTS_MAX_BYTES`] encoded: the
/// newest go, and older ones past that are lines, so a session that has
/// gathered many screenshots is not refused by the provider for its size.
pub fn for_wire(messages: &[Message], takes: Takes, vision: Option<bool>) -> Vec<Message> {
    if messages.iter().all(|m| m.parts.is_empty()) {
        return messages.to_vec();
    }
    let goes = |part: &Part| match part {
        Part::Image(_) => takes.images && vision != Some(false),
        Part::Document(_) => takes.documents,
    };
    // Newest first: which parts fit in the request's budget.
    let mut fits: Vec<Vec<bool>> = messages
        .iter()
        .map(|m| vec![false; m.parts.len()])
        .collect();
    let mut spent = 0u64;
    for (i, m) in messages.iter().enumerate().rev() {
        for (j, part) in m.parts.iter().enumerate().rev() {
            if !goes(part) {
                continue;
            }
            let size = part.media().encoded_bytes();
            if spent + size <= REQUEST_PARTS_MAX_BYTES {
                spent += size;
                fits[i][j] = true;
            }
        }
    }
    let over = format!(
        "left out: a request carries up to {} of images and PDFs, and newer ones fill it",
        size_label(REQUEST_PARTS_MAX_BYTES)
    );
    messages
        .iter()
        .zip(&fits)
        .map(|(m, fits)| {
            if m.parts.is_empty() {
                return m.clone();
            }
            let mut out = m.clone();
            out.parts.clear();
            let mut notes = Vec::new();
            for (part, &fits) in m.parts.iter().zip(fits) {
                if !goes(part) {
                    notes.push(not_taken(part));
                    continue;
                }
                if !fits {
                    notes.push(part.placeholder(&over));
                    continue;
                }
                match part.media().base64() {
                    Ok(data) => {
                        let mut part = part.clone();
                        match &mut part {
                            Part::Image(media) | Part::Document(media) => {
                                media.data = Some(data);
                                media.path = None;
                            }
                        }
                        out.parts.push(part);
                    }
                    Err(why) => notes.push(part.placeholder(&why)),
                }
            }
            append_lines(&mut out.content, &notes);
            out
        })
        .collect()
}

/// `m` with its parts said as lines instead: what compaction leaves of an
/// older image. Returns whether there were any.
pub fn drop_parts(m: &mut Message, why: &str) -> bool {
    if m.parts.is_empty() {
        return false;
    }
    let notes: Vec<String> = m.parts.iter().map(|p| p.placeholder(why)).collect();
    m.parts.clear();
    append_lines(&mut m.content, &notes);
    true
}

fn append_lines(content: &mut String, lines: &[String]) {
    for line in lines {
        if !content.is_empty() {
            content.push('\n');
        }
        content.push_str(line);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const PNG_1X1: &[u8] = SAMPLE_PNG;

    /// A PNG header claiming `w`×`h`: enough for sniffing and sizing.
    pub(crate) fn png_header(w: u32, h: u32) -> Vec<u8> {
        let mut b = PNG_1X1[..16].to_vec();
        b.extend(w.to_be_bytes());
        b.extend(h.to_be_bytes());
        b.extend(&PNG_1X1[24..]);
        b
    }

    /// A device or pipe is refused before it is read: `/dev/zero` would
    /// never end, a FIFO would block.
    #[cfg(unix)]
    #[test]
    fn a_device_is_not_read() {
        let why = from_path(Path::new("/dev/zero")).unwrap_err();
        assert_eq!(why, "zero is not a file; attach an image or a PDF");
        let dir = tempfile::tempdir().unwrap();
        let err = from_path(dir.path()).unwrap_err();
        assert!(
            err.ends_with("is not a file; attach an image or a PDF"),
            "{err}"
        );
    }

    /// Both screens show a part by the same words.
    #[test]
    fn a_part_is_tagged_by_kind_name_and_size() {
        let shot = from_bytes("shot.png", PNG_1X1).unwrap();
        assert_eq!(shot.info().tag(), "[image: shot.png · 1 KB]");
        let mut info = shot.info();
        info.name.clear();
        assert_eq!(info.tag(), "[image · 1 KB]");
        info.kind = "document".into();
        info.name = "spec.pdf".into();
        info.bytes = 3 * 1024 * 1024;
        assert_eq!(info.tag(), "[pdf: spec.pdf · 3.0 MB]");
    }

    #[test]
    fn each_kind_is_known_by_its_first_bytes_and_sized_by_its_header() {
        assert_eq!(sniff(PNG_1X1), Some("image/png"));
        assert_eq!(
            dimensions("image/png", &png_header(800, 600)),
            Some((800, 600))
        );
        let gif = b"GIF89a\x40\x01\xF0\x00rest";
        assert_eq!(sniff(gif), Some("image/gif"));
        assert_eq!(dimensions("image/gif", gif), Some((320, 240)));
        // SOI, an APP0 of 16 bytes, then SOF0 of 480×640 (height first).
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        jpeg.extend([0u8; 14]);
        jpeg.extend([0xFF, 0xC0, 0x00, 0x11, 0x08, 0x01, 0xE0, 0x02, 0x80, 0x03]);
        jpeg.extend([0u8; 12]);
        assert_eq!(sniff(&jpeg), Some("image/jpeg"));
        assert_eq!(dimensions("image/jpeg", &jpeg), Some((640, 480)));
        let mut webp = b"RIFF\0\0\0\0WEBPVP8X".to_vec();
        webp.extend([0u8; 8]);
        webp.extend([0x1F, 0x03, 0x00, 0xDF, 0x01, 0x00]);
        assert_eq!(sniff(&webp), Some("image/webp"));
        assert_eq!(dimensions("image/webp", &webp), Some((800, 480)));
        assert_eq!(sniff(b"%PDF-1.7\n"), Some("application/pdf"));
        assert_eq!(sniff(b"hello"), None);
    }

    #[test]
    fn a_pdf_counts_its_pages_not_its_page_tree() {
        let pdf = b"%PDF-1.4\n1 0 obj << /Type /Pages /Count 2 >>\n2 0 obj << /Type /Page >>\n3 0 obj <</Type/Page>>";
        assert_eq!(pdf_pages(pdf), 2);
        assert_eq!(pdf_pages(b"%PDF-1.4\n"), 1);
    }

    #[test]
    fn image_tokens_follow_both_providers_formulas() {
        // 1000×1000: Anthropic 1,334; OpenAI fits 768×768, 4 tiles, 765.
        assert_eq!(anthropic_image_tokens(1000, 1000), 1334);
        assert_eq!(openai_image_tokens(1000, 1000), 765);
        assert_eq!(image_tokens(Some(1000), Some(1000)), 1334);
        // A large screenshot is scaled: Anthropic tops out near 1,600.
        assert_eq!(anthropic_image_tokens(3840, 2160), 1_600);
        // 4 × 3 tiles at 2048×1536 → 1536×... short side 768: 1024×768.
        assert_eq!(openai_image_tokens(2048, 1536), 85 + 170 * 4);
        assert_eq!(image_tokens(None, None), 1_600);
    }

    #[test]
    fn too_big_is_refused_with_its_size() {
        let mut big = png_header(100, 100);
        big.resize(IMAGE_MAX_BYTES as usize + 1, 0);
        let why = from_bytes("big.png", &big).unwrap_err();
        assert!(why.contains("big.png is 3.8 MB"), "{why}");
        let wide = png_header(9000, 10);
        let why = from_bytes("wide.png", &wide).unwrap_err();
        assert!(why.contains("9000×10"), "{why}");
        assert!(from_bytes("notes.txt", b"hello").is_err());
        // A PDF over its own limit too, before its pages are counted.
        let mut pdf = b"%PDF-1.4\n".to_vec();
        pdf.resize(PDF_MAX_BYTES as usize + 1, b' ');
        let why = from_bytes("big.pdf", &pdf).unwrap_err();
        assert!(why.contains("a PDF is sent up to"), "{why}");
    }

    /// A tool's base64 image over the limit is refused by the length it
    /// would decode to, before it is decoded: a block that isn't even
    /// base64 is still refused by its size (#243's review).
    #[test]
    fn a_tools_image_over_the_limit_is_refused_before_decoding() {
        use base64::Engine;
        let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        for n in [0usize, 1, 2, 3, 4, 5, 100, 101, 102] {
            let enc = b64(&vec![7u8; n]);
            assert_eq!(base64_decoded_len(&enc), n as u64, "{n}");
            let bare = enc.trim_end_matches('=');
            assert_eq!(base64_decoded_len(bare), n as u64, "{n} unpadded");
        }
        let mut at_cap = png_header(100, 100);
        at_cap.resize(IMAGE_MAX_BYTES as usize, 0);
        assert!(from_base64("", "image/png", &b64(&at_cap)).is_ok());
        at_cap.push(0);
        let why = from_base64("", "image/png", &b64(&at_cap)).unwrap_err();
        assert!(why.contains("the image is 3.8 MB"), "{why}");
        // Not base64 at all, and over: refused by its size, not decoded.
        let junk = "!".repeat((IMAGE_MAX_BYTES as usize + 1) * 4 / 3 + 4);
        let why = from_base64("", "image/png", &junk).unwrap_err();
        assert!(why.contains("an image is sent up to"), "{why}");
        // A PDF the server names as one has the PDF's limit.
        let mut pdf = b"%PDF-1.4\n".to_vec();
        pdf.resize(IMAGE_MAX_BYTES as usize + 1, b' ');
        assert!(from_base64("", "application/pdf", &b64(&pdf)).is_ok());
    }

    #[test]
    fn a_part_round_trips_and_says_itself_in_a_line() {
        let part = from_bytes("shot.png", PNG_1X1).unwrap();
        let Part::Image(m) = &part else { panic!() };
        assert_eq!((m.width, m.height, m.bytes), (Some(1), Some(1), 67));
        let json = serde_json::to_value(&part).unwrap();
        assert_eq!(json["type"], "image");
        assert_eq!(json["media_type"], "image/png");
        let back: Part = serde_json::from_value(json).unwrap();
        assert_eq!(back, part);
        assert_eq!(
            part.placeholder("dropped by compaction"),
            "[image: shot.png, 1 KB — dropped by compaction]"
        );
        assert!(
            m.data_url()
                .unwrap()
                .starts_with("data:image/png;base64,iVBOR")
        );
    }

    fn with_image() -> Message {
        Message {
            parts: vec![from_bytes("shot.png", PNG_1X1).unwrap()],
            ..Message::plain("user", "what is wrong?")
        }
    }

    #[test]
    fn a_text_model_gets_a_line_where_the_image_was() {
        let sent = for_wire(&[with_image()], Takes::CHAT, Some(false));
        assert!(sent[0].parts.is_empty());
        assert_eq!(
            sent[0].content,
            "what is wrong?\n[image omitted: shot.png, 1 KB]"
        );
        let sent = for_wire(&[with_image()], Takes::CHAT, None);
        assert_eq!(sent[0].parts.len(), 1, "unknown is sent");
        let sent = for_wire(&[with_image()], Takes::RESPONSES, Some(true));
        assert!(sent[0].parts.is_empty(), "Responses is gated");
    }

    #[test]
    fn a_part_naming_a_file_is_read_when_sent() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.png");
        std::fs::write(&file, PNG_1X1).unwrap();
        let mut m = with_image();
        if let Part::Image(media) = &mut m.parts[0] {
            media.data = None;
            media.path = Some(file.clone());
        }
        let sent = for_wire(std::slice::from_ref(&m), Takes::MESSAGES, Some(true));
        assert!(sent[0].parts[0].media().data.is_some());
        std::fs::remove_file(&file).unwrap();
        let sent = for_wire(&[m], Takes::MESSAGES, Some(true));
        assert!(sent[0].parts.is_empty());
        assert!(
            sent[0].content.contains("[image: shot.png, 1 KB —"),
            "{}",
            sent[0].content
        );
    }

    #[test]
    fn the_refusal_is_plain_and_never_names_another_model() {
        let parts = [from_bytes("shot.png", PNG_1X1).unwrap()];
        assert_eq!(
            refusal("z-ai/glm-4", &parts, Takes::CHAT, Some(false)).as_deref(),
            Some("glm-4 doesn't take images; choose a model that does in /models")
        );
        assert_eq!(
            refusal("claude-opus-5-5", &parts, Takes::MESSAGES, Some(true)),
            None
        );
        assert_eq!(refusal("x", &parts, Takes::CHAT, None), None);
        let why = refusal("gpt-5", &parts, Takes::RESPONSES, Some(true)).unwrap();
        assert!(why.starts_with("gpt-5 doesn't take images here: "), "{why}");
        let pdf = [from_bytes("a.pdf", b"%PDF-1.4\n").unwrap()];
        assert!(
            refusal("x", &pdf, Takes::CHAT, None)
                .unwrap()
                .contains("a.pdf wasn't sent")
        );
        assert_eq!(
            refusal("claude-opus-5-5", &pdf, Takes::MESSAGES, None),
            None
        );
    }

    /// An image of `encoded` bytes once base64-encoded.
    fn big_image(name: &str, encoded: usize) -> Part {
        Part::Image(Media {
            name: name.into(),
            media_type: "image/png".into(),
            bytes: (encoded / 4 * 3) as u64,
            data: Some("A".repeat(encoded)),
            path: None,
            width: Some(2000),
            height: Some(1000),
            pages: None,
        })
    }

    /// One 5 MB screenshot a turn: the request never passes its budget.
    /// The newest images go, and older ones are lines saying why.
    #[test]
    fn a_request_carries_its_newest_parts_up_to_the_budget() {
        let five = 5 * 1024 * 1024;
        let turns: Vec<Message> = (1..=8)
            .map(|n| Message {
                parts: vec![big_image(&format!("shot{n}.png"), five)],
                ..Message::plain("user", format!("turn {n}"))
            })
            .collect();
        let sent = for_wire(&turns, Takes::MESSAGES, Some(true));
        let carried: u64 = sent
            .iter()
            .flat_map(|m| &m.parts)
            .map(|p| p.media().encoded_bytes())
            .sum();
        assert!(carried <= REQUEST_PARTS_MAX_BYTES, "{carried}");
        let kept = (REQUEST_PARTS_MAX_BYTES / five as u64) as usize;
        for (n, m) in sent.iter().enumerate() {
            if n >= turns.len() - kept {
                assert_eq!(m.parts.len(), 1, "turn {}", n + 1);
            } else {
                assert!(m.parts.is_empty(), "turn {}", n + 1);
                assert!(
                    m.content
                        .contains("left out: a request carries up to 20.0 MB"),
                    "{}",
                    m.content
                );
            }
        }
        // Many images in one message (read_file with paths): its last ones go.
        let one = Message {
            parts: (1..=16)
                .map(|n| big_image(&format!("{n}.png"), five))
                .collect(),
            ..Message::plain("tool", "sixteen")
        };
        let sent = for_wire(&[one], Takes::MESSAGES, Some(true));
        assert_eq!(sent[0].parts.len(), kept);
        assert_eq!(sent[0].parts[kept - 1].media().name, "16.png");
    }

    /// The user's own attachments over the budget are refused before
    /// anything is sent, with their size.
    #[test]
    fn attachments_over_the_request_budget_are_refused() {
        let parts: Vec<Part> = (1..=5)
            .map(|n| big_image(&format!("{n}.png"), 5 * 1024 * 1024))
            .collect();
        let why = refusal("claude-opus-5-5", &parts, Takes::MESSAGES, Some(true)).unwrap();
        assert!(why.contains("come to 25.0 MB once encoded"), "{why}");
        assert!(why.contains("up to 20.0 MB"), "{why}");
        assert_eq!(
            refusal("claude-opus-5-5", &parts[..3], Takes::MESSAGES, Some(true)),
            None
        );
    }

    /// A PDF past Anthropic's page limit is refused with its page count.
    #[test]
    fn a_pdf_over_the_page_limit_is_refused() {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        for _ in 0..=PDF_MAX_PAGES {
            pdf.extend_from_slice(b"<< /Type /Page >>\n");
        }
        let why = from_bytes("spec.pdf", &pdf).unwrap_err();
        assert_eq!(why, "spec.pdf has 101 pages; a PDF is sent up to 100 pages");
        let ok = &pdf[..pdf.len() - b"<< /Type /Page >>\n".len()];
        assert!(from_bytes("spec.pdf", ok).is_ok());
    }

    #[test]
    fn claude_from_three_on_takes_images() {
        assert_eq!(known_images("claude-opus-5-5"), Some(true));
        assert_eq!(known_images("anthropic/claude-3-haiku"), Some(true));
        assert_eq!(known_images("claude-2.1"), Some(false));
        assert_eq!(known_images("glm-4.6"), None);
    }
}
