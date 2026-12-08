import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

function sourceOf(file) {
  return readFileSync(fileURLToPath(new URL(`../src/features/${file}`, import.meta.url)), "utf8");
}
function block(source, name) {
  const start = source.indexOf(`  async function ${name}() {`);
  const end = /\r?\n  }\r?\n/.exec(source.slice(start));
  assert.ok(start >= 0 && end, `${name} must exist`);
  return source.slice(start, start + end.index + end[0].indexOf("}") + 1);
}

const annotSource = sourceOf("annot.js");
const bookmarkSource = sourceOf("bookmarks.js");

function annotationContext(invoke) {
  const state = { path: "old.pdf", annotSpecs: [{ ext: false, kind: "highlight" }], annotExisting: [] };
  const status = { textContent: "" };
  return {
    state,
    status,
    context: {
      state,
      X: { author: "Test" },
      finishEditing() {}, cancelDraft() {},
      pendingPayload: () => ({ specs: [{ pageIndex: 0 }], shapes: [], updates: [], deletes: [], replies: [], n: state.annotSpecs.length }),
      invoke,
      $: () => status,
      t: (key) => key,
      pdfDateNow: () => "today",
      shortName: String,
    },
  };
}

test("annotation save picker cannot apply old notes to a new PDF", async () => {
  let finishPicker;
  const calls = [];
  const h = annotationContext((name) => {
    calls.push(name);
    if (name === "pick_save_pdf") return new Promise((resolve) => { finishPicker = resolve; });
    assert.fail(`unexpected command ${name}`);
  });
  runInNewContext("let documentLoadSeq = 0;\n" + block(annotSource, "save"), h.context);
  const saving = h.context.save();
  h.state.path = "new.pdf";
  finishPicker("saved.pdf");
  await saving;
  assert.deepEqual(calls, ["pick_save_pdf"]);
  assert.equal(h.state.annotSpecs.length, 1);
});

test("failed reopening after annotation save preserves unsaved notes", async () => {
  const h = annotationContext((name) => Promise.resolve(name === "pick_save_pdf" ? "saved.pdf" : undefined));
  h.context.loadDocument = async () => "error";
  runInNewContext("let documentLoadSeq = 0;\n" + block(annotSource, "save"), h.context);
  await h.context.save();
  assert.equal(h.state.annotSpecs.length, 1);
  assert.notEqual(h.status.textContent, "annot.saved");
});

test("bookmark save picker cannot apply an old tree to a new PDF", async () => {
  const state = { path: "old.pdf", annotSpecs: [] };
  let finishPicker;
  const calls = [];
  const context = {
    state,
    isDirty: () => true,
    invoke: (name) => {
      calls.push(name);
      if (name === "pick_save_pdf") return new Promise((resolve) => { finishPicker = resolve; });
      assert.fail(`unexpected command ${name}`);
    },
  };
  runInNewContext("let documentLoadSeq = 0;\n" + block(bookmarkSource, "save"), context);
  const saving = context.save();
  state.path = "new.pdf";
  finishPicker("saved.pdf");
  await saving;
  assert.deepEqual(calls, ["pick_save_pdf"]);
});

test("failed reopening after bookmark save keeps the current bookmark edits", async () => {
  const state = { path: "old.pdf", annotSpecs: [] };
  const bm = { path: "old.pdf", docTok: 1, tree: [], linkAdd: [], linkRemove: new Set() };
  const status = { textContent: "" };
  const context = {
    state, bm,
    isDirty: () => true,
    treeDirty: () => true,
    strip: () => [],
    $: () => status,
    t: (key) => key,
    shortName: String,
    invoke: (name) => Promise.resolve(name === "pick_save_pdf" ? "saved.pdf" : undefined),
    loadDocument: async () => "error",
  };
  runInNewContext("let documentLoadSeq = 0;\n" + block(bookmarkSource, "save"), context);
  await context.save();
  assert.equal(bm.path, "old.pdf");
  assert.notEqual(status.textContent, "bm.saved");
});

test("bookmark discard confirmation cannot erase edits in a new PDF", async () => {
  const state = { path: "old.pdf" };
  let finishConfirm;
  let changes = 0;
  const context = {
    state,
    isDirty: () => true,
    t: (key) => key,
    confirmModal: () => new Promise((resolve) => { finishConfirm = resolve; }),
    change: () => { changes++; },
  };
  runInNewContext("let documentLoadSeq = 0;\n" + block(bookmarkSource, "discard"), context);
  const discarding = context.discard();
  state.path = "new.pdf";
  finishConfirm(true);
  await discarding;
  assert.equal(changes, 0);
});

test("split dialog cannot split a PDF opened after the dialog was created", async () => {
  const state = { path: "old.pdf", origPath: "old.pdf", pages: [{}, {}] };
  const listeners = new Map();
  const fields = new Map();
  const q = (selector) => {
    if (!fields.has(selector)) fields.set(selector, {
      value: selector.includes("splMode") ? "count" : selector === "#splCount" ? "1" : "",
      textContent: "",
      addEventListener: (name, fn) => listeners.set(`${selector}:${name}`, fn),
    });
    return fields.get(selector);
  };
  let invoked = 0;
  let closed = 0;
  const context = {
    window: {}, state,
    bm: { tree: [] },
    shortName: String,
    dirOf: () => "outdir",
    escapeHtml: String,
    t: (key) => key,
    openModal: () => ({ querySelector: q, querySelectorAll: () => [] }),
    treeDirty: () => false,
    closeModal: () => { closed++; },
    invoke: () => { invoked++; return Promise.resolve(); },
  };
  const start = bookmarkSource.indexOf("  window.openSplitDialogEx = function () {");
  const end = /\r?\n  };\r?\n/.exec(bookmarkSource.slice(start));
  assert.ok(start >= 0 && end);
  const splitSource = bookmarkSource.slice(start, start + end.index + end[0].indexOf("};") + 2);
  runInNewContext("let documentLoadSeq = 0;\n" + splitSource, context);
  context.window.openSplitDialogEx();
  state.path = "new.pdf";
  await listeners.get("#splOk:click")();
  assert.equal(invoked, 0);
  assert.equal(closed, 1);
});
