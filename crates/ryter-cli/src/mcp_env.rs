//! `ryter mcp add --env`: where each variable's value comes from (#249).
//! `KEY=VALUE` still works, with a warning, since the value then sits in
//! the process list and the shell's history. A bare `KEY` takes the value
//! from the environment variable of that name when it is set, else from
//! stdin: one line per bare `KEY`, in order, hidden when stdin is a
//! terminal.

use std::io::{self, BufRead, IsTerminal, Write};

/// The warning a `KEY=VALUE` gets, once per run.
pub const ON_THE_COMMAND_LINE: &str = "warning: --env KEY=VALUE leaves the value in the process \
     list and your shell history; give --env KEY and type it, pipe it in, or set KEY in the \
     environment";

/// Where a bare `KEY`'s value comes from.
pub trait Values {
    /// The environment variable `key`, if set.
    fn env(&self, key: &str) -> Option<String>;
    /// The next line of stdin for `key`: asked for, hidden, on a terminal.
    fn line(&mut self, key: &str) -> io::Result<String>;
}

/// Each `--env` as `KEY=VALUE`, its value found as the module says. What
/// is said on the way (the warning, where a value came from) goes to `say`.
pub fn resolve(
    entries: &[String],
    values: &mut dyn Values,
    say: &mut dyn FnMut(String),
) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut warned = false;
    for entry in entries {
        if entry.contains('=') {
            if !warned {
                say(ON_THE_COMMAND_LINE.to_string());
                warned = true;
            }
            out.push(entry.clone());
            continue;
        }
        let key = entry.trim();
        if key.is_empty() {
            return Err("--env takes KEY or KEY=VALUE, not an empty name".into());
        }
        let value = match values.env(key).filter(|v| !v.is_empty()) {
            Some(v) => {
                say(format!(
                    "ryter: {key} taken from the environment variable {key}"
                ));
                v
            }
            None => {
                let v = values
                    .line(key)
                    .map_err(|e| format!("--env {key}: reading stdin: {e}"))?;
                if v.is_empty() {
                    return Err(format!(
                        "--env {key}: no value came on stdin (and {key} is not set in the \
                         environment)"
                    ));
                }
                say(format!("ryter: {key} read from stdin"));
                v
            }
        };
        out.push(format!("{key}={value}"));
    }
    Ok(out)
}

/// This process's environment and stdin.
#[derive(Default)]
pub struct Here {
    lines: Option<io::StdinLock<'static>>,
}

impl Values for Here {
    fn env(&self, key: &str) -> Option<String> {
        std::env::var(key).ok()
    }

    fn line(&mut self, key: &str) -> io::Result<String> {
        if io::stdin().is_terminal() {
            return hidden(&format!("{key}: "));
        }
        let lines = self.lines.get_or_insert_with(|| io::stdin().lock());
        let mut line = String::new();
        lines.read_line(&mut line)?;
        Ok(trim_newline(line))
    }
}

fn trim_newline(mut line: String) -> String {
    if line.ends_with('\n') {
        line.pop();
        if line.ends_with('\r') {
            line.pop();
        }
    }
    line
}

/// A line typed on the terminal with nothing echoed: `prompt` on stderr,
/// then keys until Enter. Ctrl+C (or Esc) gives up.
fn hidden(prompt: &str) -> io::Result<String> {
    use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, read};
    use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
    eprint!("{prompt}");
    io::stderr().flush()?;
    enable_raw_mode()?;
    let got = (|| {
        let mut line = String::new();
        loop {
            let Event::Key(k) = read()? else { continue };
            if k.kind == KeyEventKind::Release {
                continue;
            }
            match k.code {
                KeyCode::Enter => return Ok(line),
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "given up"));
                }
                KeyCode::Esc => return Err(io::Error::new(io::ErrorKind::Interrupted, "given up")),
                KeyCode::Backspace => {
                    line.pop();
                }
                KeyCode::Char(c) => line.push(c),
                _ => {}
            }
        }
    })();
    let _ = disable_raw_mode();
    eprintln!();
    got
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        env: Vec<(&'static str, &'static str)>,
        lines: Vec<&'static str>,
        asked: Vec<String>,
    }

    impl Values for Fake {
        fn env(&self, key: &str) -> Option<String> {
            self.env
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.to_string())
        }
        fn line(&mut self, key: &str) -> io::Result<String> {
            self.asked.push(key.to_string());
            Ok(if self.lines.is_empty() {
                String::new()
            } else {
                self.lines.remove(0).to_string()
            })
        }
    }

    /// Bare keys: the environment's value when set, else the next line,
    /// in order; KEY=VALUE as given, with one warning; each said.
    #[test]
    fn each_value_comes_from_where_it_is_said() {
        let mut f = Fake {
            env: vec![("FROM_ENV", "e-value")],
            lines: vec!["first", "second"],
            asked: Vec::new(),
        };
        let mut said = Vec::new();
        let got = resolve(
            &[
                "A".into(),
                "FROM_ENV".into(),
                "B".into(),
                "C=c-value".into(),
                "D=d=x".into(),
            ],
            &mut f,
            &mut |s| said.push(s),
        )
        .unwrap();
        assert_eq!(
            got,
            [
                "A=first",
                "FROM_ENV=e-value",
                "B=second",
                "C=c-value",
                "D=d=x"
            ]
        );
        assert_eq!(f.asked, ["A", "B"]);
        assert_eq!(
            said.iter()
                .filter(|s| s.as_str() == ON_THE_COMMAND_LINE)
                .count(),
            1
        );
        assert!(
            said.iter()
                .any(|s| s.contains("FROM_ENV taken from the environment"))
        );
        assert!(said.iter().any(|s| s.contains("A read from stdin")));
        // No value anywhere: refused, nothing guessed.
        let mut empty = Fake {
            env: Vec::new(),
            lines: Vec::new(),
            asked: Vec::new(),
        };
        let err = resolve(&["TOKEN".into()], &mut empty, &mut |_| {}).unwrap_err();
        assert!(err.contains("no value came on stdin"), "{err}");
        assert!(resolve(&[" ".into()], &mut empty, &mut |_| {}).is_err());
    }

    #[test]
    fn a_line_loses_its_ending_only() {
        assert_eq!(trim_newline("a b \r\n".into()), "a b ");
        assert_eq!(trim_newline("x\n".into()), "x");
        assert_eq!(trim_newline("x".into()), "x");
    }
}
