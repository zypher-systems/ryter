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
// bridge checks again: trimmed at the ends only, the spaces inside kept as
// typed ("Qwen 3 8B Instruct" is a local runtime's id), at most
// MODEL_ID_MAX characters and printable. `{ id }`, or `{ error }` in the
// words the bridge says.
const MODEL_ID_MAX = 200;
function typedModelId(text) {
  const id = String(text == null ? "" : text).trim();
  if (!id) return { error: "type a model id" };
  if ([...id].length > MODEL_ID_MAX) return { error: "a model id is at most " + MODEL_ID_MAX + " characters" };
  if (/[\u0000-\u001f\u007f-\u009f]/.test(id)) return { error: "a model id is printable characters only" };
  return { id };
}

if (typeof module !== "undefined" && module.exports) {
  module.exports = { flagValue, flagAsList, listFlag, startValue, formValues, fieldWords, typedModelId, MODEL_ID_MAX };
}
