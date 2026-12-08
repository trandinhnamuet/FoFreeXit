// Đang vẽ đa giác/đường gấp khúc (X.draft còn đó), Enter = kết thúc và
// Backspace/Delete = bỏ điểm cuối. Nhưng nếu người dùng bấm sang ô Tìm kiếm /
// ô số trang giữa chừng, các phím đó thuộc về ô nhập: Backspace không được xoá
// điểm vẽ thay vì xoá chữ, Enter không được kết thúc hình thay vì chạy tìm kiếm.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/features/annot.js", import.meta.url)), "utf8");
const marker = 'window.addEventListener("keydown", (e) => {\n    if (!X.draft || !POLY_TOOLS.includes(X.draft.kind)) return;'
  .replace(/\n/g, /\r\n/.test(source) ? "\r\n" : "\n");
const start = source.indexOf(marker);
assert.ok(start >= 0, "không thấy handler phím của đa giác trong annot.js");
const close = /\r?\n  }, true\);\r?\n/.exec(source.slice(start));
assert.ok(close, "không thấy cuối handler");
const handlerSource = "(" + source.slice(start + "window.addEventListener(\"keydown\", ".length, start + close.index) + "\n  })";

function harness(draftExtra = {}) {
  const calls = [];
  const context = {
    POLY_TOOLS: ["polygon", "polyline", "cloud"],
    X: { draft: { kind: "polygon", pts: [1, 2, 3], ...draftExtra } },
    finishPoly: () => calls.push("finishPoly"),
    cancelDraft: () => calls.push("cancelDraft"),
    renderDraft: () => calls.push("renderDraft"),
  };
  const onKey = runInNewContext(handlerSource, context);
  const press = (key, target) => {
    let stopped = false;
    let prevented = false;
    onKey({
      key, target,
      preventDefault() { prevented = true; },
      stopImmediatePropagation() { stopped = true; },
    });
    return { stopped, prevented };
  };
  return { press, calls, X: context.X };
}

test("Enter / Backspace belong to a focused text field, not to the polygon draft", () => {
  for (const tag of ["INPUT", "TEXTAREA", "SELECT"]) {
    const h = harness();
    for (const key of ["Enter", "Backspace", "Delete"]) {
      const r = h.press(key, { tagName: tag, isContentEditable: false });
      assert.deepEqual(r, { stopped: false, prevented: false }, `${tag}/${key} không được bị cướp`);
    }
    assert.deepEqual(h.calls, []);
    assert.equal(h.X.draft.pts.length, 3);
  }
  const h = harness();
  const r = h.press("Backspace", { tagName: "DIV", isContentEditable: true });
  assert.equal(r.stopped, false, "ô contenteditable (sửa text box) cũng vậy");
});

test("Enter / Backspace still drive the polygon draft when focus is not in a field", () => {
  const h = harness();
  const body = { tagName: "BODY", isContentEditable: false };
  assert.equal(h.press("Enter", body).stopped, true);
  assert.deepEqual(h.calls, ["finishPoly"]);
  h.press("Backspace", body);
  assert.equal(h.X.draft.pts.length, 2);
  assert.deepEqual(h.calls, ["finishPoly", "renderDraft"]);
});
