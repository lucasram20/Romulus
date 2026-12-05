import { useEffect, useState } from "react";

import {
  installTauriDesktopBridge,
  type TauriDesktopBridge,
} from "~/bridge/tauriDesktopBridge";

/**
 * Root client island of the static shell. Installing the bridge happens in the
 * state initializer so `window.desktopBridge` exists before anything renders.
 */
export default function RomulusApp() {
  const [bridge] = useState<TauriDesktopBridge | null>(() => installTauriDesktopBridge());
  const [fullscreen, setFullscreen] = useState(() => bridge?.getWindowFullscreenState() ?? false);

  useEffect(() => {
    if (!bridge) return;
    return bridge.onWindowFullscreenStateChange(setFullscreen);
  }, [bridge]);

  const branding = bridge?.getAppBranding() ?? null;

  return (
    <main className="mx-auto flex min-h-dvh w-full max-w-3xl flex-col items-center justify-center gap-8 px-6 py-16">
      <header className="flex flex-col items-center gap-3 text-center">
        <img src="/romulus-mark.png" alt="Romulus mark" width={64} height={64} className="h-16 w-16" />
        <h1 className="text-4xl font-semibold tracking-tight">Rom</h1>
        <p className="text-muted-foreground max-w-md text-balance">
          Privacy-first control plane for coding agents. Zero telemetry, zero cloud.
        </p>
      </header>

      <section className="border-border bg-card text-card-foreground w-full rounded-lg border p-5">
        <h2 className="text-muted-foreground text-sm font-medium tracking-wide uppercase">
          Runtime
        </h2>
        <dl className="mt-3 grid grid-cols-[10rem_1fr] gap-x-4 gap-y-1 text-sm">
          <dt className="text-muted-foreground">Host</dt>
          <dd>{bridge ? "Tauri desktop" : "Browser (no desktop bridge)"}</dd>
          <dt className="text-muted-foreground">App</dt>
          <dd>{branding?.displayName ?? "Romulus"}</dd>
          <dt className="text-muted-foreground">Channel</dt>
          <dd>{branding?.stageLabel ?? "Nightly"}</dd>
          <dt className="text-muted-foreground">Fullscreen</dt>
          <dd>{fullscreen ? "on" : "off"}</dd>
        </dl>
      </section>

      <nav className="flex gap-4 text-sm">
        <a className="text-primary underline-offset-4 hover:underline" href="/privacy">
          Privacy
        </a>
        <a className="text-primary underline-offset-4 hover:underline" href="/licenses">
          Licenses
        </a>
      </nav>
    </main>
  );
}
