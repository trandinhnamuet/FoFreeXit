// shell.js không được dùng confirm() gốc của trình duyệt: nó chặn cả WebView
// (E2E treo, cửa sổ Tauri đứng hình) và trông lệch tông với ứng dụng. Mọi lời
// hỏi "bỏ thay đổi chưa lưu?" phải đi qua confirmModal của main.js và trả
// Promise; người gọi phải await.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const read = (rel) => readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
const shell = read("../src/shell.js");

test("no native confirm()/alert()/prompt() anywhere in app/src JS", () => {
  for (const f of ["../src/shell.js", "../src/shell-extras.js", "../src/main.js",
    "../src/features/ai.js", "../src/features/compare.js", "../src/features/create.js",
    "../src/features/bookmarks.js", "../src/features/docsec.js", "../src/features/formx.js",
    "../src/features/pagex.js", "../src/features/signx.js", "../src/features/annot.js",
    "../src/features/editx.js"]) {
    const code = read(f).split(/\r?\n/).filter((l) => !/^\s*\/\//.test(l)).join("\n");
    assert.ok(!/(^|[^.\w])(confirm|alert|prompt)\(/.test(code.replace(/\.(prompt)\(/g, "")), f + " còn dùng hộp thoại gốc");
  }
});

// Cắt đúng đoạn đang test khỏi IIFE của shell.js.
const a = shell.indexOf("const MODE_OF");
const b = shell.indexOf("// Chế độ bị bật/tắt từ nơi khác");
assert.ok(a >= 0 && b > a, "không tìm thấy đoạn router tab trong shell.js");
const routerSource = shell.slice(a, b);
const g0 = shell.indexOf("let guardBypass");
const g1 = shell.indexOf('$("openBtn").addEventListener("click", guardLoad, true);');
assert.ok(g0 >= 0 && g1 > g0, "không tìm thấy guardLoad trong shell.js");
const guardSource = shell.slice(g0, g1);

function harness({ dirty = false, answer = true, editMode = false } = {}) {
  const asked = [];
  const clicked = [];
  const state = {
    editMode, editUndo: dirty ? [1] : [], editPending: 0, editBase: null, path: "a.pdf",
    annotSpecs: [], redactMarks: [], pages: [], pagePlan: null, organizeMode: false,
    formMode: false, convMode: false, secMode: false, tool: null,
  };
  const el = () => ({ disabled: false, click() {}, classList: { add() {}, remove() {}, toggle() {}, contains: () => false } });
  const context = {
    state, window: {},
    t: (k, v) => k + (v && v.list ? ":" + v.list : ""),
    $: () => el(),
    confirmModal: (title, msg, ok) => { asked.push({ title, msg, ok }); return Promise.resolve(answer); },
    document: { querySelectorAll: () => [] },
    setTool() {}, mirrorHint() {},
    planIsDirty: () => false,
  };
  const wrap = `${routerSource}\n${guardSource}\n({ confirmDiscardEdits, confirmDiscardChanges, setTab, guardLoad, dirtyParts, get current() { return current; } })`;
  const api = runInNewContext(wrap, context);
  return { api, asked, state, clicked };
}
const settle = () => new Promise(setImmediate);

test("confirmDiscardChanges resolves true without asking when nothing is dirty", async () => {
  const h = harness({ dirty: false });
  const r = h.api.confirmDiscardChanges();
  assert.ok(r instanceof Promise || typeof r.then === "function", "phải trả Promise");
  assert.equal(await r, true);
  assert.equal(h.asked.length, 0);
});

test("confirmDiscardChanges asks through confirmModal and lists the dirty parts", async () => {
  const h = harness({ dirty: true, editMode: true, answer: false });
  const r = await h.api.confirmDiscardChanges();
  assert.equal(r, false, "Huỷ / Esc = ở lại tài liệu");
  assert.equal(h.asked.length, 1);
  assert.match(h.asked[0].msg, /shell\.confirmDiscard/);
  assert.match(h.asked[0].msg, /• shell\.dirtyEdit/);
  assert.equal(h.asked[0].title, "shell.discardTitle");
  assert.equal(h.asked[0].ok, "shell.discardOk");
});

test("confirmDiscardEdits only asks while content edits are pending", async () => {
  const clean = harness({ dirty: false, editMode: true });
  assert.equal(await clean.api.confirmDiscardEdits(), true);
  assert.equal(clean.asked.length, 0);
  const dirty = harness({ dirty: true, editMode: true, answer: true });
  assert.equal(await dirty.api.confirmDiscardEdits(), true);
  assert.equal(dirty.asked[0].msg, "shell.confirmLeaveEdit");
});

test("guardLoad lets a clean load through synchronously", () => {
  const h = harness({ dirty: false });
  let stopped = false;
  h.api.guardLoad({ stopImmediatePropagation() { stopped = true; }, preventDefault() { stopped = true; }, currentTarget: { click() {} } });
  assert.equal(stopped, false);
});

test("guardLoad blocks a dirty load, asks, and re-fires the click only on OK", async () => {
  for (const answer of [true, false]) {
    const h = harness({ dirty: true, editMode: true, answer });
    let stopped = 0;
    let reclicks = 0;
    const target = { click() { reclicks++; h.api.guardLoad({ stopImmediatePropagation() { stopped++; }, preventDefault() {}, currentTarget: target }); } };
    h.api.guardLoad({ stopImmediatePropagation() { stopped++; }, preventDefault() {}, currentTarget: target });
    assert.equal(stopped, 1, "bị chặn đồng bộ (chạy trước openFile của main.js)");
    await settle();
    assert.equal(reclicks, answer ? 1 : 0);
    assert.equal(stopped, 1, "lần click lại phải lọt qua guard, không hỏi lần nữa");
    assert.equal(h.asked.length, 1);
  }
});

test("setTab does not leave Edit mode until the user confirms", async () => {
  const h = harness({ dirty: true, editMode: true, answer: false });
  h.api.setTab("home");
  await settle();
  assert.equal(h.state.editMode, true);
  assert.equal(h.asked.length, 1);
});

test("setTab leaves Edit mode after the user confirms", async () => {
  const h = harness({ dirty: true, editMode: true, answer: true });
  h.api.setTab("home");
  assert.equal(h.state.editMode, true, "chưa đổi trước khi người dùng trả lời");
  await settle();
  assert.equal(h.api.current, "home");
});

test("callers await Shell.confirmDiscardChanges (a Promise is always truthy)", () => {
  for (const f of ["../src/main.js", "../src/shell-extras.js", "../src/features/ai.js",
    "../src/features/compare.js", "../src/features/create.js"]) {
    const code = read(f);
    const bad = code.split(/\r?\n/).filter((l) => /confirmDiscardChanges\(\)/.test(l) && !/await\s+Shell\.confirmDiscardChanges\(\)|await\s+\(?\s*window\.Shell/.test(l) && !/^\s*\/\//.test(l));
    assert.deepEqual(bad.filter((l) => /!\s*Shell\.confirmDiscardChanges\(\)/.test(l)), [], f + " quên await");
  }
});

// ---- Kéo-thả tệp vào cửa sổ ----
const main = read("../src/main.js");
const d0 = main.indexOf('window.__TAURI__.event.listen("tauri://drag-drop"');
assert.ok(d0 >= 0);
const d1 = /\r?\n  }\);\r?\n/.exec(main.slice(d0));
const dropSource = main.slice(d0, d0 + d1.index + d1[0].length).replace("window.__TAURI__.event.listen(", "listen(");

function dropHarness({ modalOpen = false, answer = true } = {}) {
  const log = [];
  let handler;
  const status = { textContent: "" };
  const context = {
    listen: (_n, fn) => { handler = fn; },
    $: (id) => id === "status" ? status : { classList: { contains: () => !modalOpen } },
    t: (k) => k,
    state: { editMode: false, organizeMode: false },
    window: {},
    exitEditMode() {}, exitOrganizeMode() {},
    loadDocument: (p) => { log.push("load:" + p); },
  };
  context.Shell = { confirmDiscardChanges: () => { log.push("confirm"); return Promise.resolve(answer); } };
  context.window.Shell = context.Shell;
  runInNewContext(dropSource, context);
  return { drop: (paths) => handler({ payload: { paths } }), log, status };
}

test("dropping a PDF waits for the in-app discard confirmation", async () => {
  const no = dropHarness({ answer: false });
  await no.drop(["x.pdf"]);
  assert.deepEqual(no.log, ["confirm"], "Huỷ → không mở");
  const yes = dropHarness({ answer: true });
  await yes.drop(["x.pdf"]);
  assert.deepEqual(yes.log, ["confirm", "load:x.pdf"]);
});

test("dropping a PDF while a dialog is open is refused (typed content would be lost)", async () => {
  const h = dropHarness({ modalOpen: true });
  await h.drop(["x.pdf"]);
  assert.deepEqual(h.log, []);
  assert.equal(h.status.textContent, "shell.dropBlockedByDialog");
});
