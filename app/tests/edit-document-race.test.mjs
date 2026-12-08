import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/features/editx.js", import.meta.url)), "utf8");
function section(startText, endText) {
  const start = source.indexOf(startText);
  const end = source.indexOf(endText, start);
  assert.ok(start >= 0 && end > start, `${startText} must exist`);
  return source.slice(start, end);
}

test("image extraction cannot use another page selected during the save picker", async () => {
  const state = { editBase: "old.pdf", editPage: 0 };
  let finishPicker;
  const calls = [];
  const context = {
    state,
    items: () => [{ kind: "image", rep: 2 }],
    invoke: (name) => {
      calls.push(name);
      if (name === "pick_save_as") return new Promise((resolve) => { finishPicker = resolve; });
      assert.fail(`unexpected command ${name}`);
    },
  };
  runInNewContext("let documentLoadSeq = 0;\n" + section("  async function extractImage() {", "  // ---------- Định dạng"), context);
  const extracting = context.extractImage();
  state.editPage = 1;
  finishPicker("image.png");
  await extracting;
  assert.deepEqual(calls, ["pick_save_as"]);
});

test("paste cannot stage clipboard objects after the edit document changes", async () => {
  const clip = { page: 0, items: [], n: 0 };
  const X = { clip };
  const state = { editBase: "old.pdf", editPage: 1, editObjects: [] };
  let finishList;
  let staged = 0;
  const context = {
    X,
    state,
    invoke: () => new Promise((resolve) => { finishList = resolve; }),
    stage: () => { staged++; },
  };
  runInNewContext("let documentLoadSeq = 0;\n" + section("  async function paste() {", "  function duplicateSel() {"), context);
  const pasting = context.paste();
  state.editBase = "new.pdf";
  finishList([]);
  await pasting;
  assert.equal(staged, 0);
  assert.equal(clip.n, 0);
});
