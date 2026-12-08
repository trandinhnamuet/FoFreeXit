import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/features/ai.js", import.meta.url)), "utf8");
function block(marker) {
  const start = source.indexOf(marker);
  const match = /\r?\n  }\r?\n/.exec(source.slice(start));
  assert.ok(start >= 0 && match, `${marker} must exist`);
  return source.slice(start, start + match.index + match[0].lastIndexOf("}") + 1);
}
const sourceHelpers = "const docSource = () => ({ path: state.path, seq: documentLoadSeq });\n"
  + "const sourceCurrent = (s) => state.path === s.path && documentLoadSeq === s.seq;\n";

test("page translation ignores text returned after another PDF opens", async () => {
  let finishText;
  let accept;
  let sent = 0;
  const state = { path: "old.pdf", current: 0, pages: [{}] };
  const box = { querySelector: (selector) => {
    if (selector === "#aiTrOk") return { addEventListener: (_event, fn) => { accept = fn; } };
    if (selector === "#aiTrCancel") return { addEventListener() {} };
    if (selector === "#aiTrLang") return { value: "vi" };
    if (selector === "input[name=aiTrScope]:checked") return { value: "page" };
    return null;
  } };
  const context = {
    state,
    AI: { settings: { language: "en" }, lastSel: null },
    I18N: { lang: "en" },
    TRANSLATE_LANGS: ["vi", "en"],
    LANG_NAME_EN: { vi: "Vietnamese" },
    currentSelection: () => null,
    ensureReady: () => true,
    openModal: () => box,
    closeModal() {},
    t: (key) => key,
    esc: (text) => text,
    send: () => { sent++; },
    invoke: () => new Promise((resolve) => { finishText = resolve; }),
  };
  runInNewContext("let documentLoadSeq = 0;\n" + sourceHelpers + block("  async function openTranslate() {"), context);
  await context.openTranslate();
  const translating = accept();
  state.path = "new.pdf";
  finishText("Old page text");
  await translating;
  assert.equal(sent, 0);
});

test("document translation stops after the source PDF changes while pages load", async () => {
  let finishPages;
  let aiRequests = 0;
  const state = { path: "old.pdf" };
  const bubble = { text: "", status() {}, error() {}, done() {}, append() {}, newSegment() {} };
  const context = {
    state,
    AI: { busy: false },
    ensureReady: () => true,
    openPanel() {},
    addUserBubble() {},
    addAssistantBubble: () => bubble,
    setBusy() {},
    docName: () => "old.pdf",
    t: (key) => key,
    invoke: () => new Promise((resolve) => { finishPages = resolve; }),
    aiRequest: () => { aiRequests++; },
  };
  runInNewContext("let documentLoadSeq = 0;\n" + sourceHelpers + block("  async function translateDocument(target, langLabel) {"), context);
  const translating = context.translateDocument("English", "English");
  state.path = "new.pdf";
  finishPages(["Old document text"]);
  await translating;
  assert.equal(aiRequests, 0);
});

test("text to speech ignores text returned from a previous PDF", async () => {
  let finishText;
  let spoken = 0;
  const state = { path: "old.pdf", pages: [{}, {}] };
  const context = {
    state,
    TTS: { gen: 1, page: 0, queue: [], i: 0 },
    ttsUi() {},
    invoke: () => new Promise((resolve) => { finishText = resolve; }),
    splitSpeech: (s) => [s],
    speakQueue: () => { spoken++; },
  };
  runInNewContext("let documentLoadSeq = 0;\n" + sourceHelpers + block("  async function ttsReadPage(gen, page, continueAfter) {"), context);
  const reading = context.ttsReadPage(1, 0, false);
  state.path = "new.pdf";
  finishText("Old document text");
  await reading;
  assert.equal(spoken, 0);
});
