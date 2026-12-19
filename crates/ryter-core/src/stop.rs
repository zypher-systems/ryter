//! How a turn stopped, in words and as a headless exit code: the one place
//! both screens, the agent's own notices and `ryter -p` take them from.

use crate::agent::StopReason;

/// A turn's stop as it is told: the reason, with what its line names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop<'a> {
    /// The message used every round it may (`[limits] rounds`).
    RoundCap {
        /// The cap it reached.
        rounds: u32,
    },
    /// The model made the same call, with the same result, again and again.
    Stuck {
        /// The call, as its row names it (`bash cargo test`).
        call: &'a str,
        /// How many times.
        times: u32,
    },
    /// The reply hit the output limit this many times in a row.
    CutOff {
        /// How many times in a row.
        times: usize,
    },
    /// Stopped by the user (Esc, `/cancel`, Ctrl+C headless) or an MCP
    /// client's cancel.
    Cancelled,
}

/// What a turn's stop says, in every screen and headless. Both screens'
/// stop notices and the agent's own come from here, so the words are the
/// same wherever the turn ran.
pub fn line(stop: Stop<'_>) -> String {
    match stop {
        Stop::RoundCap { rounds } => format!(
            "stopped after {rounds} rounds, the most one message may use (rounds a turn in \
             /settings, [limits] rounds in config.toml, or --rounds N for one run; 0 \
             lifts it). Say \"continue\" to carry on."
        ),
        Stop::Stuck { call, times } => format!(
            "stopped: the model made the same call ({call}) {times} times and got the same \
             result each time. Tell it what to do differently."
        ),
        Stop::CutOff { times } => format!(
            "stopped: the reply hit the output limit {times} times in a row. Try a smaller \
             request, or a model that reasons less."
        ),
        Stop::Cancelled => "stopped".into(),
    }
}

/// `ryter -p`'s exit code for an error (and for anything not below).
pub const EXIT_ERROR: u8 = 1;
/// `ryter -p`: the turn used every round it may.
pub const EXIT_ROUND_CAP: u8 = 4;
/// `ryter -p`: the model went round in circles and was stopped.
pub const EXIT_STUCK: u8 = 5;
/// `ryter -p`: the reply was cut off at the output limit.
pub const EXIT_CUT_OFF: u8 = 6;
/// `ryter -p`: cancelled (Ctrl+C, or SIGINT from a script).
pub const EXIT_CANCELLED: u8 = 7;
/// `ryter -p`: the run needed a person's yes and nobody was there to give
/// it (the gate's ask, a mode switch, a run file, a rules change).
pub const EXIT_REFUSED: u8 = 8;
/// `ryter -p --output-schema`: the answer did not match the schema, after
/// one retry.
pub const EXIT_SCHEMA: u8 = 9;

impl StopReason {
    /// The word for it in `ryter -p --json`'s closing `result` record.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::MaxTurns => "round_cap",
            Self::Stuck => "stuck",
            Self::Truncated => "cut_off",
            Self::Cancelled => "cancelled",
        }
    }

    /// `ryter -p`'s exit code for a turn that stopped this way. None of the
    /// codes is about money; 3, once "a spend budget reached", stays unused
    /// so a script that still reads it can't mistake a new meaning.
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Completed => 0,
            Self::MaxTurns => EXIT_ROUND_CAP,
            Self::Stuck => EXIT_STUCK,
            Self::Truncated => EXIT_CUT_OFF,
            Self::Cancelled => EXIT_CANCELLED,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_stop_has_its_own_code_and_none_is_three() {
        let all = [
            StopReason::Completed,
            StopReason::MaxTurns,
            StopReason::Stuck,
            StopReason::Truncated,
            StopReason::Cancelled,
        ];
        let mut codes: Vec<u8> = all.iter().map(StopReason::exit_code).collect();
        codes.extend([EXIT_ERROR, EXIT_REFUSED, EXIT_SCHEMA]);
        assert!(!codes.contains(&3), "3 was the budget's: {codes:?}");
        let mut unique = codes.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), codes.len(), "{codes:?}");
        assert_eq!(
            all.iter().map(StopReason::key).collect::<Vec<_>>(),
            ["completed", "round_cap", "stuck", "cut_off", "cancelled"]
        );
    }

    #[test]
    fn the_lines_say_what_stopped_it() {
        assert_eq!(line(Stop::Cancelled), "stopped");
        assert!(line(Stop::RoundCap { rounds: 40 }).starts_with("stopped after 40 rounds"));
        assert!(
            line(Stop::Stuck {
                call: "bash ls",
                times: 5
            })
            .contains("(bash ls) 5 times")
        );
        assert!(line(Stop::CutOff { times: 3 }).contains("output limit 3 times"));
    }
}
