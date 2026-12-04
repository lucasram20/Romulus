import type { ThreadId } from "@t3tools/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";

import {
  type FeedbackAwaitingApproval,
  type FeedbackInput,
  type FeedbackLimitError,
  type FeedbackNotRequestedError,
  FeedbackOffError,
  type FeedbackReport,
  type FeedbackSource,
  type FeedbackStorageError,
} from "./FeedbackReport.ts";

/** A requested report needs a thread with an active turn to show the user its card. */
export class FeedbackApprovalError extends Schema.TaggedError<FeedbackApprovalError>()(
  "FeedbackApprovalError",
  {},
) {
  override get message() {
    return "A report the user asks for is shown to them for approval in their thread, and this call has no active thread turn, so nothing was sent.";
  }
}

export interface FeedbackCaller {
  readonly source: FeedbackSource;
  readonly threadId?: ThreadId;
}

export class FeedbackService extends Context.Service<
  FeedbackService,
  {
    /** Remote agent feedback reporting is permanently disabled in Romulus. */
    readonly submit: (
      input: FeedbackInput,
      caller: FeedbackCaller,
    ) => Effect.Effect<
      FeedbackReport | FeedbackAwaitingApproval,
      | FeedbackOffError
      | FeedbackNotRequestedError
      | FeedbackApprovalError
      | FeedbackLimitError
      | FeedbackStorageError
    >;
  }
>()("t3/feedback/FeedbackService") {}

const make = Effect.fn("FeedbackService.make")(function* (
  _mcpToolNames: () => ReadonlyArray<string>,
) {
  const submit = Effect.fn("FeedbackService.submit")(function* (
    _input: FeedbackInput,
    _caller: FeedbackCaller,
  ) {
    return yield* new FeedbackOffError({});
  });

  return FeedbackService.of({ submit });
});

export const layer = (mcpToolNames: () => ReadonlyArray<string>) =>
  Layer.effect(FeedbackService, make(mcpToolNames));
