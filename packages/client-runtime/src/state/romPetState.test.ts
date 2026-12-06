import { describe, expect, it } from "vite-plus/test";

import {
  deriveRomPetStageState,
  resolveRomPetId,
  ROM_PET_SLEEP_AFTER_IDLE_MS,
  ROM_PET_SUBAGENT_GROUP_LIMIT,
  type RomPetSubagentInput,
} from "./romPetState.ts";

const acpConfig = (agentId: string) => ({ config: { agentId } });

describe("resolveRomPetId", () => {
  it("keys strictly by provider harness, never by model family", () => {
    // Claude Opus 5.5 on the Antigravity CLI harness is Drift, not Quill.
    expect(
      resolveRomPetId({
        driver: "antigravity",
        providerInstanceId: "antigravity",
        instanceConfig: null,
      }),
    ).toBe("drift");
    expect(
      resolveRomPetId({
        driver: "claudeAgent",
        providerInstanceId: "claudeAgent",
        instanceConfig: null,
      }),
    ).toBe("quill");
    expect(
      resolveRomPetId({ driver: "claude", providerInstanceId: "claude", instanceConfig: null }),
    ).toBe("quill");
    expect(resolveRomPetId({ driver: "codex", providerInstanceId: "codex" })).toBe("folio");
    expect(resolveRomPetId({ driver: "cursor", providerInstanceId: "cursor" })).toBe("caret");
    expect(resolveRomPetId({ driver: "opencode", providerInstanceId: "opencode" })).toBe("shell");
    expect(resolveRomPetId({ driver: "grok", providerInstanceId: "grok" })).toBe("hugin");
    expect(resolveRomPetId({ driver: "kiro", providerInstanceId: "kiro" })).toBe("timber");
    expect(resolveRomPetId({ driver: "pi", providerInstanceId: "pi" })).toBe("pika");
    expect(resolveRomPetId({ driver: "muse", providerInstanceId: "muse" })).toBe("lyra");
    expect(resolveRomPetId({ driver: "fx", providerInstanceId: "fx" })).toBe("flux");
  });

  it("resolves acpRegistry instances through agent ids, instance ids, and acp: ids", () => {
    expect(
      resolveRomPetId({
        driver: "acpRegistry",
        providerInstanceId: "acpRegistry_mistral_vibe",
        instanceConfig: null,
      }),
    ).toBe("gust");
    expect(
      resolveRomPetId({
        driver: "acpRegistry",
        providerInstanceId: "acp:mistral-vibe",
        instanceConfig: null,
      }),
    ).toBe("gust");
    expect(
      resolveRomPetId({
        driver: "acpRegistry",
        providerInstanceId: "acpRegistry_devin",
        instanceConfig: acpConfig("mistral-vibe"),
      }),
    ).toBe("gust");
    expect(
      resolveRomPetId({
        driver: "acpRegistry",
        providerInstanceId: "acpRegistry_claude",
        instanceConfig: null,
      }),
    ).toBe("quill");
  });

  it("falls back to Relay for unknown harnesses and agents, Lupa for no driver", () => {
    expect(
      resolveRomPetId({
        driver: "acpRegistry",
        providerInstanceId: "acpRegistry_kimi-code",
        instanceConfig: acpConfig("kimi-code"),
      }),
    ).toBe("relay");
    expect(resolveRomPetId({ driver: "replay", providerInstanceId: "replay" })).toBe("relay");
    expect(resolveRomPetId({ driver: "devin", providerInstanceId: "devin" })).toBe("relay");
    expect(resolveRomPetId({ driver: null, providerInstanceId: null })).toBe("lupa");
    expect(resolveRomPetId({ driver: "", providerInstanceId: null })).toBe("lupa");
    expect(resolveRomPetId({ driver: "ClaudeAgent", providerInstanceId: null })).toBe("quill");
  });
});

const subagent = (overrides: Partial<RomPetSubagentInput>): RomPetSubagentInput => ({
  providerInstanceId: "claudeAgent",
  driver: "claudeAgent",
  status: "running",
  ...overrides,
});

describe("deriveRomPetStageState", () => {
  const main = { driver: "claudeAgent", providerInstanceId: "claudeAgent", instanceConfig: null };

  it("poses the pet by thread activity and node kind", () => {
    expect(deriveRomPetStageState({ activity: "working", mainProvider: main })).toMatchObject({
      petId: "quill",
      pose: "focus",
      statusIcon: "thinking",
    });
    expect(
      deriveRomPetStageState({
        activity: "working",
        activeNodeKind: "tool_call",
        mainProvider: main,
      }),
    ).toMatchObject({ pose: "focus", statusIcon: "tool" });
    expect(
      deriveRomPetStageState({
        activity: "working",
        activeNodeKind: "command_execution",
        mainProvider: main,
      }),
    ).toMatchObject({ pose: "focus", statusIcon: "tool" });
    expect(
      deriveRomPetStageState({
        activity: "working",
        activeNodeKind: "subagent",
        mainProvider: main,
      }),
    ).toMatchObject({ pose: "ponder", statusIcon: "thinking" });
    expect(deriveRomPetStageState({ activity: "approval", mainProvider: main })).toMatchObject({
      pose: "alert",
      statusIcon: "approval",
    });
    expect(deriveRomPetStageState({ activity: "input", mainProvider: main })).toMatchObject({
      pose: "alert",
      statusIcon: "question",
    });
    expect(deriveRomPetStageState({ activity: "idle", mainProvider: main })).toMatchObject({
      pose: "sit",
      statusIcon: null,
    });
  });

  it("celebrates settled runs and slumps over bad ones until the pet falls asleep", () => {
    expect(
      deriveRomPetStageState({ activity: "idle", runOutcome: "completed", mainProvider: main }),
    ).toMatchObject({ pose: "cheer", statusIcon: "done" });
    expect(
      deriveRomPetStageState({ activity: "idle", runOutcome: "failed", mainProvider: main }),
    ).toMatchObject({ pose: "slump", statusIcon: "error" });
    expect(
      deriveRomPetStageState({ activity: "idle", runOutcome: "cancelled", mainProvider: main }),
    ).toMatchObject({ pose: "slump", statusIcon: "error" });
    expect(
      deriveRomPetStageState({
        activity: "idle",
        runOutcome: "failed",
        idleMs: ROM_PET_SLEEP_AFTER_IDLE_MS - 1,
        mainProvider: main,
      }),
    ).toMatchObject({ pose: "slump", statusIcon: "error", sleeping: false });
    expect(
      deriveRomPetStageState({
        activity: "idle",
        runOutcome: "failed",
        idleMs: ROM_PET_SLEEP_AFTER_IDLE_MS,
        mainProvider: main,
      }),
    ).toMatchObject({ pose: "curl", statusIcon: "sleep", sleeping: true });
  });

  it("groups subagents by provider with urgency ordering and overflow", () => {
    const state = deriveRomPetStageState({
      activity: "working",
      mainProvider: main,
      subagents: [
        subagent({ providerInstanceId: "grok", driver: "grok", status: "cancelled" }),
        subagent({ providerInstanceId: "grok", driver: "grok", status: "running" }),
        subagent({ providerInstanceId: "codex", driver: "codex", status: "completed" }),
        subagent({ providerInstanceId: "codex", driver: "codex", status: "running" }),
        subagent({ providerInstanceId: "codex", driver: "codex", status: "waiting" }),
        subagent({ providerInstanceId: "claudeAgent", driver: "claudeAgent", status: "running" }),
        subagent({ providerInstanceId: "pi", driver: "pi", status: "failed" }),
        subagent({ providerInstanceId: "kiro", driver: "kiro", status: "idle", idleMs: 9_999 }),
        subagent({ providerInstanceId: "fx", driver: "fx", status: "running", thinking: true }),
        subagent({ providerInstanceId: "muse", driver: "muse", status: "interrupted" }),
        subagent({ providerInstanceId: "opencode", driver: "opencode", status: "running" }),
      ],
    });

    expect(state.subagentGroups).toHaveLength(ROM_PET_SUBAGENT_GROUP_LIMIT);
    expect(state.subagentGroups.map((group) => group.petId)).toEqual(["folio", "pika", "hugin"]);
    // The waiting Codex group sorts first, the failed Pi group second, and Grok's merged
    // cancelled+running group third; the rest fold into the overflow count.
    expect(state.subagentOverflowCount).toBe(5);

    expect(state.subagentGroups[0]).toMatchObject({
      petId: "folio",
      providerInstanceId: "codex",
      count: 3,
      urgency: "waiting",
    });
    expect(state.subagentGroups[1]).toMatchObject({ petId: "pika", count: 1, urgency: "error" });
    expect(state.subagentGroups[2]).toMatchObject({
      petId: "hugin",
      providerInstanceId: "grok",
      count: 2,
      urgency: "working",
    });
  });

  it("shows the coordinator only when two distinct provider harnesses are active", () => {
    const solo = deriveRomPetStageState({
      activity: "working",
      mainProvider: main,
      subagents: [
        subagent({ providerInstanceId: "claudeAgent", driver: "claudeAgent", status: "running" }),
      ],
    });
    expect(solo.showCoordinator).toBe(false);

    const duo = deriveRomPetStageState({
      activity: "working",
      mainProvider: main,
      subagents: [subagent({ providerInstanceId: "codex", driver: "codex", status: "running" })],
    });
    expect(duo.showCoordinator).toBe(true);
    expect(duo.coordinatorPetId).toBe("lupa");

    // A settled subagent never counts as a second active harness.
    const settled = deriveRomPetStageState({
      activity: "working",
      mainProvider: main,
      subagents: [subagent({ providerInstanceId: "codex", driver: "codex", status: "completed" })],
    });
    expect(settled.showCoordinator).toBe(false);
  });

  it("counts a provider harness as active only while it is really working", () => {
    const waitingElsewhere = deriveRomPetStageState({
      activity: "working",
      mainProvider: main,
      subagents: [subagent({ providerInstanceId: "codex", driver: "codex", status: "waiting" })],
    });
    expect(waitingElsewhere.showCoordinator).toBe(true);
    expect(waitingElsewhere.petId).toBe("quill");

    // The main harness is idle, so a lone waiting subagent is still just one active provider.
    const idleMain = deriveRomPetStageState({
      activity: "idle",
      mainProvider: main,
      subagents: [subagent({ providerInstanceId: "codex", driver: "codex", status: "waiting" })],
    });
    expect(idleMain.showCoordinator).toBe(false);
  });

  it("stages Lupa for the coordinator when no provider drives the thread", () => {
    expect(deriveRomPetStageState({ activity: "idle" })).toMatchObject({
      petId: "lupa",
      pose: "sit",
      showCoordinator: false,
    });
  });
});
