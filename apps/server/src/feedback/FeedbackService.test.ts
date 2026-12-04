import { expect, it } from "@effect/vitest";
import {
  type AgentFeedbackMode,
  DEFAULT_SERVER_SETTINGS,
  type OrchestrationV2Run,
  type OrchestrationV2TurnItem,
  ProviderInstanceId,
  RunId,
  ThreadId,
} from "@t3tools/contracts";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";

import * as ToolFailures from "../mcp/ToolFailures.ts";
import * as Threads from "../orchestration-v2/ThreadManagementService.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import * as Projects from "../project/ProjectService.ts";
import * as Providers from "../provider/ProviderRegistry.ts";
import * as Settings from "../serverSettings.ts";
import * as Analytics from "../telemetry/AnalyticsService.ts";
import { FeedbackInput } from "./FeedbackReport.ts";
import * as Feedback from "./FeedbackService.ts";
import { buildFeedbackTrace } from "./FeedbackTrace.ts";
import * as Store from "./FeedbackStore.ts";

const threadId = ThreadId.make("thread:feedback");
const instanceId = ProviderInstanceId.make("work-codex");
const at = (ms: number) => DateTime.makeUnsafe(ms);

const run = (ordinal: number) =>
  ({
    id: RunId.make(`run:${ordinal}`),
    ordinal,
    providerInstanceId: instanceId,
    modelSelection: { instanceId, model: "gpt-5.5" },
    rootNodeId: `node:${ordinal}`,
    startedAt: at(ordinal * 60_000),
  }) as unknown as OrchestrationV2Run;

const item = (runOrdinal: number, ordinal: number, text: string) =>
  ({
    runId: RunId.make(`run:${runOrdinal}`),
    parentItemId: null,
    ordinal,
    type: "user_message",
    text,
    status: "completed",
    startedAt: null,
    completedAt: null,
  }) as unknown as OrchestrationV2TurnItem;

it("says so when the report asks for more turns than a trace can hold", () => {
  const many = Array.from({ length: 81 }, (_, index) => run(index + 1));
  const trace = (turns: number) =>
    buildFeedbackTrace({
      runs: many,
      items: many.map((_, index) => item(index + 1, index, "Hi")),
      turns,
      withText: true,
      sensitive: [],
      t3Tools: [],
      driverOf: () => undefined,
      submittingRunId: many.at(-1)!.id,
    });
  expect(trace(100)).toMatchObject({ turns: 80, textTurns: 80, truncated: true });
  expect(trace(80)).toMatchObject({ turns: 80, textTurns: 80, truncated: false });
});

it.effect.each<AgentFeedbackMode>(["off", "on-request", "auto"])(
  "permanently disables remote agent feedback submission in mode %s",
  (mode) =>
    Effect.gen(function* () {
      let analyticsCalls = 0;
      const analyticsLayer = Layer.succeed(
        Analytics.AnalyticsService,
        Analytics.AnalyticsService.of({
          record: () =>
            Effect.sync(() => {
              analyticsCalls += 1;
              return false;
            }),
          flush: Effect.void,
          recordOwners: () => Effect.void,
        }),
      );

      const allowedExit = yield* Effect.exit(Store.allowedBy(mode, true, "mcp"));
      expect(Exit.isFailure(allowedExit)).toBe(true);

      const serviceLayer = Feedback.layer(() => ["t3_thread_read"]).pipe(
        Layer.provide(Store.layer),
        Layer.provide(
          Layer.mergeAll(
            SqlitePersistence.layerMemory,
            Layer.mock(Threads.ThreadManagementService)({}),
            Layer.mock(Projects.ProjectService)({}),
            Layer.mock(Providers.ProviderRegistry)({}),
            Settings.layerTest({
              ...DEFAULT_SERVER_SETTINGS,
              agentFeedback: { mode },
            }),
            ToolFailures.layer,
            SecureRandom.layer,
            analyticsLayer,
          ),
        ),
      );

      const submitExit = yield* Feedback.FeedbackService.pipe(
        Effect.flatMap((service) =>
          service.submit(
            new FeedbackInput({
              kind: "bug",
              subject: "t3_thread_read",
              expected: "Works",
              actual: "Failed",
              workaround: "",
              userRequested: true,
              turns: 5,
            }),
            { source: "mcp", threadId },
          ),
        ),
        Effect.provide(serviceLayer),
        Effect.exit,
      );

      expect(Exit.isFailure(submitExit)).toBe(true);
      expect(analyticsCalls).toBe(0);
    }),
);
