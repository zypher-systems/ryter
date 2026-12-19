//! Bounded capture for pipes and line-oriented readers.

use std::collections::VecDeque;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;

use super::{OutputPiece, WholeOutput};

/// The most a capture spills to disk ([`Capture::spilling`]). An output
/// past it is not saved at all: the model is told to narrow the command,
/// never pointed at a file that is not the whole of it.
pub(super) const SPILL_BYTES: u64 = 256 << 20;

/// Where the bytes a capture drops from memory go.
enum Spill {
    /// Nowhere: they are gone.
    Off,
    /// To a file in this folder, made when the first byte is dropped.
    To(PathBuf),
    /// To this file, which holds this many.
    Open(Arc<std::fs::File>, u64),
    /// Some were lost: the file could not be made or written, or was full.
    Lost,
}

/// What a capture can say of the whole of what it read.
pub(super) enum Whole {
    /// Nothing was dropped: the text is all of it.
    Kept,
    /// Every byte, the dropped ones from their file.
    Spilled(WholeOutput),
    /// Some bytes are gone.
    Lost,
}

pub(super) struct Capture {
    head: Vec<u8>,
    tail: VecDeque<u8>,
    half: usize,
    pub total: usize,
    spill: Spill,
    spill_max: u64,
}

impl Capture {
    pub fn new(cap: usize) -> Self {
        Self {
            head: Vec::new(),
            tail: VecDeque::new(),
            half: cap / 2,
            total: 0,
            spill: Spill::Off,
            spill_max: SPILL_BYTES,
        }
    }

    /// A capture that keeps every byte: what it drops from memory goes to
    /// an unnamed file in `dir` ([`super::open_spill`]), up to
    /// [`SPILL_BYTES`].
    pub fn spilling(cap: usize, dir: PathBuf) -> Self {
        Self {
            spill: Spill::To(dir),
            ..Self::new(cap)
        }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.total = self.total.saturating_add(bytes.len());
        let n = self.half.saturating_sub(self.head.len()).min(bytes.len());
        self.head.extend_from_slice(&bytes[..n]);
        let rest = &bytes[n..];
        if rest.len() >= self.half {
            let (a, b) = self.tail.as_slices();
            spill(&mut self.spill, self.spill_max, a);
            spill(&mut self.spill, self.spill_max, b);
            spill(
                &mut self.spill,
                self.spill_max,
                &rest[..rest.len() - self.half],
            );
            self.tail.clear();
            self.tail.extend(&rest[rest.len() - self.half..]);
        } else {
            let drop = (self.tail.len() + rest.len()).saturating_sub(self.half);
            let (a, b) = self.tail.as_slices();
            let from_a = drop.min(a.len());
            spill(&mut self.spill, self.spill_max, &a[..from_a]);
            spill(&mut self.spill, self.spill_max, &b[..drop - from_a]);
            self.tail.drain(..drop);
            self.tail.extend(rest);
        }
    }

    /// The text as [`Capture::render`] gives it, and what can be said of
    /// the whole, at the same moment.
    pub fn snapshot(&self) -> (String, Whole) {
        let dropped = self.total.saturating_sub(self.head.len() + self.tail.len());
        let whole = match &self.spill {
            _ if dropped == 0 => Whole::Kept,
            Spill::Open(file, n) if *n == dropped as u64 => Whole::Spilled(WholeOutput(vec![
                OutputPiece::Bytes(self.head.clone()),
                OutputPiece::Spilled(file.clone(), *n),
                OutputPiece::Bytes(self.tail.iter().copied().collect()),
            ])),
            _ => Whole::Lost,
        };
        (self.render(), whole)
    }

    /// Stop spilling: let go of the spill file, so a reader that goes on
    /// (a pipe a detached process holds open) neither writes to it nor
    /// keeps it, and its disk, past the output that was taken. What was
    /// taken holds the file as long as it needs it. Bytes dropped from
    /// memory after this are gone, as for a capture that never spilled.
    pub fn stop_spilling(&mut self) {
        if !matches!(self.spill, Spill::Off) {
            self.spill = Spill::Lost;
        }
    }

    pub fn recent(&self, n: usize) -> Vec<u8> {
        self.head
            .iter()
            .chain(self.tail.iter())
            .rev()
            .take(n)
            .copied()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect()
    }

    pub fn render(&self) -> String {
        let dropped = self.total.saturating_sub(self.head.len() + self.tail.len());
        let mut bytes = self.head.clone();
        if dropped > 0 {
            bytes.extend_from_slice(
                format!("\n… {dropped} bytes elided while reading output …\n").as_bytes(),
            );
        }
        bytes.extend(self.tail.iter());
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// Put `bytes`, dropped from memory, in the spill file, made at the first.
fn spill(to: &mut Spill, max: u64, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    if let Spill::To(dir) = to {
        *to = match super::open_spill(dir) {
            Ok(file) => Spill::Open(Arc::new(file), 0),
            Err(_) => Spill::Lost,
        };
    }
    if let Spill::Open(file, n) = to {
        let after = *n + bytes.len() as u64;
        if after <= max && (&**file).write_all(bytes).is_ok() {
            *n = after;
        } else {
            // A file that is not the whole is no use; let it go.
            *to = Spill::Lost;
        }
    }
}

pub(super) struct Line {
    pub bytes: Vec<u8>,
    pub truncated: bool,
}

impl Line {
    pub fn text(mut self) -> io::Result<String> {
        if self.truncated {
            // A retained prefix may end in the middle of a valid UTF-8 code point.
            if let Err(e) = std::str::from_utf8(&self.bytes) {
                if e.error_len().is_none() {
                    self.bytes.truncate(e.valid_up_to());
                }
            }
        }
        String::from_utf8(self.bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
}

/// Read a logical line with bounded storage, draining its unretained suffix.
/// `cap == 0` skips a line without allocating its contents.
pub(super) fn line(
    reader: &mut impl BufRead,
    cap: usize,
    cancel: &crate::Cancel,
) -> io::Result<Option<Line>> {
    let mut bytes = Vec::new();
    let mut seen = 0usize;
    loop {
        if cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            return Ok((seen > 0).then_some(Line {
                truncated: seen > bytes.len(),
                bytes,
            }));
        }
        let newline = chunk.iter().position(|b| *b == b'\n');
        let n = newline.unwrap_or(chunk.len());
        let keep = n.min(cap.saturating_sub(bytes.len()));
        bytes.extend_from_slice(&chunk[..keep]);
        seen = seen.saturating_add(n);
        reader.consume(n + usize::from(newline.is_some()));
        if newline.is_some() {
            let truncated = seen > bytes.len();
            if !truncated && bytes.last() == Some(&b'\r') {
                bytes.pop();
            }
            return Ok(Some(Line { bytes, truncated }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Read};

    #[test]
    fn capture_keeps_both_ends_with_constant_storage() {
        let mut capture = Capture::new(1024);
        capture.push(b"first marker\n");
        for _ in 0..1000 {
            capture.push(&[b'x'; 8192]);
        }
        capture.push(b"\nlast marker");
        assert!(capture.head.len() + capture.tail.len() <= 1024);
        assert_eq!(capture.total, 8_192_025);
        let text = capture.render();
        assert!(text.starts_with("first marker"));
        assert!(text.ends_with("last marker"));
        assert!(text.contains("bytes elided"));
    }

    /// A spilling capture keeps the bytes it drops in its file, in order,
    /// so its head, file and tail are every byte it was given, however the
    /// pushes fall against its halves. Past its ceiling, it says the whole
    /// is lost rather than give part of it.
    #[test]
    fn a_spilling_capture_keeps_every_byte() {
        let dir = tempfile::TempDir::new().unwrap();
        let input: Vec<u8> = (0..200_000u32).map(|n| (n % 251) as u8).collect();
        for step in [1usize, 7, 100, 333, 4096, 70_000] {
            let mut capture = Capture::spilling(1024, dir.path().join("out"));
            for chunk in input.chunks(step) {
                capture.push(chunk);
            }
            assert!(capture.head.len() + capture.tail.len() <= 1024);
            let (text, whole) = capture.snapshot();
            assert!(text.contains("bytes elided"));
            let Whole::Spilled(whole) = whole else {
                panic!("step {step}: not spilled");
            };
            let mut got = Vec::new();
            whole.write_to(&mut got).unwrap();
            assert_eq!(got, input, "step {step}");
            assert_eq!(whole.len(), input.len() as u64);
        }
        // The spill file has no name: nothing is left in the folder.
        assert_eq!(
            std::fs::read_dir(dir.path().join("out")).unwrap().count(),
            0
        );
        // Small enough to keep: nothing spilled, nothing made.
        let mut small = Capture::spilling(1024, dir.path().join("none"));
        small.push(b"short");
        assert!(matches!(small.snapshot().1, Whole::Kept));
        assert!(!dir.path().join("none").exists());
        // Past the ceiling.
        let mut capped = Capture::spilling(1024, dir.path().join("out"));
        capped.spill_max = 10_000;
        capped.push(&input);
        assert!(matches!(capped.snapshot().1, Whole::Lost));
        // Not spilling at all.
        let mut plain = Capture::new(1024);
        plain.push(&input);
        assert!(matches!(plain.snapshot().1, Whole::Lost));
    }

    /// The whole of an output is copied from its spill file by position
    /// (#242): a drain thread still appending to the file (a detached
    /// process held the pipe) keeps writing at the end, never over what
    /// was taken.
    #[test]
    fn copying_the_whole_leaves_the_spill_files_offset_alone() {
        let dir = tempfile::TempDir::new().unwrap();
        let file = Arc::new(super::super::open_spill(dir.path()).unwrap());
        (&*file).write_all(b"0123456789").unwrap();
        let whole = WholeOutput(vec![OutputPiece::Spilled(file.clone(), 5)]);
        let mut got = Vec::new();
        whole.write_to(&mut got).unwrap();
        assert_eq!(got, b"01234");
        // The writer goes on where it was.
        (&*file).write_all(b"X").unwrap();
        let full = WholeOutput(vec![OutputPiece::Spilled(file.clone(), 11)]);
        let mut every = Vec::new();
        full.write_to(&mut every).unwrap();
        assert_eq!(every, b"0123456789X");
    }

    /// Once its output is taken, a capture lets go of its spill file
    /// (#242): what it reads after (a pipe held open forever) neither goes
    /// to the file nor keeps it; the output taken still holds it whole.
    #[test]
    fn a_capture_lets_go_of_its_spill_file_once_taken() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut capture = Capture::spilling(1024, dir.path().join("out"));
        let input = vec![b'x'; 10_000];
        capture.push(&input);
        let (_, whole) = capture.snapshot();
        capture.stop_spilling();
        let Whole::Spilled(whole) = whole else {
            panic!("not spilled");
        };
        let OutputPiece::Spilled(file, n) = &whole.0[1] else {
            panic!("no spilled piece");
        };
        assert_eq!(Arc::strong_count(file), 1, "the capture still holds it");
        capture.push(&input);
        assert_eq!(
            file.metadata().unwrap().len(),
            *n,
            "written after it was taken"
        );
        let mut got = Vec::new();
        whole.write_to(&mut got).unwrap();
        assert_eq!(got, input);
        assert!(matches!(capture.snapshot().1, Whole::Lost));
    }

    #[test]
    fn giant_lines_are_drained_and_the_following_line_remains_available() {
        let input = io::repeat(b'x')
            .take(5_000_000)
            .chain(io::Cursor::new(b"\nnext\r\n"));
        let mut reader = BufReader::new(input);
        let cancel = crate::Cancel::new();
        let first = line(&mut reader, 4096, &cancel).unwrap().unwrap();
        assert!(first.truncated);
        assert_eq!(first.bytes.len(), 4096);
        assert_eq!(
            line(&mut reader, 4096, &cancel)
                .unwrap()
                .unwrap()
                .text()
                .unwrap(),
            "next"
        );
        assert!(line(&mut reader, 4096, &cancel).unwrap().is_none());
    }
}
