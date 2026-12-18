// The user's bubbles matched to the session's turns (0.73.0), as pure data
// so node can check it without a window (tests/turns.test.js).
//
// The session numbers the user's turns (ryter-core's rewind::turns) and
// lists them oldest first: those folded into a compaction (`rewindable`
// false) and then the rest. The page holds bubbles, oldest first, some of
// which never became a turn (a message a model refused before it was sent)
// and some of which were folded away; and some turns have no bubble (a
// prompt from another agent over inbound MCP). So the two are lined up as
// the longest run of matches in order, newest first where it could go
// either way: a bubble takes a turn only when its words are that turn's,
// or, for a command's bubble (`/tidy x`), when the turn is that command's
// expansion (`# Skill: tidy`). A bubble left over gets nothing; a turn
// left over is no bubble's. The bubbles older than every turn still held
// were folded into a compaction, and show as such when the session has
// any.
"use strict";

// The command a bubble's line runs: `tidy` for `/tidy x`, else null.
function commandName(shown) {
  const m = /^\/([^\s/]+)/.exec(String(shown || "").trim());
  return m ? m[1] : null;
}

// The skill a turn's words run: `tidy` for `# Skill: tidy\n…`, else null
// (ryter-core's skill::invoked_skill).
function skillName(typed) {
  const first = String(typed || "").split("\n", 1)[0];
  return first.startsWith("# Skill: ") ? first.slice("# Skill: ".length).trim() : null;
}

// The same turn: the words typed, or a command's line and its expansion.
function sameTurn(shown, typed) {
  if (String(shown || "").trim() === String(typed || "").trim()) return true;
  const cmd = commandName(shown);
  return cmd !== null && cmd === skillName(typed);
}

// For each bubble text (oldest first), the turn it is (an item of
// `turns`), "compacted", or null.
function matchTurns(texts, turns) {
  const out = texts.map(() => null);
  const live = (turns || []).filter((t) => t.rewindable);
  const folded = (turns || []).some((t) => !t.rewindable);
  const n = texts.length, m = live.length;
  // best[i][j]: the most matches between the first i bubbles and the
  // first j turns.
  const best = Array.from({ length: n + 1 }, () => new Array(m + 1).fill(0));
  for (let i = 1; i <= n; i++) {
    for (let j = 1; j <= m; j++) {
      best[i][j] = sameTurn(texts[i - 1], live[j - 1].text)
        ? best[i - 1][j - 1] + 1
        : Math.max(best[i - 1][j], best[i][j - 1]);
    }
  }
  // Read back from the newest. `oldest` is the oldest bubble that took a
  // turn: the ones before it are older than every turn held.
  let i = n, j = m, oldest = n;
  while (i > 0 && j > 0) {
    if (sameTurn(texts[i - 1], live[j - 1].text) && best[i][j] === best[i - 1][j - 1] + 1) {
      out[i - 1] = live[j - 1];
      oldest = i - 1;
      i--; j--;
    } else if (best[i - 1][j] >= best[i][j - 1]) {
      i--;
    } else {
      j--;
    }
  }
  // With live turns held and none matched, no bubble is known to be
  // older than them; with none held, every bubble is.
  const firstLive = m === 0 ? n : best[n][m] === 0 ? 0 : oldest;
  if (folded) for (let k = 0; k < firstLive; k++) out[k] = "compacted";
  return out;
}

if (typeof module !== "undefined" && module.exports) {
  module.exports = { matchTurns, sameTurn };
}
