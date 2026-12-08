import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/features/docsec.js", import.meta.url)), "utf8");
const start = source.indexOf("  const Attach = (() => {");
const end = source.indexOf("  })();", start);
assert.ok(start >= 0 && end > start, "attachment sidebar must exist");
const attachSource = source.slice(start, end + "  })();".length);

test("slow attachment list cannot replace the list of a newer document", async () => {
  const state = { path: "old.pdf" };
  const pending = new Map();
  const panel = { innerHTML: "" };
  const tab = { classList: { toggle() {} }, dataset: {} };
  const context = {
    state,
    $: (id) => id === "attachments" ? panel : tab,
    invoke: (_name, { input }) => new Promise((resolve) => pending.set(input, resolve)),
    esc: String,
    t: (key) => key,
    fmtSize: () => "1 KB",
    applyIcons() {},
    console,
  };
  runInNewContext("let documentLoadSeq = 0;\n" + attachSource + "\nglobalThis.Attach = Attach; globalThis.bumpLoad = () => documentLoadSeq++;", context);
  const oldLoad = context.Attach.reload();
  state.path = "new.pdf";
  context.bumpLoad();
  const newLoad = context.Attach.reload();
  pending.get("new.pdf")([{ key: "new", fileName: "new.txt", size: 100, pageIndex: null }]);
  await newLoad;
  pending.get("old.pdf")([{ key: "old", fileName: "old.txt", size: 100, pageIndex: null }]);
  await oldLoad;
  assert.match(panel.innerHTML, /new\.txt/);
  assert.doesNotMatch(panel.innerHTML, /old\.txt/);
});

test("failed reopening after attachment save preserves pending changes", async () => {
  const state = { path: "old.pdf" };
  const messages = [];
  const calls = [];
  const context = {
    state,
    dirty: () => true,
    invoke: (name) => {
      calls.push(name);
      return Promise.resolve(name === "pick_save_pdf" ? "saved.pdf" : undefined);
    },
    loadDocument: async () => "error",
    t: (key) => key,
    status: (message) => messages.push(message),
    shortName: String,
  };
  const start = source.indexOf("    async function commit() {");
  const end = source.indexOf("    async function discard() {", start);
  assert.ok(start >= 0 && end > start);
  runInNewContext("let documentLoadSeq = 0; let ops = [{ op: 'delete', key: 'attachment-1' }];\n" +
    source.slice(start, end) + "\nglobalThis.getOps = () => ops;", context);
  await context.commit();
  assert.equal(context.getOps().length, 1);
  assert.equal(messages.includes("ds.atCommitted"), false);
  assert.deepEqual(calls, ["pick_save_pdf", "attach_apply"]);
});
