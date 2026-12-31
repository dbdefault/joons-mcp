import test from "node:test";
import assert from "node:assert/strict";
import { compactToolList, resolveCompactCall, isCompactTool } from "./compact_menu.mjs";

const sampleCatalog = {
  tools: [
    {
      name: "files.read",
      description: "Read a file safely. Extra details about encoding and line limits.",
      annotations: { readOnlyHint: true },
      inputSchema: {
        type: "object",
        required: ["path"],
        properties: {
          path: { type: "string", description: "Absolute file path" },
          offset: { type: "integer", description: "Start line" },
        },
      },
    },
    {
      name: "mail.send",
      description: "Send an email after explicit approval.",
      annotations: { readOnlyHint: false },
      inputSchema: {
        type: "object",
        required: ["action"],
        properties: { action: { type: "string", enum: ["send", "cancel"] } },
      },
    },
    {
      name: "viewer.open",
      description: "Open an image or video in mImageViewer.",
      annotations: { readOnlyHint: false },
      inputSchema: {
        type: "object",
        required: ["path"],
        properties: { path: { type: "string" } },
      },
    },
    {
      name: "send_message",
      description: "Send Gmail message.",
      inputSchema: { type: "object", properties: { to: { type: "string" } } },
    },
    {
      name: "get_commit",
      description: "Get GitHub commit details.",
      inputSchema: { type: "object", properties: { sha: { type: "string" } } },
    },
    {
      name: "future.brand_new_tool",
      description: "Unclassified future tool.",
      inputSchema: { type: "object", properties: {} },
    },
  ],
};

test("compactToolList covers 100% of tools with zero omission and no anyOf/oneOf", () => {
  const listed = compactToolList(sampleCatalog, {});
  const names = listed.tools.map(t => t.name);
  assert.ok(names.includes("joons_files"));
  assert.ok(names.includes("joons_mail"));
  assert.ok(names.includes("joons_mimageviewer"));
  assert.ok(names.includes("joons_github"));
  assert.ok(names.includes("joons_other"));
  for (const t of listed.tools) {
    assert.ok(isCompactTool(t.name));
    const s = JSON.stringify(t.inputSchema);
    assert.ok(!s.includes("anyOf") && !s.includes("oneOf"));
  }
  const reachable = new Set();
  for (const cat of listed.tools) {
    const res = resolveCompactCall(cat.name, {}, sampleCatalog, {});
    assert.equal(res.kind, "list");
    for (const grp of Object.values(res.result.structuredContent.groups)) {
      for (const item of grp) reachable.add(item.name);
    }
  }
  assert.equal(reachable.size, sampleCatalog.tools.length);
  for (const orig of sampleCatalog.tools) {
    assert.ok(reachable.has(orig.name), `missing ${orig.name}`);
  }
});

test("describe=true returns full original inputSchema and description", () => {
  const res = resolveCompactCall("joons_files", { tool: "files.read", describe: true }, sampleCatalog, {});
  assert.equal(res.kind, "describe");
  const sc = res.result.structuredContent;
  assert.equal(sc.tool, "files.read");
  assert.equal(sc.description, sampleCatalog.tools[0].description);
  assert.deepEqual(sc.inputSchema, sampleCatalog.tools[0].inputSchema);
});

test("call resolves both dotted and underscore alias and hints wrong category", () => {
  const ok = resolveCompactCall("joons_files", { tool: "files_read", arguments: { path: "/tmp/a" } }, sampleCatalog, {});
  assert.equal(ok.kind, "call");
  assert.equal(ok.name, "files.read");
  assert.deepEqual(ok.arguments, { path: "/tmp/a" });

  const wrong = resolveCompactCall("joons_files", { tool: "get_commit" }, sampleCatalog, {});
  assert.equal(wrong.kind, "error");
  assert.equal(wrong.result.structuredContent.error_code, "WRONG_CATEGORY");
  assert.equal(wrong.result.structuredContent.expected_category, "joons_github");
});

test("unavailable executor is blocked on call but inspectable on describe", () => {
  const avail = { "files.read": { available: false, reason: "missing binary" } };
  const desc = resolveCompactCall("joons_files", { tool: "files.read", describe: true }, sampleCatalog, avail);
  assert.equal(desc.kind, "describe");
  assert.equal(desc.result.structuredContent.available, false);

  const call = resolveCompactCall("joons_files", { tool: "files.read", arguments: { path: "/a" } }, sampleCatalog, avail);
  assert.equal(call.kind, "error");
  assert.equal(call.result.structuredContent.error_code, "EXECUTOR_UNAVAILABLE");
});
