// Mở tài liệu khác phải xoá sạch trạng thái bám theo tài liệu cũ. Đặc biệt:
// - vùng chọn chú thích: id của chú thích CÓ SẴN là "x:<trang>:<chỉ số>",
//   tức theo VỊ TRÍ, nên id cũ vẫn khớp một chú thích thật của tài liệu mới
//   → Delete ngay sau khi mở tệp sẽ xoá nhầm chú thích của tệp vừa mở;
// - hộp thoại mở cho tài liệu cũ (Thuộc tính…) không được treo lại trên tệp mới.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/main.js", import.meta.url)), "utf8");
const start = source.indexOf("let documentLoadSeq = 0;");
const closing = /\r?\n}\r?\n\r?\n/.exec(source.slice(start));
assert.ok(start >= 0 && closing, "cần nguồn loadDocument");
const loaderSource = source.slice(start, start + closing.index + closing[0].indexOf("}") + 1);

function harness() {
  const calls = [];
  const el = () => ({ disabled: false, value: "", textContent: "", innerHTML: "" });
  const overlay = {
    dataset: {},
    _hidden: true,
    classList: {
      add: (c) => { if (c === "hidden") overlay._hidden = true; },
      remove: (c) => { if (c === "hidden") overlay._hidden = false; },
      contains: (c) => c === "hidden" && overlay._hidden,
    },
  };
  const nodes = { modalOverlay: overlay };
  const state = {
    path: "old.pdf", pages: [], annotSpecs: [], annotExisting: [],
    selectedId: "x:0:0", undoStack: [{}], redoStack: [{}], redactMarks: [{}],
    orgSelected: new Set([1]), orgAnchor: 1, orgThumbs: new Map(),
    organizeMode: false, formMode: false, pagePlan: [], tempPath: null, current: 3,
  };
  const context = {
    state,
    $: (id) => (nodes[id] ||= el()),
    t: (k, args) => { if (args && args.e) calls.push("ERR:" + args.e); return k; },
    shortName: (p) => p,
    isNotFoundError: () => false,
    isPasswordError: () => false,
    closeModal: () => { calls.push("closeModal"); overlay.classList.add("hidden"); },
    updateRedactButtons() {}, updateUndoRedoButtons() {}, setTool() {}, updateAnnotCount() {},
    buildComments() {}, buildPages() {}, buildThumbnails() {}, buildOutline() {},
    updatePageTotal() {}, updateCurrentPage() {}, updateZoomLabel() {}, buildOrganizeGrid() {},
    refreshFormCount() {},
    finishEditing: () => calls.push("finishEditing"),
    closeNotePopup: () => calls.push("closeNotePopup"),
    closeColorPopover: () => calls.push("closeColorPopover"),
    AnnotExt: { onDocLoaded: () => calls.push("annotReload") },
    window: { AnnotExt: true },
    invoke(command, args) {
      calls.push(command);
      if (command === "open_document") return Promise.resolve({ pages: [{ index: 0 }, { index: 1 }], pageCount: 2, outline: [] });
      return Promise.resolve([]);
    },
    console,
  };
  runInNewContext(loaderSource, context);
  return { ...context, state, overlay, nodes, calls };
}

test("opening another document clears the annotation selection", async () => {
  const h = harness();
  assert.equal(await h.loadDocument("new.pdf"), "ok");
  assert.equal(h.state.selectedId, null,
    "id chú thích có sẵn theo vị trí → giữ lại là chọn nhầm chú thích của tệp mới");
  assert.equal(h.state.path, "new.pdf");
  assert.equal(h.state.undoStack.length, 0);
  assert.equal(h.state.redoStack.length, 0);
  assert.equal(h.state.annotSpecs.length, 0);
  assert.equal(h.state.redactMarks.length, 0);
  assert.equal(h.state.current, 0);
});

test("a dialog left open for the previous document is closed", async () => {
  const h = harness();
  h.overlay.classList.remove("hidden");
  h.overlay.dataset.docSeq = "0"; // mở lúc tài liệu trước còn hiện
  assert.equal(await h.loadDocument("new.pdf"), "ok");
  assert.ok(h.calls.includes("closeModal"), "hộp thoại của tài liệu cũ phải bị đóng");
  assert.equal(h.overlay._hidden, true);
});

test("a dialog opened during this very load (password prompt) is left alone", async () => {
  const h = harness();
  h.overlay.classList.remove("hidden");
  h.overlay.dataset.docSeq = "1"; // cùng lượt nạp (documentLoadSeq sau khi ++)
  assert.equal(await h.loadDocument("new.pdf"), "ok");
  assert.ok(!h.calls.includes("closeModal"), "không được đóng hộp thoại của chính lượt nạp này");
});

test("no dialog open: nothing is closed", async () => {
  const h = harness();
  assert.equal(await h.loadDocument("new.pdf"), "ok");
  assert.ok(!h.calls.includes("closeModal"));
});

test("a document-independent dialog (AI settings) survives opening another document", async () => {
  const h = harness();
  h.overlay.classList.remove("hidden");
  h.overlay.dataset.docSeq = "0";
  h.overlay.dataset.global = "1"; // openModal(..., { global: true })
  assert.equal(await h.loadDocument("new.pdf"), "ok");
  assert.ok(!h.calls.includes("closeModal"), "khoá API đang gõ dở không được bị đóng mất");
  assert.equal(h.overlay._hidden, false);
});

test("floating annotation editors of the previous document are closed on load", async () => {
  // Hộp định dạng chữ (fmtbar), ô sửa text box và popup ghi chú gắn vào <body>
  // chứ không nằm trong trang: dựng lại trang không xoá chúng → chúng treo lơ
  // lửng trên tài liệu mới, và popup ghi chú còn ghi một bước undo của tài liệu
  // cũ vào stack undo của tài liệu mới.
  const h = harness();
  assert.equal(await h.loadDocument("new.pdf"), "ok");
  for (const c of ["finishEditing", "closeNotePopup", "closeColorPopover"]) {
    assert.ok(h.calls.includes(c), c + " phải được gọi khi nạp tài liệu khác");
  }
  assert.ok(h.calls.indexOf("finishEditing") < h.calls.indexOf("annotReload"));
});
