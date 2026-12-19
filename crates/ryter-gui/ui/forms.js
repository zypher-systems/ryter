// A form's values as the card sends them (0.79.0): an MCP server's
// elicitation, or the model's `ask_user` with fields. The card's fields
// are ryter-app's (`FormState::card`); the session checks what is sent
// (`reply_from_values`) the way the TUI's card checks it, so nothing is
// checked here. Pure data, so node can check it without a window
// (tests/forms.test.js).
"use strict";

// A yes/no field's value from its checkbox: what it shows, once it was
// touched or when it started with a value; unanswered (null) otherwise,
// as the TUI's card leaves an untouched yes/no. A needed one left
// unanswered is then refused by the session's check ("needs an answer"),
// never sent as a "no" the user didn't give.
function flagValue(field, checked, touched) {
  if (touched || field.value === true || field.value === false) return !!checked;
  return null;
}

// A needed yes/no with no starting value is drawn as a list (—, Yes, No)
// rather than a tick box, so "no" is a choice made, not a box left alone.
function flagAsList(field) {
  return !!field.required && field.value !== true && field.value !== false;
}

// That list's value: "yes" true, "no" false, "" (—) unanswered.
function listFlag(option) {
  if (option === "yes") return true;
  if (option === "no") return false;
  return null;
}

// What a field's control shows at first: the card's starting value, as
// text for a typed field, the option for a choice ("" for none), and a
// tick for a yes/no.
function startValue(field) {
  const v = field.value;
  if (field.kind === "boolean") return v === true;
  if (v === null || v === undefined) return "";
  return String(v);
}

// The values to send: each field's raw value from its control (text as
// typed, a choice's option or "", a yes/no's flagValue), leaving out the
// ones left empty, as ryter-app's FormState::values does.
function formValues(fields, raw) {
  const out = {};
  fields.forEach((f, i) => {
    const v = raw[i];
    if (v === null || v === undefined) return;
    if (typeof v === "string" && !v.trim()) return;
    out[f.name] = v;
  });
  return out;
}

// The line under a field's title: what it takes, and whether it is
// needed (ryter-core's outline says "needed" too).
function fieldWords(field) {
  return field.words + (field.required ? " · needed" : "");
}

// A model id typed by hand (the model menu's "Use model id…" row, the
// Models settings), read as ryter-app's typed_model_id reads it, which the
// bridge checks again: trimmed at the ends only, of Unicode White_Space as
// Rust's str::trim takes it (U+0085 trimmed, U+FEFF not, unlike JS's own
// trim), the spaces inside kept as typed ("Qwen 3 8B Instruct" is a local
// runtime's id), at most MODEL_ID_MAX characters and printable: no control
// characters and no format characters (FORMAT_CHARS, ryter-app's table),
// so the id shown is the id sent. `{ id }`, or `{ error }` in the words
// the bridge says.
const MODEL_ID_MAX = 200;
// ryter-app's models::FORMAT_CHARS: Unicode's general category Cf.
const FORMAT_CHARS = [
  [0x00AD, 0x00AD], [0x0600, 0x0605], [0x061C, 0x061C], [0x06DD, 0x06DD],
  [0x070F, 0x070F], [0x0890, 0x0891], [0x08E2, 0x08E2], [0x180E, 0x180E],
  [0x200B, 0x200F], [0x202A, 0x202E], [0x2060, 0x2064], [0x2066, 0x206F],
  [0xFEFF, 0xFEFF], [0xFFF9, 0xFFFB], [0x110BD, 0x110BD], [0x110CD, 0x110CD],
  [0x13430, 0x1343F], [0x1BCA0, 0x1BCA3], [0x1D173, 0x1D17A], [0xE0001, 0xE0001],
  [0xE0020, 0xE007F],
];
// Unicode White_Space, which Rust's char::is_whitespace and str::trim use.
const WHITE_SPACE = [
  [0x0009, 0x000D], [0x0020, 0x0020], [0x0085, 0x0085], [0x00A0, 0x00A0],
  [0x1680, 0x1680], [0x2000, 0x200A], [0x2028, 0x2029], [0x202F, 0x202F],
  [0x205F, 0x205F], [0x3000, 0x3000],
];
const inRanges = (ranges, ch) => { const n = ch.codePointAt(0); return ranges.some(([lo, hi]) => n >= lo && n <= hi); };
function trimWhiteSpace(text) {
  const chars = [...text];
  let a = 0, b = chars.length;
  while (a < b && inRanges(WHITE_SPACE, chars[a])) a++;
  while (b > a && inRanges(WHITE_SPACE, chars[b - 1])) b--;
  return chars.slice(a, b).join("");
}
function typedModelId(text) {
  const id = trimWhiteSpace(String(text == null ? "" : text));
  if (!id) return { error: "type a model id" };
  if ([...id].length > MODEL_ID_MAX) return { error: "a model id is at most " + MODEL_ID_MAX + " characters" };
  if (/[\u0000-\u001f\u007f-\u009f]/.test(id) || [...id].some((ch) => inRanges(FORMAT_CHARS, ch))) return { error: "a model id is printable characters only" };
  return { id };
}
// ryter-app's typed_id_refusal: why the model menu's filter gets no
// "Use model id" row, or null while it is blank or an id typedModelId takes.
function typedIdRefusal(text) {
  if (!trimWhiteSpace(String(text == null ? "" : text))) return null;
  const r = typedModelId(text);
  return r.error ? "can't use the filter as a model id: " + r.error : null;
}

if (typeof module !== "undefined" && module.exports) {
  module.exports = { flagValue, flagAsList, listFlag, startValue, formValues, fieldWords, typedModelId, typedIdRefusal, MODEL_ID_MAX, FORMAT_CHARS, WHITE_SPACE };
}
