import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(fileURLToPath(new URL("../src/features/docsec.js", import.meta.url)), "utf8");
const start = source.indexOf("  async function openSanitize() {");
const closing = /\r?\n  }\r?\n\r?\n/.exec(source.slice(start));
assert.ok(start >= 0 && closing, "sanitize dialog function must exist");
const functionSource = source.slice(start, start + closing.index + closing[0].indexOf("}") + 1);

function block(marker) {
  const at = source.indexOf(marker);
  const end = /\r?\n  }\r?\n\r?\n/.exec(source.slice(at));
  assert.ok(at >= 0 && end, `${marker} must exist`);
  return source.slice(at, at + end.index + end[0].indexOf("}") + 1);
}

test("sanitize inspection from an old document cannot appear on a new document", async () => {
  let finishInspection;
  let closeCount = 0;
  const body = { innerHTML: "waiting" };
  const elements = {
    dsSnCancel: { addEventListener() {} },
    dsSnBody: body,
    dsSnErr: { textContent: "" },
  };
  const state = { path: "old.pdf" };
  const context = {
    state,
    needDoc: () => true,
    esc: (s) => s,
    t: (key) => key,
    openWide: () => ({ isConnected: true, querySelector: (selector) => elements[selector.slice(1)] }),
    closeModal: () => { closeCount++; },
    invoke: () => new Promise((resolve) => { finishInspection = resolve; }),
  };
  runInNewContext("let documentLoadSeq = 0;\n" + functionSource, context);
  const opening = context.openSanitize();
  state.path = "new.pdf";
  finishInspection({ metadata: 1 });
  await opening;
  assert.equal(closeCount, 1);
  assert.equal(body.innerHTML, "waiting");
});

test("accessibility checks from an old document cannot appear on a new document", async () => {
  let finishCheck;
  let closeCount = 0;
  const body = { innerHTML: "checking" };
  const elements = {
    dsA11yClose: { addEventListener() {} },
    dsA11yAlt: { addEventListener() {} },
    dsA11yBody: body,
    dsA11yErr: { textContent: "" },
  };
  const state = { path: "old.pdf" };
  const context = {
    state,
    needDoc: () => true,
    esc: (s) => s,
    t: (key) => key,
    openWide: () => ({ isConnected: true, querySelector: (selector) => elements[selector.slice(1)] }),
    closeModal: () => { closeCount++; },
    invoke: () => new Promise((resolve) => { finishCheck = resolve; }),
  };
  runInNewContext("let documentLoadSeq = 0;\n" + block("  async function runCheck(quick) {"), context);
  const checking = context.runCheck(true);
  state.path = "new.pdf";
  finishCheck([{ id: "old", status: "failed" }]);
  await checking;
  assert.equal(closeCount, 1);
  assert.equal(body.innerHTML, "checking");
});
