import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/features/docsec.js", import.meta.url)), "utf8");

function block(marker) {
  const at = source.indexOf(marker);
  assert.ok(at >= 0, `${marker} must exist`);
  const end = /\r?\n  }\r?\n\r?\n/.exec(source.slice(at));
  assert.ok(end, `${marker} must close`);
  return source.slice(at, at + end.index + end[0].indexOf("}") + 1);
}

test("properties read for a previous document does not open a dialog", async () => {
  const state = { path: "old.pdf" };
  let finishRead;
  let opened = 0;
  const calls = [];
  const context = {
    state,
    originalPath: "original.pdf",
    needDoc: () => true,
    invoke: (name, args) => {
      calls.push([name, args]);
      return new Promise((resolve) => { finishRead = resolve; });
    },
    openWide: () => { opened++; },
    status: () => assert.fail("stale read must not report an error"),
  };
  runInNewContext("let documentLoadSeq = 0;\n" + block("  async function openProperties() {"), context);
  const reading = context.openProperties();
  state.path = "new.pdf";
  finishRead({});
  await reading;
  assert.equal(opened, 0);
  assert.equal(calls[0][0], "docprops_read");
  assert.equal(calls[0][1].path, "old.pdf");
});

test("alt text read for a previous document closes its loading dialog", async () => {
  const state = { path: "old.pdf" };
  let finishRead;
  let closes = 0;
  const body = { innerHTML: "loading" };
  const elements = {
    dsAltClose: { addEventListener() {} },
    dsAltBody: body,
    dsAltErr: { textContent: "" },
  };
  const context = {
    state,
    needDoc: () => true,
    esc: (s) => s,
    t: (s) => s,
    openWide: () => ({ querySelector: (selector) => elements[selector.slice(1)] }),
    closeModal: () => { closes++; },
    invoke: () => new Promise((resolve) => { finishRead = resolve; }),
  };
  runInNewContext("let documentLoadSeq = 0;\n" + block("  async function openAltText() {"), context);
  const reading = context.openAltText();
  state.path = "new.pdf";
  finishRead([{ id: 1, pageIndex: 0 }]);
  await reading;
  assert.equal(closes, 1);
  assert.equal(body.innerHTML, "loading");
});
