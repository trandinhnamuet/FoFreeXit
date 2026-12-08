import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/features/compare.js", import.meta.url)), "utf8");

function section(startText, endText) {
  const start = source.indexOf(startText);
  const end = source.indexOf(endText, start);
  assert.ok(start >= 0 && end > start, `${startText} must exist`);
  return source.slice(start, end);
}

test("older page count cannot replace the count of a newly selected compare file", async () => {
  const files = { old: { path: "first.pdf", count: null } };
  const element = { textContent: "", title: "", classList: { add() {}, remove() {} } };
  const pending = new Map();
  const context = {
    files,
    q: () => element,
    err: { textContent: "" },
    t: (key, { n } = {}) => `${key}:${n}`,
    shortName: (s) => s,
    pageCountOf: (path) => new Promise((resolve) => pending.set(path, resolve)),
  };
  const code = section("    async function refreshFile(side) {", "    const pick = async (side) => {");
  runInNewContext(code, context);
  const first = context.refreshFile("old");
  files.old.path = "second.pdf";
  const second = context.refreshFile("old");
  pending.get("second.pdf")(7);
  await second;
  pending.get("first.pdf")(3);
  await first;
  assert.equal(files.old.count, 7);
  assert.match(element.textContent, /second\.pdf/);
});

test("closing compare discards a late result and leaves the dialog usable", async () => {
  const nodes = new Map();
  const get = (id) => {
    if (!nodes.has(id)) {
      const classes = new Set();
      nodes.set(id, {
        classList: {
          add: (name) => classes.add(name),
          remove: (name) => classes.delete(name),
          contains: (name) => classes.has(name),
          toggle: (name, on) => on ? classes.add(name) : classes.delete(name),
        },
        style: {}, textContent: "", innerHTML: "", title: "",
      });
    }
    return nodes.get(id);
  };
  const cmp = { runSeq: 0, running: false, gen: 0, queue: [], obs: null, res: null };
  let finishCompare;
  let built = 0;
  const context = {
    cmp,
    stage: get("compareStage"),
    $: get,
    document: { body: { classList: get("body").classList } },
    window: { __TAURI__: null },
    showStage: () => true,
    setBusy() {},
    shortName: String,
    t: (s) => s,
    KINDS: ["replaced"],
    invoke: (name) => name === "compare_cancel" ? Promise.resolve() : new Promise((resolve) => { finishCompare = resolve; }),
    buildAll: () => { built++; },
  };
  const code = section("  function closeStage() {", "  // ---------------- Chạy so sánh") +
    section("  async function runCompare(oldPath, newPath, opts) {", "  function pageSize(side, idx) {");
  runInNewContext(code, context);
  const running = context.runCompare("old.pdf", "new.pdf", { mode: "text" });
  await Promise.resolve();
  context.closeStage();
  finishCompare({ summary: { total: 0 }, changes: [], elapsedMs: 1 });
  await running;
  assert.equal(built, 0);
  assert.equal(cmp.res, null);
  assert.equal(cmp.running, false);
});

test("a report picker from a closed comparison cannot export a later result", async () => {
  const cmp = { runSeq: 1, running: false, res: { changes: [] }, newPath: "new.pdf" };
  let finishPicker;
  const calls = [];
  const context = {
    cmp,
    stage: { classList: { contains: () => false } },
    shortName: String,
    t: (key) => key,
    invoke: (name) => {
      calls.push(name);
      if (name === "pick_save_as") return new Promise((resolve) => { finishPicker = resolve; });
      assert.fail(`unexpected command ${name}`);
    },
  };
  const code = section("  async function exportReport() {", "  // ---------------- Sự kiện");
  runInNewContext(code, context);
  const exporting = context.exportReport();
  cmp.runSeq++;
  finishPicker("report.pdf");
  await exporting;
  assert.deepEqual(calls, ["pick_save_as"]);
});

test("report export keeps comparison busy until the report finishes", async () => {
  const cmp = { runSeq: 1, running: false, exporting: false, res: {}, oldPath: "old.pdf", newPath: "new.pdf" };
  let finishReport;
  const nodes = new Map();
  const context = {
    cmp,
    stage: { classList: { contains: () => false } },
    $: (id) => {
      if (!nodes.has(id)) nodes.set(id, { disabled: false, textContent: "" });
      return nodes.get(id);
    },
    t: (key) => key,
    kindLabel: (key) => key,
    shortName: String,
    I18N: { lang: "en" },
    invoke: (name) => {
      if (name === "pick_save_as") return Promise.resolve("report.pdf");
      if (name === "compare_export_report") return new Promise((resolve) => { finishReport = resolve; });
      assert.fail(`unexpected command ${name}`);
    },
    confirmModal: async () => false,
  };
  runInNewContext(section("  async function exportReport() {", "  // ---------------- Sự kiện"), context);
  const exporting = context.exportReport();
  await new Promise(setImmediate);
  assert.equal(typeof finishReport, "function");
  assert.equal(cmp.exporting, true);
  assert.equal(nodes.get("cmpExport").disabled, true);
  finishReport({ annotations: 0 });
  await exporting;
  assert.equal(cmp.exporting, false);
  assert.equal(nodes.get("cmpExport").disabled, false);
});
