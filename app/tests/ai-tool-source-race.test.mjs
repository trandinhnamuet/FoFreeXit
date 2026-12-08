import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/features/ai.js", import.meta.url)), "utf8");
const start = source.indexOf("  const docSource = () =>");
const end = source.indexOf("  // ----------------------------------------------------------------", start);
assert.ok(start >= 0 && end > start, "AI tool helpers and handlers must exist");
const toolSource = source.slice(start, end);

function setup(overrides = {}) {
  const calls = [];
  const state = { path: "old.pdf", pages: [{}, {}], current: 0 };
  const context = {
    state,
    AI: { keepThread: false },
    window: { Shell: null },
    confirmModal: async () => true,
    invoke: async (name, args) => { calls.push({ name, args }); return name.startsWith("pick_") ? "out.pdf" : []; },
    loadDocument: async () => "ok",
    needDoc: () => {},
    pagesOf: () => [0],
    ranges: () => "1",
    docName: () => "old.pdf",
    shortName: (path) => path,
    t: (key) => key,
    hexColor: () => [200, 0, 0],
    I18N: { lang: "en" },
    ...overrides,
  };
  runInNewContext("let documentLoadSeq = 0;\n" + toolSource + "\nglobalThis.tools = TOOLS; globalThis.applyPlan = applyPlan;", context);
  return { state, calls, context };
}

test("AI tool stops when document changes during confirmation", async () => {
  let approve;
  const { state, calls, context } = setup({ confirmModal: () => new Promise((resolve) => { approve = resolve; }) });
  const running = context.tools.extract_pages({ pages: "1" });
  state.path = "new.pdf";
  approve(true);
  assert.equal((await running).cancelled, true);
  assert.equal(calls.length, 0);
});

test("AI tool stops when document changes during output picker", async () => {
  let choose;
  let pickerReady;
  const ready = new Promise((resolve) => { pickerReady = resolve; });
  const { state, calls, context } = setup({
    invoke: (name, args) => {
      calls.push({ name, args });
      return new Promise((resolve) => { choose = resolve; pickerReady(); });
    },
  });
  const running = context.tools.add_watermark({ text: "DRAFT" });
  await ready;
  state.path = "new.pdf";
  choose("out.pdf");
  assert.equal((await running).cancelled, true);
  assert.deepEqual(calls.map((call) => call.name), ["pick_save_pdf"]);
});

test("AI page plan does not apply to a replaced document", async () => {
  let finishPlan;
  let planReady;
  const ready = new Promise((resolve) => { planReady = resolve; });
  const { state, calls, context } = setup({
    invoke: (name, args) => {
      calls.push({ name, args });
      if (name === "pick_save_pdf") return "out.pdf";
      if (name === "organize_identity_plan") return new Promise((resolve) => { finishPlan = resolve; planReady(); });
      throw new Error(`Unexpected command: ${name}`);
    },
  });
  const running = context.applyPlan((plan) => plan, "title", "message", "save");
  await ready;
  state.path = "new.pdf";
  finishPlan([]);
  assert.equal(await running, null);
  assert.deepEqual(calls.map((call) => call.name), ["pick_save_pdf", "organize_identity_plan"]);
  assert.equal(calls[1].args.path, "old.pdf");
});

test("AI OCR stops when document changes during tool availability check", async () => {
  let finishStatus;
  const { state, calls, context } = setup({
    invoke: (name, args) => {
      calls.push({ name, args });
      return new Promise((resolve) => { finishStatus = resolve; });
    },
  });
  const running = context.tools.run_ocr({ language: "eng" });
  state.path = "new.pdf";
  finishStatus({ tesseract: true });
  assert.equal((await running).cancelled, true);
  assert.deepEqual(calls.map((call) => call.name), ["convert_tools_status"]);
});

test("AI does not claim success when generated PDF cannot reopen", async () => {
  const { context } = setup({ loadDocument: async () => "error" });
  assert.equal((await context.tools.add_watermark({ text: "DRAFT" })).cancelled, true);
  assert.equal(context.AI.keepThread, false);
});
