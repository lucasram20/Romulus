import { assert, describe, it } from "@effect/vitest";

import { redactProcessCommand } from "./CommandRedaction.ts";

describe("redactProcessCommand", () => {
  it("redacts sensitive CLI flag values in both space-separated and equals forms", () => {
    const raw =
      "node server.js --token supersecret --api-key=sk-proj-12345 --password hunter2 --port 3000";
    assert.strictEqual(
      redactProcessCommand(raw),
      "node server.js --token [REDACTED] --api-key=[REDACTED] --password [REDACTED] --port 3000",
    );
  });

  it("redacts environment assignments, authorization headers, URL credentials, and known token prefixes", () => {
    const raw =
      "OPENAI_API_KEY=sk-abc123456789 curl -H Authorization: Bearer eyJhbGciOiJIUzI1NiJ9 https://alice:s3cr3t@git.example.com/repo.git ghp_abcdefghijklmnopqrstuvwxyz123456";
    const redacted = redactProcessCommand(raw);

    assert.isFalse(redacted.includes("sk-abc123456789"));
    assert.isFalse(redacted.includes("eyJhbGciOiJIUzI1NiJ9"));
    assert.isFalse(redacted.includes("s3cr3t"));
    assert.isFalse(redacted.includes("ghp_abcdefghijklmnopqrstuvwxyz123456"));
    assert.isTrue(redacted.includes("OPENAI_API_KEY=[REDACTED]"));
    assert.isTrue(redacted.includes("https://alice:[REDACTED]@git.example.com/repo.git"));
    assert.isTrue(redacted.includes("curl"));
  });

  it("preserves ordinary non-secret command lines unchanged", () => {
    const raw = "/usr/bin/node /app/dist/server.mjs --port 3773 --type=renderer --host 127.0.0.1";
    assert.strictEqual(redactProcessCommand(raw), raw);
  });
});
