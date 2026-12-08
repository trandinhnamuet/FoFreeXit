import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/features/create.js", import.meta.url)), "utf8");
const start = source.indexOf("  async function openExportDialog(fmt) {");
const end = source.indexOf("  const EXPORT_BUTTONS =", start);
assert.ok(start >= 0 && end > start, "export dialog must exist");
const exportSource = source.slice(start, end);

test("export dialog does not open after its source PDF is replaced while tools load", async () => {
  const state = { path: "old.pdf" };
  let finishTools;
  let opened = 0;
  const context = {
    state,
    hasDoc: () => true,
    EXPORTS: { txt: { fields: [] } },
    getTools: () => new Promise((resolve) => { finishTools = resolve; }),
    modal: () => { opened++; },
  };
  runInNewContext("let documentLoadSeq = 0;\n" + exportSource, context);
  const opening = context.openExportDialog("txt");
  state.path = "new.pdf";
  finishTools({});
  await opening;
  assert.equal(opened, 0);
});

test("export picker cannot run against a PDF opened after the dialog was created", async () => {
  const state = { path: "old.pdf" };
  let finishPicker;
  const calls = [];
  const listeners = new Map();
  const elements = {
    "#crCancel": { addEventListener: (name, fn) => listeners.set("cancel", fn) },
    "#crOk": { addEventListener: (name, fn) => listeners.set("ok", fn) },
  };
  const box = {
    classList: { add() {} },
    querySelector: (selector) => elements[selector] || null,
  };
  const context = {
    state,
    hasDoc: () => true,
    EXPORTS: { txt: { ext: "txt", fields: [], title: "exportTitle" } },
    FIELD_HTML: {},
    getTools: async () => ({}),
    modal: () => box,
    escapeHtml: String,
    t: (s) => s,
    wireRange() {},
    readRange: () => ({ pages: [0] }),
    closeModal() {},
    baseName: (s) => s.replace(/\.pdf$/, ""),
    invoke: (name) => {
      calls.push(name);
      if (name === "pick_save_as") return new Promise((resolve) => { finishPicker = resolve; });
      assert.fail(`unexpected command ${name}`);
    },
    run: () => assert.fail("stale export must not run"),
  };
  runInNewContext("let documentLoadSeq = 0;\n" + exportSource, context);
  await context.openExportDialog("txt");
  const exporting = listeners.get("ok")();
  state.path = "new.pdf";
  finishPicker("output.txt");
  await exporting;
  assert.deepEqual(calls, ["pick_save_as"]);
});

test("OCR picker cannot process a PDF opened after the OCR dialog was created", async () => {
  const state = { path: "old.pdf" };
  let finishPicker;
  const listeners = new Map();
  const fields = {
    "#crCancel": { addEventListener() {} },
    "#crOk": { addEventListener: (_name, fn) => listeners.set("ok", fn) },
    "#crLang": { value: "eng" },
    "#crSkip": { checked: true },
    "#crPre": { checked: true },
  };
  const context = {
    state,
    hasDoc: () => true,
    modal: () => ({ classList: { add() {} }, querySelector: (s) => fields[s] }),
    $: () => ({ value: "eng" }),
    t: (s) => s,
    escapeHtml: String,
    langOptions: () => "",
    rangeHtml: () => "",
    wireRange() {},
    readRange: () => ({ pages: [0] }),
    closeModal() {},
    baseName: (s) => s.replace(/\.pdf$/, ""),
    pickSavePdf: () => new Promise((resolve) => { finishPicker = resolve; }),
    run: () => assert.fail("stale OCR must not run"),
  };
  const ocrStart = source.indexOf("  async function openOcrDialog() {");
  const ocrEnd = source.indexOf("  async function ocrImage() {", ocrStart);
  assert.ok(ocrStart >= 0 && ocrEnd > ocrStart);
  runInNewContext("let documentLoadSeq = 0;\n" + source.slice(ocrStart, ocrEnd), context);
  await context.openOcrDialog();
  const processing = listeners.get("ok")();
  state.path = "new.pdf";
  finishPicker("output.pdf");
  await processing;
});

test("cancelled result opening preserves the current document status", async () => {
  const status = { textContent: "" };
  const context = {
    window: { Shell: null },
    say: (message) => { status.textContent = message; },
    $: () => status,
    loadDocument: async () => { status.textContent = "new document"; return "cancelled"; },
    clearHint: () => assert.fail("cancelled opening must preserve the current hint"),
  };
  const resultStart = source.indexOf("  async function openResult(path, msg) {");
  const resultEnd = source.indexOf("  async function pickSavePdf(name) {", resultStart);
  assert.ok(resultStart >= 0 && resultEnd > resultStart);
  runInNewContext(source.slice(resultStart, resultEnd), context);
  await context.openResult("old-output.pdf", "old result");
  assert.equal(status.textContent, "new document");
});
