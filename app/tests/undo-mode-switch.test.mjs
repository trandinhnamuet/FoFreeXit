// Hai nút Hoàn tác/Làm lại dùng CHUNG cho 2 stack khác nhau: stack chú thích/
// tổ chức trang (undoStack/redoStack) và stack chế độ Sửa nội dung (editUndo/
// editRedo). Rời chế độ Sửa phải trả 2 nút về đúng stack còn lại.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/main.js", import.meta.url)), "utf8");

// Lấy nguyên văn một hàm cấp cao nhất `function name(...) { ... }`.
function fn(name) {
  const re = new RegExp(`\\r?\\nfunction ${name}\\(`);
  const m = re.exec(source);
  assert.ok(m, `không tìm thấy hàm ${name}`);
  const start = m.index;
  const close = /\r?\n}\r?\n/.exec(source.slice(start));
  assert.ok(close, `không tìm thấy cuối hàm ${name}`);
  return source.slice(start, start + close.index + close[0].length);
}

function harness() {
  const el = () => ({ disabled: false, innerHTML: "", classList: { add() {}, remove() {}, toggle() {} } });
  const nodes = {};
  const cleanupCalls = [];
  const state = {
    editMode: true, editUndo: [], editRedo: [], editTemps: [], editBase: null,
    undoStack: [], redoStack: [],
  };
  const context = {
    state,
    $: (id) => (nodes[id] ||= el()),
    invoke: (cmd, args) => { cleanupCalls.push([cmd, args]); return Promise.resolve(); },
    console,
  };
  runInNewContext([fn("updateUndoRedoButtons"), fn("updateEditUndoButtons"), fn("cleanupEditTemps"), fn("exitEditMode")].join("\n"), context);
  return { ...context, nodes, cleanupCalls, state };
}

test("leaving edit mode restores the Undo button for the annotation stack", () => {
  const h = harness();
  h.state.undoStack = [{ annotSpecs: [] }];   // 1 chú thích chưa hoàn tác
  h.state.editUndo = [];                      // đã hoàn tác hết trong chế độ Sửa
  h.updateEditUndoButtons();
  assert.equal(h.nodes.undoBtn.disabled, true, "trong chế độ Sửa: stack sửa rỗng → nút tối");

  h.exitEditMode();
  assert.equal(h.state.editMode, false);
  assert.equal(h.nodes.undoBtn.disabled, false, "ra khỏi chế độ Sửa: còn chú thích để hoàn tác → nút phải sáng");
  assert.equal(h.nodes.redoBtn.disabled, true);
});

test("leaving edit mode disables the Redo button left on from the edit stack", () => {
  const h = harness();
  h.state.editRedo = ["C:/tmp/ff_edit_1.pdf"]; // còn bước làm lại của chế độ Sửa
  h.state.redoStack = [];
  h.updateEditUndoButtons();
  assert.equal(h.nodes.redoBtn.disabled, false);

  h.exitEditMode();
  assert.equal(h.nodes.redoBtn.disabled, true, "stack làm lại toàn cục rỗng → nút phải tối");
  assert.equal(h.state.editRedo.length, 0, "stack sửa trỏ tới file tạm vừa bị xoá → phải bỏ");
  assert.equal(h.state.editUndo.length, 0);
});

test("the edit stacks never drive the buttons once edit mode is off", () => {
  const h = harness();
  h.state.editMode = false;
  h.state.editUndo = ["C:/tmp/a.pdf"];
  h.nodes.undoBtn = { disabled: true, classList: { add() {}, remove() {}, toggle() {} } };
  h.updateEditUndoButtons();
  assert.equal(h.nodes.undoBtn.disabled, true, "updateEditUndoButtons không được đụng nút khi đã rời chế độ Sửa");
});

test("exiting edit mode cleans up every temp file of the session", () => {
  const h = harness();
  h.state.editTemps = ["C:/tmp/ff_edit_1.pdf", "C:/tmp/ff_edit_2.pdf"];
  h.exitEditMode();
  assert.equal(h.cleanupCalls.length, 1);
  assert.equal(h.cleanupCalls[0][0], "edit_cleanup");
  assert.equal(h.cleanupCalls[0][1].paths.join(","), "C:/tmp/ff_edit_1.pdf,C:/tmp/ff_edit_2.pdf");
  assert.equal(h.state.editTemps.length, 0);
});
