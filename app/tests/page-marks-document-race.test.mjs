import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/features/pagex.js", import.meta.url)), "utf8");
function block(marker, next) {
  const start = source.indexOf(marker);
  const end = source.indexOf(next, start);
  assert.ok(start >= 0 && end > start, `${marker} must exist`);
  return source.slice(start, end);
}

test("old page mark scan cannot start removal on a newly opened PDF", async () => {
  const state = { path: "old.pdf", organizeMode: false, pages: [{}] };
  let finishScan;
  let confirms = 0;
  const calls = [];
  const context = {
    state,
    status() {},
    t: (s) => s,
    invoke: (name, args) => {
      calls.push([name, args]);
      if (name === "pagex_marks_scan") return new Promise((resolve) => { finishScan = resolve; });
      assert.fail(`unexpected command ${name}`);
    },
    confirmUnsavedAnnots: () => { confirms++; return true; },
  };
  const code = block("  async function baseInput() {", "\n  // ---------- menu") +
    block("  const COUNT_FIELD =", "\n  // ---------- Nhân bản");
  runInNewContext("let documentLoadSeq = 0;\n" + code, context);
  const removing = context.removeMarks("watermark");
  await Promise.resolve();
  state.path = "new.pdf";
  finishScan({ watermark: 1 });
  await removing;
  assert.equal(confirms, 0);
  assert.equal(calls.length, 1);
  assert.equal(calls[0][1].input, "old.pdf");
});

test("stamp dialog cannot apply its old PDF after the save picker", async () => {
  const state = { path: "old.pdf" };
  let finishPicker;
  let applies = 0;
  const context = {
    state,
    invoke: () => new Promise((resolve) => { finishPicker = resolve; }),
    closeModal() {},
  };
  const code = block("  async function applyAndOpen(box, run, doneMsg, source) {", "\n  //");
  runInNewContext("let documentLoadSeq = 0;\n" + code, context);
  const applying = context.applyAndOpen({}, () => { applies++; }, () => "done", { path: "old.pdf", seq: 0 });
  state.path = "new.pdf";
  finishPicker("output.pdf");
  await applying;
  assert.equal(applies, 0);
});

test("page mark save does not report success when its output cannot be reopened", async () => {
  const state = { path: "old.pdf" };
  const messages = [];
  const button = { disabled: false };
  const context = {
    state,
    invoke: async () => "output.pdf",
    t: (key) => key,
    status: (message) => messages.push(message),
    closeModal() {},
    loadDocument: async () => "error",
  };
  runInNewContext("let documentLoadSeq = 0;\n" + block("  async function applyAndOpen(box, run, doneMsg, source) {", "\n  //"), context);
  await context.applyAndOpen({ querySelector: () => button }, async () => {}, () => "saved", { path: "old.pdf", seq: 0 });
  assert.equal(messages.includes("saved"), false);
});

test("a confirmation for an old PDF cannot open a page mark dialog on a new PDF", async () => {
  const state = { path: "old.pdf" };
  let finishConfirm;
  let opened = 0;
  const context = {
    state,
    confirmUnsavedAnnots: () => new Promise((resolve) => { finishConfirm = resolve; }),
    openStampDialog: () => { opened++; },
  };
  const code = block("  async function openAddDialog(kind, update) {", "\n  //");
  runInNewContext("let documentLoadSeq = 0;\n" + code, context);
  const opening = context.openAddDialog("watermark", false);
  state.path = "new.pdf";
  finishConfirm(true);
  await opening;
  assert.equal(opened, 0);
});

test("Bates preview cannot open after its source PDF changes", async () => {
  const state = { path: "old.pdf", origPath: "old.pdf" };
  let finishBase;
  let previews = 0;
  const fields = new Map();
  const q = (selector) => {
    if (!fields.has(selector)) fields.set(selector, { innerHTML: "", style: {}, addEventListener() {} });
    return fields.get(selector);
  };
  const context = {
    state,
    BATES_DEF: {},
    SLOTS: [["left", "left"]],
    loadPrefs: () => ({ color: [0, 0, 0], nameSuffix: "" }),
    t: (key) => key,
    shortName: String,
    escapeHtml: String, escAttr: String,
    textAndMarginSection: () => "",
    previewPane: () => "",
    openModal: () => ({ querySelector: q }),
    closeModal() {},
    bindUnit() {}, bindColor() {}, applyIcons() {}, applyI18n() {},
    baseInput: () => new Promise((resolve) => { finishBase = resolve; }),
    livePreview: () => { previews++; },
  };
  const code = block("  async function openBatesDialog(update) {", "  // ---------- Gỡ");
  runInNewContext("let documentLoadSeq = 0;\n" + code, context);
  const opening = context.openBatesDialog(false);
  state.path = "new.pdf";
  finishBase({ path: "old.pdf", pageCount: 1 });
  await opening;
  assert.equal(previews, 0);
});

test("Bates save picker cannot apply numbering to a newly opened PDF", async () => {
  const state = { path: "old.pdf", origPath: "old.pdf" };
  const listeners = new Map();
  const fields = new Map();
  const q = (selector) => {
    if (!fields.has(selector)) fields.set(selector, {
      value: selector === "#pmSlot" ? "left" : selector === "#pmDigits" ? "6" : "1",
      textContent: "", innerHTML: "", style: {}, checked: false,
      addEventListener: (event, fn) => listeners.set(`${selector}:${event}`, fn),
    });
    return fields.get(selector);
  };
  let finishPicker;
  const calls = [];
  const context = {
    state,
    BATES_DEF: {}, SLOTS: [["left", "left"]],
    loadPrefs: () => ({ color: [0, 0, 0], nameSuffix: "" }),
    savePrefs() {},
    t: (key) => key, shortName: String, escapeHtml: String, escAttr: String,
    textAndMarginSection: () => "", previewPane: () => "",
    openModal: () => ({ querySelector: q }),
    bindUnit() {}, bindColor() {}, applyIcons() {}, applyI18n() {},
    baseInput: async () => ({ path: "old.pdf", pageCount: 1 }),
    livePreview() {},
    num: (_box, id) => Number(q(`#${id}`).value),
    readTextAndMargins: () => ({}), textAndMarginPrefs: () => ({}),
    closeModal() {},
    invoke: (name) => {
      calls.push(name);
      if (name === "pick_save_pdf") return new Promise((resolve) => { finishPicker = resolve; });
      assert.fail(`unexpected command ${name}`);
    },
  };
  runInNewContext("let documentLoadSeq = 0;\n" + block("  async function openBatesDialog(update) {", "  // ---------- Gỡ"), context);
  await context.openBatesDialog(false);
  const applying = listeners.get("#pmOk:click")();
  state.path = "new.pdf";
  finishPicker("numbered.pdf");
  await applying;
  assert.deepEqual(calls, ["pick_save_pdf"]);
});
