import type { DesktopBridge } from "@t3tools/contracts";

import { isTauriRuntime } from "~/bridge/environment";
import {
  ENVIRONMENT_DESCRIPTOR_PATH,
  resolveRpcEndpoints,
  type RpcEndpoints,
} from "~/rpc/endpoints";
import { RomRpcClient, fetchEnvironmentJson, type ConnectionState } from "~/rpc/romRpcClient";
import {
  workspaceStore,
  type ThreadContextUsageSnapshot,
  type ThreadLinkedItem,
  type ThreadTurnTimingSnapshot,
} from "~/state/workspaceStore";
import type { ThreadGoal } from "~/state/threadControls";
import type { PendingBackgroundTaskLike } from "~/state/threadStatus";
import type { ExecutionEnvironmentDescriptor } from "@t3tools/contracts";

/**
 * Wires the Effect-RPC client into the workspace store: endpoint resolution,
 * descriptor + shell hydration, and connection-status bookkeeping.
 */

export interface ShellSnapshotLike {
  readonly projects: ReadonlyArray<{
    readonly id: string;
    readonly title: string;
    readonly workspaceRoot: string;
    readonly pinnedAt?: string | null;
    readonly archivedAt?: string | null;
  }>;
  readonly threads: ReadonlyArray<{
    readonly id: string;
    readonly projectId: string;
    readonly title: string;
    readonly status?: string | null;
    readonly pinnedAt?: string | null;
    readonly archivedAt?: string | null;
    readonly settledAt?: string | null;
    readonly snoozedUntil?: string | null;
    readonly updatedAt: string;
    readonly itemCount?: number | null;
    readonly unread?: boolean;
    readonly runningSubagentCount?: number;
    readonly pendingBackgroundTasks?: ReadonlyArray<PendingBackgroundTaskLike>;
    readonly worktreePath?: string | null;
    readonly providerDriver?: string | null;
    readonly provider?: string | null;
    readonly defaultProvider?: string | null;
    readonly providerInstanceId?: string | null;
    readonly model?: string | null;
    readonly activity?: string | null;
    readonly contextWindowOption?: "1m" | "200k" | null;
    readonly contextUsage?:
      | (ThreadContextUsageSnapshot & {
          readonly cachedInputTokens?: number | null;
        })
      | null;
    readonly timing?: ThreadTurnTimingSnapshot | null;
    readonly lastTurnTiming?: ThreadTurnTimingSnapshot | null;
    readonly subagents?: ReadonlyArray<{
      readonly id: string;
      readonly provider?: string | null;
      readonly driver?: string | null;
      readonly providerInstanceId?: string | null;
      readonly displayName?: string | null;
      readonly status: string;
    }> | null;
    readonly goal?: ThreadGoal | null;
    readonly pullRequests?: ReadonlyArray<ThreadLinkedItem>;
    readonly issues?: ReadonlyArray<ThreadLinkedItem>;
  }>;
}

export interface WorkspaceConnection {
  /** Starts (or restarts) the connection; returns a disposer. */
  readonly start: (bridge: DesktopBridge | null) => () => void;
  readonly client: () => RomRpcClient | null;
}

export async function hydrateWorkspaceFromServer(
  endpoints: RpcEndpoints,
  store: typeof workspaceStore,
  bearerToken?: string | null,
): Promise<void> {
  store.getState().setConnectionStatus("connecting");
  const descriptor = await fetchEnvironmentJson<ExecutionEnvironmentDescriptor>(
    endpoints,
    ENVIRONMENT_DESCRIPTOR_PATH,
    { bearerToken: bearerToken ?? null },
  );
  if (descriptor !== null) store.getState().setDescriptor(descriptor);

  const snapshot = await fetchEnvironmentJson<ShellSnapshotLike>(
    endpoints,
    "/api/orchestration/shell",
    {
      bearerToken: bearerToken ?? null,
    },
  );
  if (snapshot !== null) {
    store.getState().syncProjects(
      snapshot.projects.map((project) => ({
        id: project.id,
        title: project.title,
        workspaceRoot: project.workspaceRoot,
        pinnedAt: project.pinnedAt ?? null,
        archivedAt: project.archivedAt ?? null,
      })),
    );
    store.getState().syncThreads(
      snapshot.threads.map((thread) => ({
        id: thread.id,
        projectId: thread.projectId,
        title: thread.title,
        status: thread.status ?? "idle",
        pinnedAt: thread.pinnedAt ?? null,
        archivedAt: thread.archivedAt ?? null,
        settledAt: thread.settledAt ?? null,
        snoozedUntil: thread.snoozedUntil ?? null,
        updatedAt: thread.updatedAt,
        itemCount: thread.itemCount ?? 0,
        ...(thread.unread !== undefined ? { unread: thread.unread } : {}),
        ...(thread.runningSubagentCount !== undefined
          ? { runningSubagentCount: thread.runningSubagentCount }
          : {}),
        ...(thread.pendingBackgroundTasks !== undefined
          ? { pendingBackgroundTasks: thread.pendingBackgroundTasks }
          : {}),
        ...(thread.worktreePath !== undefined ? { worktreePath: thread.worktreePath } : {}),
        ...(thread.providerDriver !== undefined ||
        thread.provider !== undefined ||
        thread.defaultProvider !== undefined
          ? {
              providerDriver:
                thread.providerDriver ?? thread.provider ?? thread.defaultProvider ?? null,
            }
          : {}),
        ...(thread.providerInstanceId !== undefined
          ? { providerInstanceId: thread.providerInstanceId }
          : {}),
        ...(thread.model !== undefined ? { model: thread.model } : {}),
        ...(thread.contextWindowOption !== undefined
          ? { contextWindowOption: thread.contextWindowOption }
          : {}),
        ...(thread.contextUsage !== undefined && thread.contextUsage !== null
          ? {
              contextUsage: {
                usedTokens: thread.contextUsage.usedTokens,
                ...(thread.contextUsage.maxTokens !== undefined
                  ? { maxTokens: thread.contextUsage.maxTokens }
                  : {}),
                ...(thread.contextUsage.cachedTokens !== undefined ||
                thread.contextUsage.cachedInputTokens !== undefined
                  ? {
                      cachedTokens:
                        thread.contextUsage.cachedTokens ??
                        thread.contextUsage.cachedInputTokens ??
                        0,
                    }
                  : {}),
                ...(thread.contextUsage.outputTokens !== undefined
                  ? { outputTokens: thread.contextUsage.outputTokens }
                  : {}),
                ...(thread.contextUsage.maxOutputTokens !== undefined
                  ? { maxOutputTokens: thread.contextUsage.maxOutputTokens }
                  : {}),
                ...(thread.contextUsage.autoCompactTokens !== undefined
                  ? { autoCompactTokens: thread.contextUsage.autoCompactTokens }
                  : {}),
              },
            }
          : {}),
        ...(thread.lastTurnTiming !== undefined || thread.timing !== undefined
          ? { lastTurnTiming: thread.lastTurnTiming ?? thread.timing ?? null }
          : {}),
        ...(thread.subagents !== undefined && thread.subagents !== null
          ? {
              subagents: thread.subagents.map((sub) => ({
                id: sub.id,
                provider: sub.provider ?? sub.driver ?? "acp",
                ...(sub.providerInstanceId !== undefined && sub.providerInstanceId !== null
                  ? { providerInstanceId: sub.providerInstanceId }
                  : {}),
                ...(sub.displayName !== undefined && sub.displayName !== null
                  ? { displayName: sub.displayName }
                  : {}),
                status: sub.status,
              })),
            }
          : {}),
        ...(thread.activity !== undefined && thread.activity !== null
          ? { status: thread.activity }
          : {}),
        ...(thread.goal !== undefined ? { goal: thread.goal } : {}),
        ...(thread.pullRequests !== undefined ? { pullRequests: thread.pullRequests } : {}),
        ...(thread.issues !== undefined ? { issues: thread.issues } : {}),
      })),
    );
  }
  store.getState().setConnectionStatus("open");
}

interface WarmableDesktopBridge extends DesktopBridge {
  readonly warmup?: () => Promise<void>;
}

function selectPrimaryBootstrapToken(
  bootstraps: readonly {
    readonly id: string;
    readonly httpBaseUrl: string | null;
    readonly wsBaseUrl: string | null;
    readonly bootstrapToken?: string;
  }[],
): string | null {
  const primary =
    bootstraps.find(
      (b) => (b.id === "primary" || b.id === "wsl:default") && b.httpBaseUrl && b.wsBaseUrl,
    ) ?? bootstraps.find((b) => b.httpBaseUrl && b.wsBaseUrl);
  const token = primary?.bootstrapToken;
  return typeof token === "string" && token.length > 0 ? token : null;
}

export function createWorkspaceConnection(
  store: typeof workspaceStore = workspaceStore,
): WorkspaceConnection {
  let client: RomRpcClient | null = null;

  return {
    client: () => client,
    start: (bridge) => {
      client?.close();
      client = null;
      let disposed = false;
      let activeRpc: RomRpcClient | null = null;

      const connectWith = (endpoints: RpcEndpoints | null, bearerToken: string | null): void => {
        if (disposed) return;
        if (endpoints === null) {
          store.getState().setConnectionStatus("closed", "No serving origin");
          return;
        }
        const rpc = new RomRpcClient(
          { endpoints, bearerToken },
          {
            onStateChange: (state: ConnectionState) => {
              store.getState().setConnectionStatus(state);
            },
            onNotification: (tag, payload) => {
              const record: Record<string, unknown> =
                typeof payload === "object" && payload !== null
                  ? (payload as Record<string, unknown>)
                  : {};
              const threadId = record["threadId"];
              if (tag === "orchestration.subscribeThread" && typeof threadId === "string") {
                store.getState().openThread(threadId);
              }
            },
            onDefect: (defect) => {
              const message = defect["message"];
              store
                .getState()
                .setConnectionStatus("reconnecting", typeof message === "string" ? message : null);
            },
          },
        );
        activeRpc = rpc;
        client = rpc;
        rpc.connect();
        void hydrateWorkspaceFromServer(endpoints, store, bearerToken).catch((cause: unknown) => {
          if (disposed) return;
          const message = cause instanceof Error ? cause.message : String(cause);
          store.getState().setConnectionStatus("failed", message);
        });
      };

      if (bridge !== null && isTauriRuntime()) {
        store.getState().setConnectionStatus("connecting");
        const warmable = bridge as WarmableDesktopBridge;
        void (async () => {
          if (typeof warmable.warmup === "function") {
            await warmable.warmup().catch(() => undefined);
          }
          if (disposed) return;
          const bootstraps = bridge.getLocalEnvironmentBootstraps();
          const endpoints = resolveRpcEndpoints({ bootstraps, tauriRuntime: true });
          const bearerToken =
            selectPrimaryBootstrapToken(bootstraps) ??
            (await bridge.getLocalEnvironmentBearerToken().catch(() => null));
          connectWith(endpoints, bearerToken);
        })();
      } else {
        connectWith(resolveRpcEndpoints(), null);
      }

      return () => {
        disposed = true;
        activeRpc?.close();
        if (activeRpc !== null && client === activeRpc) client = null;
      };
    },
  };
}

/** The app's singleton connection. */
export const workspaceConnection = createWorkspaceConnection();
