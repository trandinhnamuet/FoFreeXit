// "Lưu thành…" mở hộp thoại hệ điều hành; JS vẫn chạy phía sau. Nếu trong lúc
// đó một tài liệu khác được nạp, thao tác lưu đọc state.path SAU hộp thoại sẽ
// áp dụng lên tài liệu KHÁC với cái người dùng định lưu rồi nạp kết quả đè lên.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/main.js", import.meta.url)), "utf8");
function fn(name) {
  let s = source.indexOf("\nasync function " + name + "(");
  if (s < 0) s = source.indexOf("\nfunction " + name + "(");
  assert.ok(s >= 0, "không thấy hàm " + name);
  s += 1;
  const close = /\r?\n}\r?\n/.exec(source.slice(s));
  return source.slice(s, s + close.index + close[0].length);
}
const helpers = fn("docSnap") + fn("docSnapStale");

// [hàm, lệnh áp dụng, state bổ sung]
const CASES = [
  ["orgSaveChanges", "organize_apply", { pagePlan: [] }],
  ["saveEdits", "edit_apply", { editBase: "a.pdf", editPage: 0 }],
  ["flattenFormAction", "form_flatten", {}],
  ["importFormFdf", "form_import_fdf", {}],
  ["applyRedactions", "redact_apply_styled", { redactMarks: [{ page: 0, rect: { left: 0, bottom: 0, right: 1, top: 1 } }] }],
  ["stripMetadataAction", "security_strip_metadata", {}],
  ["optimizeSaveAction", "security_optimize", {}],
];

function harness(name, extra) {
  const calls = [];
  const gates = {};
  const status = { textContent: "" };
  const context = {
    documentLoadSeq: 1,
    state: { path: "a.pdf", redactMarks: [], ...extra },
    $: () => status,
    t: (k) => k, shortName: (p) => p,
    invoke: (cmd) => {
      calls.push(cmd);
      if (cmd.startsWith("pick_")) return new Promise((res) => { gates[cmd] = res; });
      return Promise.resolve(1);
    },
    loadDocument: (p) => { calls.push("loadDocument:" + p); },
    exitEditMode() {}, exitOrganizeMode() {}, clearRedactMarks() {}, setTool() {}, actionMsg() {},
    window: {}, console,
  };
  runInNewContext(helpers + "\n" + fn(name), context);
  return { context, calls, gates, status };
}
const settle = () => new Promise(setImmediate);

for (const [name, applyCmd, extra] of CASES) {
  test(`${name}: a document opened during the save picker is not modified or replaced`, async () => {
    const h = harness(name, extra);
    const run = h.context[name]();
    await settle();
    if (h.gates.pick_fdf) { h.gates.pick_fdf("x.fdf"); await settle(); }
    h.context.state.path = "b.pdf"; // tài liệu khác được nạp trong lúc hộp thoại mở
    h.context.documentLoadSeq = 2;
    h.gates.pick_save_pdf("out.pdf");
    await run;
    assert.ok(!h.calls.includes(applyCmd), "không được áp dụng lên tài liệu mới: " + h.calls.join(","));
    assert.ok(!h.calls.some((c) => c.startsWith("loadDocument")));
    assert.equal(h.status.textContent, "shell.docChangedDuringSave");
  });

  test(`${name}: unchanged document still saves`, async () => {
    const h = harness(name, extra);
    const run = h.context[name]();
    await settle();
    if (h.gates.pick_fdf) { h.gates.pick_fdf("x.fdf"); await settle(); }
    h.gates.pick_save_pdf("out.pdf");
    await run;
    assert.ok(h.calls.includes(applyCmd), h.calls.join(","));
  });

  test(`${name}: re-opening the same path (new load) also counts as a different document`, async () => {
    const h = harness(name, extra);
    const run = h.context[name]();
    await settle();
    if (h.gates.pick_fdf) { h.gates.pick_fdf("x.fdf"); await settle(); }
    h.context.documentLoadSeq = 2; // cùng đường dẫn nhưng đã nạp lại (vd. sau khi lưu chú thích)
    h.gates.pick_save_pdf("out.pdf");
    await run;
    assert.ok(!h.calls.includes(applyCmd));
  });
}
