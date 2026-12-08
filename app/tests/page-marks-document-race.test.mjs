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
