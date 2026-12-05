import { describe, expect, test } from "bun:test";

import { diffStats, parseUnifiedDiff } from "~/components/DiffPanel";

/**
 * Unified-diff parsing for the thread diff drawer. `git diff` output carries
 * file headers, extended headers (`index`, mode, rename), and hunks; only hunk
 * lines are content, and the drawer colors additions and deletions from them.
 */

const GIT_DIFF = [
  "diff --git a/src/app.ts b/src/app.ts",
  "index 1a2b3c4..5d6e7f8 100644",
  "--- a/src/app.ts",
  "+++ b/src/app.ts",
  "@@ -1,3 +1,4 @@",
  " const a = 1;",
  "-const b = 2;",
  "+const b = 3;",
  "+const c = 4;",
  " export {};",
].join("\n");

describe("parseUnifiedDiff", () => {
  test("splits files and classifies hunk lines", () => {
    const files = parseUnifiedDiff(GIT_DIFF);
    expect(files).toHaveLength(1);
    expect(files[0]?.path).toBe("src/app.ts");
    expect(files[0]?.lines).toEqual([
      { kind: "meta", text: "index 1a2b3c4..5d6e7f8 100644" },
      { kind: "meta", text: "@@ -1,3 +1,4 @@" },
      { kind: "context", text: "const a = 1;" },
      { kind: "del", text: "const b = 2;" },
      { kind: "add", text: "const b = 3;" },
      { kind: "add", text: "const c = 4;" },
      { kind: "context", text: "export {};" },
    ]);
  });

  test("keeps extended headers out of the content rows", () => {
    const files = parseUnifiedDiff(GIT_DIFF);
    const context = files[0]?.lines.filter((line) => line.kind === "context") ?? [];
    expect(context.map((line) => line.text)).toEqual(["const a = 1;", "export {};"]);
  });

  test("handles several files in one diff", () => {
    const twoFiles = [
      GIT_DIFF,
      "diff --git a/README.md b/README.md",
      "new file mode 100644",
      "--- /dev/null",
      "+++ b/README.md",
      "@@ -0,0 +1,1 @@",
      "+hello",
    ].join("\n");
    const files = parseUnifiedDiff(twoFiles);
    expect(files.map((file) => file.path)).toEqual(["src/app.ts", "README.md"]);
    expect(files[1]?.lines.at(-1)).toEqual({ kind: "add", text: "hello" });
  });

  test("a diff without a git header still learns the path from +++", () => {
    const bare = ["--- a/only.txt", "+++ b/only.txt", "@@ -1 +1 @@", "-old", "+new"].join("\n");
    const files = parseUnifiedDiff(bare);
    expect(files).toHaveLength(1);
    expect(files[0]?.path).toBe("only.txt");
    expect(files[0]?.lines).toEqual([
      { kind: "meta", text: "@@ -1 +1 @@" },
      { kind: "del", text: "old" },
      { kind: "add", text: "new" },
    ]);
  });

  test("strips tabs and timestamps from a bare file header", () => {
    const bare = [
      "--- a/old.txt\t2026-01-01 00:00:00",
      "+++ b/new.txt\t2026-01-02 00:00:00",
      "@@ -1 +1 @@",
      "-old",
      "+new",
    ].join("\n");
    expect(parseUnifiedDiff(bare)[0]?.path).toBe("new.txt");
  });

  test("a trailing newline does not add a row", () => {
    const files = parseUnifiedDiff(`${GIT_DIFF}\n`);
    expect(files[0]?.lines.at(-1)).toEqual({ kind: "context", text: "export {};" });
    expect(files[0]?.lines).toHaveLength(7);
  });

  test("an empty or prefix-free diff yields no files", () => {
    expect(parseUnifiedDiff("")).toEqual([]);
    expect(parseUnifiedDiff("just prose\nwith lines")).toEqual([]);
  });

  test("a malformed git header falls back to the +++ path", () => {
    const files = parseUnifiedDiff(
      ["diff --git a/lonely.txt", "--- a/lonely.txt", "+++ b/lonely.txt", "@@ -1 +1 @@", "-a", "+b"].join(
        "\n",
      ),
    );
    expect(files[0]?.path).toBe("lonely.txt");
  });

  test("a headerless hunk body is ignored before any file", () => {
    expect(parseUnifiedDiff("@@ -1 +1 @@\n-a\n+b")).toEqual([]);
  });
});

describe("diffStats", () => {
  test("counts additions and deletions across files", () => {
    expect(diffStats(parseUnifiedDiff(GIT_DIFF))).toEqual({ additions: 2, deletions: 1 });
  });

  test("is zero for an empty diff", () => {
    expect(diffStats([])).toEqual({ additions: 0, deletions: 0 });
  });
});
