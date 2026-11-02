import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";

const bindingPath = resolve(
  process.argv[2] ?? "sdk-workspace/bindings-wasm/pkg-web/mp_sdk_wasm.js",
);
const binding = await readFile(bindingPath, "utf8");

function methodBody(name) {
  const start = binding.indexOf(`${name}(peer,`);
  assert.notEqual(start, -1, `generated binding must export ${name}`);
  const end = binding.indexOf("\n    /**", start);
  return binding.slice(start, end === -1 ? binding.length : end);
}

for (const method of [
  "report_channel_spam",
  "report_channel_antispam_false_positive",
]) {
  const body = methodBody(method);
  assert.match(
    body,
    /peer\.__wbg_ptr/,
    `${method} must borrow PeerId so callers may reuse it`,
  );
  assert.doesNotMatch(
    body,
    /peer\.__destroy_into_raw\(\)/,
    `${method} must not transfer PeerId ownership to Rust`,
  );
}

console.log("WASM moderation PeerId reuse generated binding contract passed");
