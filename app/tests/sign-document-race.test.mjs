import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/features/signx.js", import.meta.url)), "utf8");
const start = source.indexOf("  async function openSign() {");
const end = source.indexOf("\n  function openDigitalSignDialog", start);
assert.ok(start >= 0 && end > start, "digital sign entry must exist");
const openSignSource = source.slice(start, end);

test("signature fields from a previous PDF cannot start a signing dialog", async () => {
  const state = { path: "old.pdf", editMode: false };
  let finishList;
  let opened = 0;
  let drawn = 0;
  const inputs = [];
  const context = {
    state,
    needDoc: () => true,
    invoke: (_name, { input }) => {
      inputs.push(input);
      return new Promise((resolve) => { finishList = resolve; });
    },
    openDigitalSignDialog: () => { opened++; },
    startSigDraw: () => { drawn++; },
  };
  runInNewContext("let documentLoadSeq = 0;\n" + openSignSource, context);
  const opening = context.openSign();
  state.path = "new.pdf";
  finishList([{ name: "old field", signed: false }]);
  await opening;
  assert.deepEqual(inputs, ["old.pdf"]);
  assert.equal(opened, 0);
  assert.equal(drawn, 0);
});

test("fill and sign cannot apply old marks to a PDF opened during the save picker", async () => {
  const fs = { items: [{ kind: "text", page: 0, x: 10, top: 10, text: "old", fontSize: 12 }], sel: null, undo: [] };
  const state = { path: "old.pdf", sigCount: 0, pages: [{ heightPt: 800 }] };
  let finishPicker;
  const calls = [];
  const context = {
    state,
    fs,
    needDoc: () => true,
    invoke: (name) => {
      calls.push(name);
      if (name === "pick_save_pdf") return new Promise((resolve) => { finishPicker = resolve; });
      assert.fail(`unexpected command ${name}`);
    },
  };
  const fsStart = source.indexOf("  async function fsApply() {");
  const fsEnd = source.indexOf("\n  //", fsStart);
  assert.ok(fsStart >= 0 && fsEnd > fsStart);
  runInNewContext("let documentLoadSeq = 0;\n" + source.slice(fsStart, fsEnd), context);
  const applying = context.fsApply();
  state.path = "new.pdf";
  finishPicker("signed.pdf");
  await applying;
  assert.deepEqual(calls, ["pick_save_pdf"]);
  assert.equal(fs.items.length, 1);
});

test("fill and sign keeps unsaved marks when the saved PDF cannot be reopened", async () => {
  const fs = { items: [{ kind: "text", page: 0, x: 10, top: 10, text: "draft", fontSize: 12 }], sel: null, undo: [] };
  const state = { path: "old.pdf", sigCount: 0, pages: [{ heightPt: 800 }] };
  const messages = [];
  const context = {
    state, fs,
    needDoc: () => true,
    t: (key) => key,
    status: (message) => messages.push(message),
    shortName: String,
    invoke: (name) => Promise.resolve(name === "pick_save_pdf" ? "saved.pdf" : 1),
    loadDocument: async () => "error",
  };
  const fsStart = source.indexOf("  async function fsApply() {");
  const fsEnd = source.indexOf("\n  //", fsStart);
  assert.ok(fsStart >= 0 && fsEnd > fsStart);
  runInNewContext("let documentLoadSeq = 0;\n" + source.slice(fsStart, fsEnd), context);
  await context.fsApply();
  assert.equal(fs.items.length, 1);
  assert.equal(messages.includes("sx.fsDone"), false);
});

test("signature verification from an earlier load of the same PDF is ignored", async () => {
  const state = { path: "same.pdf", sigCount: 0 };
  let finishVerify;
  let dialogs = 0;
  const context = {
    state,
    invoke: () => new Promise((resolve) => { finishVerify = resolve; }),
    openModal: () => { dialogs++; },
  };
  const start = source.indexOf("  async function verifyPanel(pathOverride) {");
  const end = source.indexOf("  // Mở tài liệu có chữ ký", start);
  assert.ok(start >= 0 && end > start);
  runInNewContext("let documentLoadSeq = 0;\n" + source.slice(start, end) + "\nglobalThis.bumpLoad = () => documentLoadSeq++;", context);
  const verifying = context.verifyPanel();
  context.bumpLoad();
  finishVerify([{ intact: true }]);
  await verifying;
  assert.equal(dialogs, 0);
});

test("fill and sign clear confirmation cannot erase marks on a new PDF", async () => {
  const state = { path: "old.pdf" };
  const fs = { items: [{ kind: "text" }], sel: 1 };
  let finishConfirm;
  let onClick;
  let snapshots = 0;
  const context = {
    state, fs,
    $: () => ({ addEventListener: (_event, fn) => { onClick = fn; } }),
    t: (key) => key,
    confirmModal: () => new Promise((resolve) => { finishConfirm = resolve; }),
    fsSnapshot: () => { snapshots++; },
  };
  const start = source.indexOf('  $("fsClear").addEventListener("click", async () => {');
  const end = source.indexOf("\n  });", start);
  assert.ok(start >= 0 && end > start);
  runInNewContext("let documentLoadSeq = 0;\n" + source.slice(start, end + "\n  });".length), context);
  const clearing = onClick();
  state.path = "new.pdf";
  finishConfirm(true);
  await clearing;
  assert.equal(fs.items.length, 1);
  assert.equal(snapshots, 0);
});
