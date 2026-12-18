// The user's bubbles matched to the session's turns (0.73.0), as pure data
// so node can check it without a window (tests/turns.test.js).
//
// The session numbers the user's turns (ryter-core's rewind::turns) and
// lists them oldest first: those folded into a compaction (`rewindable`
// false) and then the rest. The page holds bubbles, oldest first, some of
// which never became a turn (a message a model refused before it was sent)
// and some of which were folded away. Matching runs from the newest: a
// bubble takes the next turn back when its words are that turn's (a
// command's bubble shows its line, `/tidy x`, and the turn its prompt, so
// a `/` bubble takes it too); one that doesn't gets nothing. The bubbles
// older than every turn still held were folded into a compaction, and show
// as such when the session has any.
"use strict";

// The same turn: the words typed, or a command's line.
function sameTurn(shown, typed) {
  return String(shown || "").trim() === String(typed || "").trim() || String(shown || "").startsWith("/");
}

// For each bubble text (oldest first), the turn it is (an item of
// `turns`), "compacted", or null.
function matchTurns(texts, turns) {
  const out = texts.map(() => null);
  const live = (turns || []).filter((t) => t.rewindable);
  const folded = (turns || []).some((t) => !t.rewindable);
  let i = texts.length - 1;
  for (let j = live.length - 1; i >= 0 && j >= 0; i--) {
    if (sameTurn(texts[i], live[j].text)) { out[i] = live[j]; j--; }
  }
  for (; i >= 0; i--) out[i] = folded ? "compacted" : null;
  return out;
}

if (typeof module !== "undefined" && module.exports) {
  module.exports = { matchTurns, sameTurn };
}
