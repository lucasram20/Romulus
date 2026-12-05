import { Link } from "@tanstack/react-router";
import { useState } from "react";

import { isTauriRuntime } from "~/bridge/environment";
import { useI18n } from "~/i18n/I18nProvider";
import { resolveRpcEndpoints } from "~/rpc/endpoints";
import { workspaceStore } from "~/state/workspaceStore";

/**
 * Onboarding at `/welcome`: pair the local environment (desktop bridge
 * bootstraps) or enter a remote server URL. Only client-side state changes
 * here; actual credential exchange goes through the connection layer.
 */

export type PairingTarget =
  | { readonly kind: "local" }
  | { readonly kind: "remote"; readonly origin: string };

export function resolvePairingOrigin(input: {
  readonly kind: "local" | "remote";
  readonly remoteOrigin?: string;
  readonly origin?: string | null;
  readonly bootstraps?: ReadonlyArray<{ readonly id: string; readonly httpBaseUrl: string | null; readonly wsBaseUrl: string | null }>;
  readonly tauriRuntime?: boolean;
}): string | null {
  if (input.kind === "remote") {
    const origin = input.remoteOrigin?.trim();
    return origin === undefined || origin === "" ? null : origin.replace(/\/+$/, "");
  }
  const endpoints = resolveRpcEndpoints({
    ...(input.origin !== undefined ? { origin: input.origin } : {}),
    ...(input.bootstraps !== undefined ? { bootstraps: input.bootstraps } : {}),
    ...(input.tauriRuntime !== undefined ? { tauriRuntime: input.tauriRuntime } : {}),
  });
  return endpoints?.httpBaseUrl ?? null;
}

export function WelcomeView() {
  const { t } = useI18n();
  const [remoteOrigin, setRemoteOrigin] = useState("");
  const [pairing, setPairing] = useState<PairingTarget | null>(null);

  const pairLocal = () => {
    const origin = resolvePairingOrigin({ kind: "local" });
    if (origin === null) return;
    setPairing({ kind: "local" });
    workspaceStore.getState().setConnectionStatus("connecting");
    workspaceStore.getState().setDescriptor(null);
  };

  const pairRemote = () => {
    const origin = resolvePairingOrigin({ kind: "remote", remoteOrigin });
    if (origin === null) return;
    setPairing({ kind: "remote", origin });
    workspaceStore.getState().setConnectionStatus("connecting");
  };

  const desktop = isTauriRuntime();

  return (
    <div className="mx-auto flex w-full max-w-lg flex-col gap-6 p-8">
      <header className="flex flex-col items-center gap-2 text-center">
        <img src="/romulus-mark.png" alt="" width={56} height={56} className="h-14 w-14" />
        <h1 className="text-xl font-semibold tracking-tight">{t("welcome.title")}</h1>
        <p className="text-muted-foreground text-sm">{t("welcome.detail")}</p>
      </header>

      <section className="border-border bg-card rounded-lg border p-4">
        <h2 className="text-sm font-semibold">{t("welcome.pairLocal")}</h2>
        <p className="text-muted-foreground mt-1 text-xs">
          {desktop
            ? "The desktop shell exposes a local environment with an in-process server."
            : "Open the desktop app, or serve this workspace from the rom CLI."}
        </p>
        <button
          type="button"
          className="bg-primary text-primary-foreground mt-3 rounded-md px-3 py-1.5 text-sm font-medium disabled:opacity-50"
          disabled={pairing !== null}
          onClick={pairLocal}
        >
          {t("welcome.pairLocal")}
        </button>
      </section>

      <section className="border-border bg-card rounded-lg border p-4">
        <h2 className="text-sm font-semibold">{t("welcome.pairRemote")}</h2>
        <p className="text-muted-foreground mt-1 text-xs">
          LAN, Tailscale, or SSH tunnel — any origin that serves the same API.
        </p>
        <div className="mt-3 flex gap-2">
          <input
            value={remoteOrigin}
            onChange={(event) => setRemoteOrigin(event.target.value)}
            placeholder="http://100.64.0.2:5733"
            className="border-border bg-background min-w-0 flex-1 rounded-md border px-2 py-1.5 font-mono text-xs"
            aria-label="Remote server origin"
          />
          <button
            type="button"
            className="border-border rounded-md border px-3 py-1.5 text-sm disabled:opacity-50"
            disabled={pairing !== null || remoteOrigin.trim() === ""}
            onClick={pairRemote}
          >
            {t("welcome.pairRemote")}
          </button>
        </div>
      </section>

      <footer className="flex justify-between text-sm">
        <Link className="text-primary hover:underline" to="/">
          {t("nav.workspace")}
        </Link>
        <a className="text-primary hover:underline" href="/privacy">
          {t("nav.privacy")}
        </a>
      </footer>
    </div>
  );
}
