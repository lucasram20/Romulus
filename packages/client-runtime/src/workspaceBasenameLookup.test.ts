import { describe, expect, it } from "vite-plus/test";

import { agentWorkingDirectories } from "./workspaceBasenameLookup.ts";

describe("agentWorkingDirectories", () => {
  const dirs = (...commands: ReadonlyArray<string>) => {
    const reply = { sourceThreadId: "t1", sourceItemId: "reply" };
    return agentWorkingDirectories(
      [
        ...commands.map((input, index) => ({
          sourceThreadId: "t1",
          sourceItemId: `cmd-${index}`,
          item: { type: "command_execution", input },
        })),
        { ...reply, item: { type: "assistant_message" } },
      ],
      reply,
    );
  };

  it("finds cd targets after a shell here-string while stopping before a here-document", () => {
    expect(dirs('cat <<< "text"; cd /work/repo-c\npwd')).toEqual(["/work/repo-c"]);
    expect(
      dirs(
        "cd /work/d",
        "cat <<EOF > notes\ncd /work/k\nEOF",
        "cat <<<text; cat <<-EOF\n\tcd /work/m\n\tEOF",
      ),
    ).toEqual(["/work/d"]);
  });
});
