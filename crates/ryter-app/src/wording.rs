//! Words both screens show for the same thing, kept in one place so the
//! TUI and the window can't drift apart (the window once said yolo answered
//! sudo, which it never has).

use serde::Serialize;

/// One tools mode, as `/tools` and the window's tools menu describe it.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct ToolsWording {
    /// The mode's name: `ask`, `always` or `yolo`.
    pub value: &'static str,
    /// A few words for the status line and the chip.
    pub short: &'static str,
    /// What it does, in a sentence: what still asks and what stays refused.
    pub prose: &'static str,
    /// It answers yes on the user's behalf: shown as a warning.
    pub warn: bool,
}

/// The three tools modes, in the order both screens list them.
pub const TOOLS_MODES: [ToolsWording; 3] = [
    ToolsWording {
        value: "ask",
        short: "asks when risky",
        prose: "what the gate asks about (deleting, publishing, writing outside the project, the project's .env) pauses for a y/n.",
        warn: false,
    },
    ToolsWording {
        value: "always",
        short: "yes in the project",
        prose: "a yes to everything inside the project; writes outside it, the project's .env and MCP servers' tools still ask.",
        warn: true,
    },
    ToolsWording {
        value: "yolo",
        short: "yes to every ask",
        prose: "a yes to every question, outside the project too. Root still asks; what is refused (secrets, the disk) stays refused.",
        warn: true,
    },
];

/// The wording for a tools mode by name; `ask` for anything else, as the
/// gate reads an unknown name.
pub fn tools_mode(value: &str) -> &'static ToolsWording {
    TOOLS_MODES
        .iter()
        .find(|t| t.value == value)
        .unwrap_or(&TOOLS_MODES[0])
}

/// The verb an MCP tool's card names the call by, in both screens:
/// `call  github · create_issue`.
pub const MCP_CARD_VERB: &str = "call";

/// What a yes on an MCP tool's card means, in both screens; `destructive`
/// when its server marks it so, and it is asked every time.
pub fn mcp_card_note(destructive: bool) -> &'static str {
    if destructive {
        ryter_core::mcp::CARD_NOTE_DESTRUCTIVE
    } else {
        ryter_core::mcp::CARD_NOTE
    }
}

/// Whether sudo's password is kept for five minutes unless the user says
/// otherwise, on the card in either screen.
pub const SUDO_REMEMBER_DEFAULT: bool = true;

/// A no with a reason: the card's field for it, after `n` in the TUI and
/// behind "No, and say why…" in the window. The model reads the reason
/// verbatim, as "the user said no: <reason>".
pub const DENY_REASON_LABEL: &str = "why?";

/// What the empty reason field says.
pub const DENY_REASON_HINT: &str = " (Enter to skip)";

/// The window's button that opens the reason field.
pub const DENY_REASON_BUTTON: &str = "No, and say why…";

/// The TUI's keys while the reason is typed.
pub const DENY_REASON_KEYS: &str = "type why · ⏎ send the no · esc just no";

/// `/btw` in both palettes.
pub const BTW_SUMMARY: &str = "Ask a side question on this conversation: the mode's own model answers, reading only, and nothing enters the conversation";

/// What both screens say to a `/btw` while a turn runs. A side question
/// goes out between turns: it reads the conversation as it stands, and a
/// line typed now is the turn's (it steers it).
pub const BTW_BUSY: &str =
    "/btw is asked between turns: ask it again when this one ends. A message now steers the turn.";

/// What both screens say to a `/btw` with nothing after it.
pub const BTW_EMPTY: &str = "/btw needs a question: /btw what does the parser do with tabs?";

/// The side question's card while it is out: `plan · claude-opus-5.5
/// reads…`.
pub fn btw_waiting(mode: &str, model: &str) -> String {
    format!("{mode} · {} reads the conversation…", short_model(model))
}

/// The line under a side question's answer: `plan · claude-opus-5.5 ·
/// $0.004 · not in the conversation`.
pub fn btw_footer(mode: &str, model: &str, usd: Option<f64>) -> String {
    let cost = usd.map_or_else(|| "$?.??".to_string(), ryter_core::format_usd_fine);
    format!(
        "{mode} · {} · {cost} · not in the conversation",
        short_model(model)
    )
}

fn short_model(model: &str) -> &str {
    model.rsplit('/').next().unwrap_or(model)
}

/// `/compact` in both palettes: it keeps the recent turns as they are and
/// extracts the rest; it writes no summary.
pub const COMPACT_SUMMARY: &str = "Keep recent turns, extract the rest";

/// What both screens say when a model chosen for a seat failed its check
/// (`AgentEvent::ModelChecked`): `plan · x-ai/grok-4.7 · can't use: no
/// credits`.
pub fn model_unusable(seat: &str, model: &str, why: &str) -> String {
    format!("{seat} · {model} · can't use: {why}")
}

/// What a tool row says when the call's whole output was saved because it
/// was too long for the model (`AgentEvent::ToolOutputSaved`): `full
/// output saved (48 KB)`. Both screens open the file from it.
pub fn saved_output(bytes: u64) -> String {
    format!("full output saved ({} KB)", bytes.div_ceil(1024))
}

/// What a tool row says when secret values in its result were masked
/// before anything saw it (`AgentEvent::ToolMasked`, 0.80.0): `3 values
/// masked`.
pub fn masked(values: usize) -> String {
    if values == 1 {
        "1 value masked".into()
    } else {
        format!("{values} values masked")
    }
}

/// The title both screens give the viewer of a saved output.
pub const SAVED_OUTPUT_TITLE: &str = "full output";

/// The title both screens give the viewer of a file the prompt holds,
/// opened from `/context`.
pub const PROMPT_FILE_TITLE: &str = "prompt file";

/// The heading over `/context`'s rows of what the prompt holds.
pub const CONTEXT_PARTS_HEAD: &str = "what the prompt holds";

/// What both screens say under a prompt file's viewer.
pub const PROMPT_FILE_NOTE: &str =
    "Read only: the file as it is now. The model has the text it held when the prompt was made.";

/// Where a `/context` row comes from, as both screens say it:
/// `pkg/a/AGENTS.md · in a tool result`.
pub fn context_part_where(part: &ryter_core::event::ContextPart) -> String {
    match (&part.path, &part.note) {
        (Some(p), Some(n)) => format!("{p} · {n}"),
        (Some(p), None) => p.clone(),
        (None, Some(n)) => n.clone(),
        (None, None) => String::new(),
    }
}

/// What both screens say when a reply of the model's was put on the
/// clipboard: `back` replies from the end (1 is the last), `lines` long.
pub fn copied_reply(back: usize, lines: usize) -> String {
    let lines = match lines {
        1 => "1 line".to_string(),
        n => format!("{n} lines"),
    };
    match back {
        0 | 1 => format!("copied the last reply · {lines}"),
        n => format!("copied the reply {n} back · {lines}"),
    }
}

/// What both screens say when there is no reply `back` from the end to
/// copy: the session has `have` replies.
pub fn no_reply_to_copy(back: usize, have: usize) -> String {
    match have {
        0 => "no reply to copy yet".into(),
        1 => format!("only 1 reply to copy, not {back}"),
        n => format!("only {n} replies to copy, not {back}"),
    }
}

/// The pre-commit secret check (0.80.0): how many rows are named before
/// the rest are counted.
pub const COMMIT_HELD_ROWS: usize = 8;

/// The held commit's first line, in both screens.
pub fn commit_held_head(n: usize) -> String {
    if n == 1 {
        "This commit looks like it holds a secret:".into()
    } else {
        format!("This commit looks like it holds {n} secrets:")
    }
}

/// One thing the check found: `file:line · kind`, never the value.
pub fn commit_held_row(f: &ryter_core::secret_scan::SecretFinding) -> String {
    format!("{} · {}", f.place(), f.kind)
}

/// The rows both screens list: the first [`COMMIT_HELD_ROWS`], then how
/// many more.
pub fn commit_held_rows(findings: &[ryter_core::secret_scan::SecretFinding]) -> Vec<String> {
    let mut rows: Vec<String> = findings
        .iter()
        .take(COMMIT_HELD_ROWS)
        .map(commit_held_row)
        .collect();
    if findings.len() > COMMIT_HELD_ROWS {
        rows.push(format!("and {} more", findings.len() - COMMIT_HELD_ROWS));
    }
    rows
}

/// Under the rows: what each answer does.
pub const COMMIT_HELD_NOTE: &str = "The values aren't shown. Back commits nothing and leaves your files, and what you staged, as they are.";

/// What both screens say of a held commit when its sheet or panel was
/// closed while it was checked.
pub const COMMIT_HELD_NOTHING: &str = "Nothing was committed.";

/// The window's buttons, and the words in the TUI's keys.
pub const COMMIT_ANYWAY: &str = "Commit anyway";
/// The window's button that goes back to the commit.
pub const COMMIT_BACK: &str = "Back";
/// The TUI's keys on a held commit.
pub const COMMIT_HELD_KEYS: &str = "enter commit anyway · n back";

/// What a hook from a trusted project's `.ryter/config.toml` is tagged in
/// both screens' hook lists (#237).
pub const PROJECT_HOOK_TAG: &str = "project";
/// What that tag means.
pub const PROJECT_HOOK_ABOUT: &str = "From this project's .ryter/config.toml: its approve is never taken, and it isn't saved to your hooks.";
/// What both screens say to removing a project's hook: nothing is removed.
pub const PROJECT_HOOK_KEPT: &str =
    "That hook is the project's: change or remove it in the project's .ryter/config.toml.";

/// What an MCP server from a trusted project's `.ryter/config.toml` is
/// tagged in both screens' server lists.
pub const PROJECT_SERVER_TAG: &str = "project";
/// What that tag means.
pub const PROJECT_SERVER_ABOUT: &str = "From this project's .ryter/config.toml: it runs in this project only, and it isn't saved to your servers.";
/// What both screens, and `ryter mcp`, say to changing or removing a
/// project's server: nothing is changed.
pub const PROJECT_SERVER_KEPT: &str =
    "That server is the project's: change or remove it in the project's .ryter/config.toml.";

/// All of it, for a screen that takes its words as data (the window).
pub fn all() -> serde_json::Value {
    serde_json::json!({
        "tools": TOOLS_MODES,
        "sudo_remember": SUDO_REMEMBER_DEFAULT,
        "compact": COMPACT_SUMMARY,
        "btw": {
            "summary": BTW_SUMMARY,
            "busy": BTW_BUSY,
            "empty": BTW_EMPTY,
        },
        "deny_reason": {
            "label": DENY_REASON_LABEL,
            "hint": DENY_REASON_HINT.trim(),
            "button": DENY_REASON_BUTTON,
        },
        "saved_output_title": SAVED_OUTPUT_TITLE,
        "prompt_file_title": PROMPT_FILE_TITLE,
        "prompt_file_note": PROMPT_FILE_NOTE,
        "context_parts_head": CONTEXT_PARTS_HEAD,
        // 0.80.0: the pre-commit secret check.
        "commit_held": {
            "note": COMMIT_HELD_NOTE,
            "nothing": COMMIT_HELD_NOTHING,
            "anyway": COMMIT_ANYWAY,
            "back": COMMIT_BACK,
        },
        // #237: a trusted project's hooks.
        "project_hook": {
            "tag": PROJECT_HOOK_TAG,
            "about": PROJECT_HOOK_ABOUT,
            "kept": PROJECT_HOOK_KEPT,
        },
        // A trusted project's MCP servers.
        "project_server": {
            "tag": PROJECT_SERVER_TAG,
            "about": PROJECT_SERVER_ABOUT,
            "kept": PROJECT_SERVER_KEPT,
        },
        "runtime_mark": ryter_core::llm::runtime::RUNTIME_MARK,
        // 0.77.0: `/effort`, and the prompt cache's rows.
        "effort": {
            "usage": crate::effort::USAGE,
            "levels": ryter_core::llm::effort::Level::ALL.map(|l| l.as_str()),
        },
        "cache": {
            "ttl_row": crate::sidecar_settings::CACHE_TTL_ROW,
            "ttls": crate::sidecar_settings::CACHE_TTLS,
            "ttl_notes": crate::sidecar_settings::CACHE_TTLS
                .map(|t| (t, crate::sidecar_settings::cache_ttl_note(t)))
                .into_iter()
                .collect::<std::collections::BTreeMap<_, _>>(),
            "keep_warm_row": crate::sidecar_settings::KEEP_WARM_ROW,
            "keep_warm_on": crate::sidecar_settings::keep_warm_note(true),
            "keep_warm_off": crate::sidecar_settings::keep_warm_note(false),
            "warm_kind": ryter_core::CallKind::CacheWarm.label(),
        },
        // 0.78.0: desktop notifications' rows, off by default.
        "notify": {
            "row": crate::notify::NOTIFY_ROW,
            "levels": crate::notify::LEVELS,
            "level_notes": crate::notify::LEVELS
                .map(|l| (l, crate::notify::level_note(l)))
                .into_iter()
                .collect::<std::collections::BTreeMap<_, _>>(),
            "unfocused_row": crate::notify::UNFOCUSED_ROW,
            "unfocused_on": crate::notify::unfocused_note(true),
            "unfocused_off": crate::notify::unfocused_note(false),
        },
        // 0.80.0: masking secret values, on by default.
        "redact": {
            "row": crate::sidecar_settings::REDACT_ROW,
            "on": crate::sidecar_settings::redact_note(true),
            "off": crate::sidecar_settings::redact_note(false),
        },
        // 0.80.0: how much saved output a session keeps.
        "saved_output": {
            "row": crate::sidecar_settings::SAVED_OUTPUT_ROW,
            "on": crate::sidecar_settings::saved_output_note(true),
            "off": crate::sidecar_settings::saved_output_note(false),
            "max": crate::sidecar_settings::MAX_SAVED_OUTPUT_MB,
        },
    })
}

/// What both screens say before a rewind (0.73.0): the provider's prompt
/// cache holds the conversation as it was, so the next message after a
/// rewind is read in full.
pub const REWIND_CACHE: &str =
    "A rewind loses the prompt cache: the next message is read in full, at the full price.";

/// The rewind picker's three choices, in the order both screens list them:
/// the scope's word for [`ryter_core::rewind::RewindScope`] and its label.
pub const REWIND_CHOICES: [(&str, &str); 3] = [
    ("both", "Conversation and files"),
    ("conversation", "Conversation only"),
    ("files", "Files only"),
];

/// How a turn folded into a compaction is shown in the rewind picker,
/// greyed: it can't be rewound to.
pub const REWIND_COMPACTED: &str = "compacted";

/// What both screens say once a fork is the session (0.73.0).
pub const FORK_NO_CHECKPOINTS: &str = "This fork starts with no checkpoints: /undo and a rewind of files reach only what is done in it from here. The session it came from is unchanged.";

/// The line every export carries until tool output is redacted (0.80.0).
pub const EXPORT_WARNING: &str = ryter_core::rewind::EXPORT_WARNING;

/// What both screens say when a rewind of files is asked for before a
/// connection is set up: the conversation alone can be rewound.
pub const REWIND_FILES_NEED_AGENT: &str = "not rewound: the files are rewound once a connection is set up (/provider). The conversation alone can be rewound now.";

/// What both screens say once a rewind of the conversation went ahead and
/// the turn's text is back in the prompt, to be edited and sent again.
pub const REWIND_TEXT_BACK: &str =
    "the turn's text is back in the prompt: edit it and send it again";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_says_which_reply_and_how_long() {
        assert_eq!(copied_reply(1, 1), "copied the last reply · 1 line");
        assert_eq!(copied_reply(3, 12), "copied the reply 3 back · 12 lines");
        assert_eq!(no_reply_to_copy(1, 0), "no reply to copy yet");
        assert_eq!(no_reply_to_copy(4, 2), "only 2 replies to copy, not 4");
    }

    #[test]
    fn masked_values_are_counted_in_words() {
        assert_eq!(masked(1), "1 value masked");
        assert_eq!(masked(3), "3 values masked");
    }

    #[test]
    fn a_saved_output_is_named_by_its_size_in_kb() {
        assert_eq!(saved_output(48 * 1024), "full output saved (48 KB)");
        assert_eq!(saved_output(32_001), "full output saved (32 KB)");
        assert_eq!(saved_output(1), "full output saved (1 KB)");
    }

    #[test]
    fn a_context_row_says_where_it_comes_from() {
        let row = |path: Option<&str>, note: Option<&str>| ryter_core::event::ContextPart {
            name: "instructions".into(),
            path: path.map(str::to_string),
            file: None,
            tokens: 1,
            note: note.map(str::to_string),
        };
        assert_eq!(
            context_part_where(&row(Some("pkg/a/AGENTS.md"), Some("in a tool result"))),
            "pkg/a/AGENTS.md · in a tool result"
        );
        assert_eq!(context_part_where(&row(Some("RYTER.md"), None)), "RYTER.md");
        assert_eq!(context_part_where(&row(None, None)), "");
    }

    #[test]
    fn every_tools_mode_has_words() {
        for m in ["ask", "always", "yolo"] {
            assert_eq!(ryter_core::ToolsMode::parse(m).unwrap().as_str(), m);
            assert_eq!(tools_mode(m).value, m);
        }
        assert_eq!(tools_mode("nonsense").value, "ask");
    }

    #[test]
    fn yolo_never_claims_sudo() {
        // Root still asks in yolo: no screen may say it is answered.
        let y = tools_mode("yolo");
        assert!(!y.prose.contains("sudo included"));
        assert!(y.prose.contains("Root still asks"));
    }

    #[test]
    fn a_failed_check_names_the_seat_and_the_model() {
        assert_eq!(
            model_unusable("all modes", "m/x", "no credits"),
            "all modes · m/x · can't use: no credits"
        );
    }

    #[test]
    fn a_held_commit_names_the_place_and_the_kind_only() {
        use ryter_core::secret_scan::SecretFinding;
        let f = |i: u32| SecretFinding {
            path: "src/a.rs".into(),
            line: Some(i),
            kind: "AWS access key".into(),
        };
        assert_eq!(
            commit_held_head(1),
            "This commit looks like it holds a secret:"
        );
        assert_eq!(commit_held_row(&f(3)), "src/a.rs:3 · AWS access key");
        let file = SecretFinding {
            path: ".env".into(),
            line: None,
            kind: "environment file".into(),
        };
        assert_eq!(commit_held_row(&file), ".env · environment file");
        let many: Vec<_> = (1..=10).map(f).collect();
        let rows = commit_held_rows(&many);
        assert_eq!(rows.len(), COMMIT_HELD_ROWS + 1);
        assert_eq!(rows.last().unwrap(), "and 2 more");
        assert_eq!(all()["commit_held"]["anyway"], COMMIT_ANYWAY);
    }

    #[test]
    fn the_window_gets_the_same_words() {
        let v = all();
        assert_eq!(v["tools"][2]["prose"], TOOLS_MODES[2].prose);
        assert_eq!(v["tools"][1]["short"], "yes in the project");
        assert_eq!(v["sudo_remember"], true);
        assert_eq!(v["compact"], COMPACT_SUMMARY);
    }
}
