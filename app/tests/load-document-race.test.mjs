import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import test from "node:test";

const mainPath = fileURLToPath(new URL("../src/main.js", import.meta.url));
const source = readFileSync(mainPath, "utf8");
const start = source.indexOf("let documentLoadSeq = 0;");
const closing = /\r?\n}\r?\n\r?\n/.exec(source.slice(start));
assert.ok(start >= 0 && closing, "loadDocument source must exist");
const loaderSource = source.slice(start, start + closing.index + closing[0].indexOf("}") + 1);

function harness() {
  const pending = new Map();
  const calls = [];
  const state = { path: "original.pdf" };
  const status = { textContent: "ready" };
  const context = {
    state,
    $: () => status,
    t: (key, args) => `${key}:${args?.name || args?.e || ""}`,
    shortName: (path) => path,
    isNotFoundError: (e) => e.message === "missing",
    isPasswordError: () => false,
    invoke(command, args) {
      calls.push([command, args]);
      if (command === "edit_cleanup") return Promise.resolve();
      return new Promise((resolve, reject) => pending.set(`${command}:${args.path}`, { resolve, reject }));
    },
  };
  runInNewContext(loaderSource, context);
  return { loadDocument: context.loadDocument, pending, calls, state, status };
}

test("older successful open cannot replace a newer failed open", async () => {
  const h = harness();
  const oldLoad = h.loadDocument("old.pdf");
  const newLoad = h.loadDocument("new.pdf");
  h.pending.get("open_document:new.pdf").reject(new Error("missing"));
  assert.equal(await newLoad, "missing");
  h.pending.get("open_document:old.pdf").resolve({ pages: [] });
  assert.equal(await oldLoad, "cancelled");
  assert.equal(h.state.path, "original.pdf");
  assert.equal(h.status.textContent, "viewer.errNotFound:new.pdf");
});

test("older failed open cannot overwrite the current status", async () => {
  const h = harness();
  const oldLoad = h.loadDocument("old.pdf");
  const newLoad = h.loadDocument("new.pdf");
  h.pending.get("open_document:old.pdf").reject(new Error("damaged"));
  assert.equal(await oldLoad, "cancelled");
  assert.equal(h.status.textContent, "ready");
  assert.equal(h.calls.length, 2, "stale open must not start repair");
  h.pending.get("open_document:new.pdf").reject(new Error("missing"));
  assert.equal(await newLoad, "missing");
});

test("obsolete repair is cleaned up before it can reopen", async () => {
  const h = harness();
  const oldLoad = h.loadDocument("old.pdf");
  h.pending.get("open_document:old.pdf").reject(new Error("damaged"));
  await new Promise(setImmediate);
  const repair = h.pending.get("ensure_openable:old.pdf");
  assert.ok(repair, "repair must have started");
  const newLoad = h.loadDocument("new.pdf");
  repair.resolve("repaired.pdf");
  assert.equal(await oldLoad, "cancelled");
  assert.ok(h.calls.some(([command, args]) => command === "edit_cleanup" && args.paths[0] === "repaired.pdf"));
  assert.equal(h.calls.filter(([command]) => command === "open_document").length, 2);
  h.pending.get("open_document:new.pdf").reject(new Error("missing"));
  assert.equal(await newLoad, "missing");
});
