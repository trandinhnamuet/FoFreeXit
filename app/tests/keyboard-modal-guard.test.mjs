// Phím tắt toàn cục của trình xem (Ctrl+Z, Delete, Home/End, Ctrl+F, Ctrl+±)
// KHÔNG được tác động lên tài liệu phía sau khi một hộp thoại đang mở, và
// không được cướp phím khi con trỏ đang ở trong ô nhập.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/main.js", import.meta.url)), "utf8");
const marker = 'window.addEventListener("keydown", (e) => {';
const start = source.lastIndexOf(marker);
assert.ok(start >= 0, "không tìm thấy handler phím tắt của viewer");
const close = /\r?\n}\);\r?\n/.exec(source.slice(start));
assert.ok(close, "không tìm thấy cuối handler");
const body = source.slice(start + marker.length, start + close.index);
const handlerSource = `function onKey(e) {${body}\n}`;

function harness({ modalOpen = false, editMode = false } = {}) {
  const calls = [];
  const spy = (name) => (...a) => { calls.push(name + (a.length ? ":" + a.join(",") : "")); };
  const el = (over) => Object.assign({
    disabled: false, value: "", textContent: "",
    classList: { add() {}, remove() {}, contains: () => false, toggle() {} },
    focus: spy("focus"), select: spy("select"), querySelector: () => null,
  }, over || {});
  const nodes = {
    modalOverlay: el({ classList: { add() {}, remove() {}, contains: (c) => c === "hidden" && !modalOpen, toggle() {} } }),
    searchBox: el({ focus: spy("searchBox.focus"), select() {} }),
    editOverlay: el({ querySelector: () => null }),
    edAddText: el(), edAddImage: el(), editHint: el(),
  };
  const state = {
    editMode, editArm: null, editSel: null, editPendingImage: null,
    organizeMode: false, orgSelected: new Set(), selectedId: 11,
    zoom: 1, editZoom: 1, pages: [{}, {}, {}],
  };
  const context = {
    state,
    $: (id) => (nodes[id] ||= el()),
    closeModal: spy("closeModal"),
    finishEditing: spy("finishEditing"),
    closeNotePopup() {}, closeColorPopover() {},
    deselectAnnot: spy("deselectAnnot"),
    setTool: spy("setTool"),
    deleteSpec: spy("deleteSpec"),
    deleteSelectedEditObject: spy("deleteSelectedEditObject"),
    orgDeleteSelected: spy("orgDeleteSelected"),
    toggleInlineFormat: () => false,
    setZoom: spy("setZoom"),
    undo: spy("undo"), redo: spy("redo"),
    editUndo: spy("editUndo"), editRedo: spy("editRedo"),
    gotoNextPage: spy("gotoNextPage"), gotoPrevPage: spy("gotoPrevPage"),
    goToPage: spy("goToPage"),
  };
  runInNewContext(handlerSource, context);
  const press = (key, mods = {}, target = { tagName: "BUTTON", isContentEditable: false }) => {
    let prevented = false;
    context.onKey({ key, target, preventDefault: () => { prevented = true; }, ...mods });
    return prevented;
  };
  return { press, calls, state, nodes };
}

const DOC_KEYS = [
  ["Ctrl+Z", "z", { ctrlKey: true }, "undo"],
  ["Ctrl+Y", "y", { ctrlKey: true }, "redo"],
  ["Delete", "Delete", {}, "deleteSpec"],
  ["Home", "Home", {}, "goToPage"],
  ["End", "End", {}, "goToPage"],
  ["PageDown", "PageDown", {}, "gotoNextPage"],
  ["Ctrl+F", "f", { ctrlKey: true }, "searchBox.focus"],
  ["Ctrl+=", "=", { ctrlKey: true }, "setZoom"],
];

test("no viewer shortcut touches the document while a dialog is open", () => {
  for (const [label, key, mods, effect] of DOC_KEYS) {
    const h = harness({ modalOpen: true });
    h.press(key, mods);
    assert.ok(!h.calls.some((c) => c.startsWith(effect)),
      `${label} vẫn chạy "${effect}" khi hộp thoại đang mở: ${h.calls.join(" | ")}`);
  }
});

test("the same shortcuts still work when no dialog is open", () => {
  for (const [label, key, mods, effect] of DOC_KEYS) {
    const h = harness({ modalOpen: false });
    h.press(key, mods);
    assert.ok(h.calls.some((c) => c.startsWith(effect)),
      `${label} phải chạy "${effect}" khi không có hộp thoại: ${h.calls.join(" | ")}`);
  }
});

test("Esc closes the dialog and nothing else", () => {
  const h = harness({ modalOpen: true });
  h.press("Escape");
  assert.deepEqual(h.calls.join(","), "closeModal");
});

test("Esc without a dialog drops the tool and the selection", () => {
  const h = harness({ modalOpen: false });
  h.press("Escape");
  assert.ok(h.calls.includes("deselectAnnot") && h.calls.some((c) => c.startsWith("setTool")));
});

test("typing in a text field is never hijacked", () => {
  for (const target of [{ tagName: "INPUT", isContentEditable: false }, { tagName: "TEXTAREA", isContentEditable: false },
    { tagName: "DIV", isContentEditable: true }]) {
    const h = harness({ modalOpen: false });
    for (const [, key, mods] of DOC_KEYS) h.press(key, mods, target);
    for (const effect of ["undo", "redo", "deleteSpec", "goToPage", "gotoNextPage"]) {
      assert.ok(!h.calls.some((c) => c.startsWith(effect)),
        `${effect} chạy khi đang gõ trong ${target.tagName}: ${h.calls.join(" | ")}`);
    }
  }
});
