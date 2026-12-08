import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/features/ai.js", import.meta.url)), "utf8");
const start = source.indexOf("  async function markTextsForRedaction(texts) {");
const closing = /\r?\n  }\r?\n\r?\n/.exec(source.slice(start));
assert.ok(start >= 0 && closing, "AI redaction function must exist");
const functionSource = source.slice(start, start + closing.index + closing[0].indexOf("}") + 1);

function extractBlock(marker) {
  const at = source.indexOf(marker);
  const end = /\r?\n  }\r?\n\r?\n/.exec(source.slice(at));
  assert.ok(at >= 0 && end, `${marker} must exist`);
  return source.slice(at, at + end.index + end[0].indexOf("}") + 1);
}

test("AI redaction ignores search results from a document that was replaced", async () => {
  let resolveSearch;
  const state = { path: "old.pdf", redactMarks: [] };
  const context = {
    state,
    invoke: () => new Promise((resolve) => { resolveSearch = resolve; }),
  };
  runInNewContext("let documentLoadSeq = 0;\n" + functionSource, context);
  const marking = context.markTextsForRedaction(["secret"]);
  state.path = "new.pdf";
  resolveSearch([{ pageIndex: 0, rect: { left: 1, bottom: 1, right: 2, top: 2 } }]);
  const result = await marking;
  assert.equal(result.added, 0);
  assert.equal(state.redactMarks.length, 0);
});

test("AI cannot run tools on a document opened after the request began", async () => {
  let resolveRequest;
  let toolCalls = 0;
  const state = { path: "old.pdf" };
  const bubble = { text: "", status() {}, append() {}, error() {}, done() {} };
  const context = {
    state,
    AI: { settings: {}, busy: false, messages: [] },
    MAX_TOOL_STEPS: 1,
    ensureReady: () => true,
    openPanel() {},
    addUserBubble() {},
    addAssistantBubble: () => bubble,
    setBusy() {},
    docsForRequest: () => [],
    aiRequest: () => new Promise((resolve) => { resolveRequest = resolve; }),
    coverageNote() {},
    runTool: () => { toolCalls++; },
    t: (key) => key,
  };
  runInNewContext("let documentLoadSeq = 0;\n" + extractBlock("  async function send(prompt, display, opts) {"), context);
  const sending = context.send("summarize", "summarize", {});
  state.path = "new.pdf";
  resolveRequest({ stopReason: "tool_use", content: [{ type: "tool_use", id: "1", name: "delete_pages" }], docs: [] });
  await sending;
  assert.equal(toolCalls, 0);
});

test("AI does not start a request for a document replaced while settings load", async () => {
  let finishSettings;
  let requestCount = 0;
  const state = { path: "old.pdf" };
  const context = {
    state,
    AI: { settings: null, busy: false },
    loadSettings: () => new Promise((resolve) => { finishSettings = resolve; }),
    ensureReady: () => true,
    aiRequest: () => { requestCount++; },
  };
  runInNewContext("let documentLoadSeq = 0;\n" + extractBlock("  async function send(prompt, display, opts) {"), context);
  const sending = context.send("summarize", "summarize", {});
  state.path = "new.pdf";
  finishSettings();
  assert.equal(await sending, null);
  assert.equal(requestCount, 0);
});
