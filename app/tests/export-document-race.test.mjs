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
