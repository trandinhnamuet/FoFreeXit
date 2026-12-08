import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/features/formx.js", import.meta.url)), "utf8");
const start = source.indexOf("  async function recognize() {");
const closing = /\r?\n  }\r?\n\r?\n/.exec(source.slice(start));
assert.ok(start >= 0 && closing, "form recognition function must exist");
const functionSource = source.slice(start, start + closing.index + closing[0].indexOf("}") + 1);

test("recognized fields from a previous document cannot enter the new form", async () => {
  let resolveRecognition;
  const state = { path: "old.pdf" };
  const FX = { loadSeq: 0, creates: [] };
  const button = { disabled: false };
  const context = {
    state, FX,
    $: () => button,
    t: (key) => key,
    actionMsg() {},
    invoke: () => new Promise((resolve) => { resolveRecognition = resolve; }),
  };
  runInNewContext("let documentLoadSeq = 0;\n" + functionSource, context);
  const loading = context.recognize();
  state.path = "new.pdf";
  FX.loadSeq++;
  resolveRecognition([{ name: "old field", pageIndex: 0, rect: [0, 0, 10, 10] }]);
  await loading;
  assert.equal(FX.creates.length, 0);
  assert.equal(button.disabled, false);
});
