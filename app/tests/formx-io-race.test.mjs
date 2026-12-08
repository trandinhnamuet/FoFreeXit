import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/features/formx.js", import.meta.url)), "utf8");
function functionSource(name) {
  const start = source.indexOf(`  async function ${name}(`);
  const end = /\r?\n  }\r?\n/.exec(source.slice(start));
  assert.ok(start >= 0 && end, `${name} must exist`);
  return source.slice(start, start + end.index + end[0].indexOf("}") + 1);
}

test("imported form values cannot enter a newly opened PDF", async () => {
  const state = { path: "old.pdf" };
  const FX = { widgets: [{ name: "field", readOnly: false, kind: "text" }] };
  let finishRead;
  let pendingWrites = 0;
  const context = {
    state, FX,
    invoke: (name) => name === "formx_pick_import" ? Promise.resolve("data.xml") : new Promise((resolve) => { finishRead = resolve; }),
    setPending: () => { pendingWrites++; },
  };
  runInNewContext("let documentLoadSeq = 0;\n" + functionSource("importData"), context);
  const importing = context.importData("xml");
  await new Promise(setImmediate);
  state.path = "new.pdf";
  finishRead([["field", "old value", []]]);
  await importing;
  assert.equal(pendingWrites, 0);
});

test("form data export uses its original PDF and cleans up the temporary copy", async () => {
  const state = { path: "old.pdf" };
  const FX = { path: "old.pdf", pending: new Map([["field", { value: "draft" }]]) };
  const calls = [];
  const context = {
    state, FX,
    shortName: String,
    tempFilePath: async (name) => `temp/${name}`,
    fillsArr: () => [{ name: "field", value: "draft", values: [] }],
    t: (key) => key,
    actionMsg() {},
    invoke: (name, args) => {
      calls.push([name, args]);
      if (name === "formx_pick_export") return Promise.resolve("data.xml");
      return Promise.resolve();
    },
  };
  runInNewContext("let documentLoadSeq = 0;\n" + functionSource("exportData"), context);
  await context.exportData("xml");
  const apply = calls.find(([name]) => name === "formx_apply");
  const cleanup = calls.find(([name]) => name === "edit_cleanup");
  assert.equal(apply[1].input, "old.pdf");
  assert.match(apply[1].output, /ff_edit_fx_export_/);
  assert.equal(cleanup[1].paths[0], apply[1].output);
});

test("form save cannot apply old edits to a PDF opened during the save picker", async () => {
  const state = { path: "old.pdf" };
  const FX = { dirtyCount: () => 1, widgets: [], edits: new Map(), creates: [], pending: new Map() };
  const document = { activeElement: null, querySelectorAll: () => [] };
  let finishPicker;
  const calls = [];
  const context = {
    state, FX, document,
    $: () => ({ textContent: "" }),
    invoke: (name) => {
      calls.push(name);
      if (name === "pick_save_pdf") return new Promise((resolve) => { finishPicker = resolve; });
      assert.fail(`unexpected command ${name}`);
    },
  };
  runInNewContext("let documentLoadSeq = 0;\n" + functionSource("save"), context);
  const saving = context.save();
  state.path = "new.pdf";
  finishPicker("saved.pdf");
  await saving;
  assert.deepEqual(calls, ["pick_save_pdf"]);
});

test("reset confirmation for an old PDF cannot change values in a new PDF", async () => {
  const state = { path: "old.pdf" };
  const FX = { widgets: [{ name: "field", kind: "text", readOnly: false, defaultValue: "old" }] };
  let finishConfirm;
  let writes = 0;
  const context = {
    state, FX,
    t: (key) => key,
    confirmModal: () => new Promise((resolve) => { finishConfirm = resolve; }),
    setPending: () => { writes++; },
  };
  runInNewContext("let documentLoadSeq = 0;\n" + functionSource("resetValues"), context);
  const resetting = context.resetValues("reset");
  state.path = "new.pdf";
  finishConfirm(true);
  await resetting;
  assert.equal(writes, 0);
});
