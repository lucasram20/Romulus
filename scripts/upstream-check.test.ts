import { describe, expect, it } from "@effect/vitest";
import {
  classifyUpstreamCommit,
  filterNewReleases,
  renderMarkdownReport,
  type UpstreamCheckReport,
} from "./upstream-check.ts";

describe("upstream-check", () => {
  it("excludes mobile-nitro-only commits", () => {
    const res = classifyUpstreamCommit({
      sha: "153eef2b4e1111111111",
      date: "2026-12-05",
      subject: "fix(mobile-nitro): send NUL for Ctrl+Space in terminal",
      files: ["apps/mobile-nitro/ios/TerminalView.swift"],
    });
    expect(res.category).toBe("skip-mobile-nitro");
    expect(res.portable).toBe(false);
  });

  it("keeps mixed mobile + mobile-nitro commits portable while flagging excluded hunks", () => {
    const res = classifyUpstreamCommit({
      sha: "aacb4972011111111111",
      date: "2026-12-05",
      subject: "fix(mobile): make generated videos easy to save on iOS",
      files: [
        "apps/mobile/src/components/VideoPreview.tsx",
        "apps/mobile-nitro/ios/VideoSaver.swift",
      ],
    });
    expect(res.category).toBe("port-mobile-shared");
    expect(res.portable).toBe(true);
    expect(res.targetSurfaces).toContain("apps/mobile");
    expect(res.excludedFiles).toEqual(["apps/mobile-nitro/ios/VideoSaver.swift"]);
  });

  it("excludes telemetry commits under zero-telemetry policy", () => {
    const res = classifyUpstreamCommit({
      sha: "c58ce1b30f1111111111",
      date: "2026-12-05",
      subject: "fix: keep configured endpoint URLs out of telemetry",
      files: ["apps/server/src/telemetry/AnalyticsService.ts"],
    });
    expect(res.category).toBe("skip-telemetry");
    expect(res.portable).toBe(false);
  });

  it("classifies server commits as port-rust-backend and web commits as port-web-astro", () => {
    const serverRes = classifyUpstreamCommit({
      sha: "333cad38031111111111",
      date: "2026-12-05",
      subject: "fix(server): stopped subagents no longer block file restore",
      files: ["apps/server/src/orchestration-v2/CheckpointRestoreSafety.ts"],
    });
    expect(serverRes.category).toBe("port-rust-backend");
    expect(serverRes.targetSurfaces).toEqual(["crates/*"]);

    const webRes = classifyUpstreamCommit({
      sha: "874e0ee0c81111111111",
      date: "2026-12-05",
      subject: "feat(web): Cmd+Enter sends and goes to the next thread",
      files: ["apps/web/src/components/chat/ChatComposer.tsx"],
    });
    expect(webRes.category).toBe("port-web-astro");
    expect(webRes.targetSurfaces).toEqual(["apps/web-astro"]);
  });

  it("filters only releases newer than lastReviewedRelease and renders markdown", () => {
    const releases = [
      {
        tagName: "v0.1.15-nightly.20261206.5799",
        name: "Nightly",
        publishedAt: "2026-12-06T03:00:00Z",
        prerelease: true,
        htmlUrl: "https://github.com/pingdotgg/t3code/releases/tag/v0.1.15-nightly.20261206.5799",
      },
      {
        tagName: "v0.1.14",
        name: "v0.1.14",
        publishedAt: "2026-12-05T20:33:28Z",
        prerelease: false,
        htmlUrl: "https://github.com/pingdotgg/t3code/releases/tag/v0.1.14",
      },
      {
        tagName: "v0.1.13",
        name: "v0.1.13",
        publishedAt: "2026-12-03T12:00:00Z",
        prerelease: false,
        htmlUrl: "https://github.com/pingdotgg/t3code/releases/tag/v0.1.13",
      },
    ];
    const newer = filterNewReleases(releases, "v0.1.13");
    expect(newer.map((r) => r.tagName)).toEqual(["v0.1.15-nightly.20261206.5799", "v0.1.14"]);

    const report: UpstreamCheckReport = {
      generatedAt: "2026-12-06T05:00:00Z",
      source: "git",
      config: {
        upstreamRepo: "pingdotgg/t3code",
        upstreamBranch: "main",
        lastReviewedCommit: "5a84b93f",
        lastReviewedRelease: "v0.1.13",
        updatedAt: "2026-12-06T00:00:00Z",
      },
      headCommit: "73223b1c29",
      totalCommits: 1,
      portableCount: 1,
      skippedCount: 0,
      newReleases: newer,
      commits: [
        classifyUpstreamCommit({
          sha: "73223b1c290000000000",
          date: "2026-12-05",
          subject: "perf(server): busy hosts no longer reload all Home chats",
          files: ["apps/server/src/orchestration-v2/ShellChangeLog.ts"],
        }),
      ],
    };
    const md = renderMarkdownReport(report);
    expect(md).toContain("Romulus Upstream Sync Report");
    expect(md).toContain("v0.1.14");
    expect(md).toContain("port-rust-backend");
    expect(md).toContain("audit:privacy");
  });
});
