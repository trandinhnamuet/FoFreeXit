// Cây bookmark (features/bookmarks.js): kéo-thả không được tạo vòng (thả nút lên
// chính con cháu nó), otherAction (Named/JavaScript/GoToR/Launch — UI không sửa được)
// phải sống sót qua clone / di chuyển / lưu, và hộp Thuộc tính không được âm thầm
// thay action lạ bằng "tới trang đang xem".
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const src = readFileSync(fileURLToPath(new URL("../src/features/bookmarks.js", import.meta.url)), "utf8");
function slice(from, to) {
  const a = src.indexOf(from);
  assert.ok(a >= 0, "không thấy: " + from);
  const b = src.indexOf(to, a);
  assert.ok(b > a, "không thấy: " + to);
  return src.slice(a, b);
}
const model = slice("  const FIELDS = [", "  // ---------------- Hoàn tác");
const move = slice("  function moveNode(", "  function toggleOpen(");
const dest = slice("  function destFromForm(", "  function openProps(");

function load() {
  const ctx = {
    bm: { tree: [], seq: 1, loaded: true, savedKey: "[]", selId: null, linkAdd: [], linkRemove: new Set(), path: "a.pdf" },
    state: { path: "a.pdf" },
    change: (fn) => fn(),
    normalizeUrl: (u) => (/^https?:\/\//.test(u) ? u : null),
  };
  runInNewContext(
    [model, move, dest, "this.withIds = withIds; this.strip = strip; this.find = find; this.moveNode = moveNode; this.treeKey = treeKey; this.destFromForm = destFromForm;"].join("\n"),
    ctx,
  );
  return ctx;
}
const sample = () => [
  { title: "A", pageIndex: 0, otherAction: "<</S/Named/N/NextPage>>", children: [
    { title: "A1", pageIndex: 1, children: [{ title: "A1a", pageIndex: 2, otherAction: "<</S/JavaScript/JS(x)>>", children: [] }] },
    { title: "A2", pageIndex: 3, children: [] },
  ] },
  { title: "B", pageIndex: 4, children: [] },
];
const names = (list) => list.map((n) => n.title + (n.children.length ? "(" + names(n.children) + ")" : "")).join(",");

test("withIds / strip keep otherAction on every level", () => {
  const c = load();
  c.bm.tree = c.withIds(sample());
  const out = c.strip(c.bm.tree);
  assert.equal(out[0].otherAction, "<</S/Named/N/NextPage>>");
  assert.equal(out[0].children[0].children[0].otherAction, "<</S/JavaScript/JS(x)>>");
  // clone kiểu hoàn tác (JSON) cũng giữ nguyên
  const back = JSON.parse(JSON.stringify(c.bm.tree));
  assert.equal(back[0].otherAction, "<</S/Named/N/NextPage>>");
});

test("dropping a node onto its own descendant or itself is refused", () => {
  const c = load();
  c.bm.tree = c.withIds(sample());
  const id = (t) => { let r; (function walk(l) { for (const n of l) { if (n.title === t) r = n._id; walk(n.children); } })(c.bm.tree); return r; };
  const before = names(c.bm.tree);
  c.moveNode(id("A"), id("A1a"), "inside");
  c.moveNode(id("A"), id("A1"), "after");
  c.moveNode(id("A"), id("A"), "before");
  c.moveNode(id("A1"), id("A1a"), "before");
  assert.equal(names(c.bm.tree), before, "cây không được đổi, không được mất nút");
});

test("a legal move keeps the moved subtree and its otherAction, and marks the tree dirty", () => {
  const c = load();
  c.bm.tree = c.withIds(sample());
  c.bm.savedKey = c.treeKey();
  const id = (t) => { let r; (function walk(l) { for (const n of l) { if (n.title === t) r = n._id; walk(n.children); } })(c.bm.tree); return r; };
  c.moveNode(id("A1"), id("B"), "inside");
  assert.equal(names(c.bm.tree), "A(A2),B(A1(A1a))");
  assert.equal(c.find(id("A1a")).node.otherAction, "<</S/JavaScript/JS(x)>>");
  assert.notEqual(c.treeKey(), c.bm.savedKey, "di chuyển phải làm bẩn cây");
  c.moveNode(id("B"), id("A"), "before");
  assert.equal(names(c.bm.tree), "B(A1(A1a)),A(A2)");
});

test("properties dialog: untouched destination keeps an unknown action", () => {
  const c = load();
  const n = { pageIndex: null, uri: null, otherAction: "<</S/Named/N/NextPage>>", top: null, left: null, zoom: null, fit: false };
  const r = c.destFromForm(n, { url: false, urlText: "", pageText: "7", fit: false, untouched: true }, 10);
  assert.deepEqual(Object.keys(r.upd), [], "chỉ đổi chữ/đậm/màu thì đích + otherAction giữ nguyên");
});

test("properties dialog: choosing a destination explicitly replaces the unknown action", () => {
  const c = load();
  const n = { pageIndex: null, uri: null, otherAction: "<</S/Named/N/NextPage>>", top: null, left: null, zoom: null, fit: false };
  const r = c.destFromForm(n, { url: false, urlText: "", pageText: "3", fit: false, untouched: false }, 10);
  assert.equal(r.upd.pageIndex, 2);
  assert.equal(r.upd.otherAction, null);
  const bad = c.destFromForm(n, { url: false, urlText: "", pageText: "99", fit: false, untouched: false }, 10);
  assert.equal(bad.err, "lnk.errPage");
  const u = c.destFromForm(n, { url: true, urlText: "https://x.y", pageText: "1", fit: false, untouched: false }, 10);
  assert.equal(u.upd.uri, "https://x.y");
  assert.equal(u.upd.otherAction, null);
});

test("properties dialog: a plain page bookmark is unaffected by the untouched shortcut", () => {
  const c = load();
  const n = { pageIndex: 1, uri: null, otherAction: null, top: 500, left: 10, zoom: 1, fit: false };
  const r = c.destFromForm(n, { url: false, urlText: "", pageText: "2", fit: false, untouched: true }, 10);
  assert.equal(r.upd.pageIndex, 1);
  assert.equal(r.upd.top, 500);
});
