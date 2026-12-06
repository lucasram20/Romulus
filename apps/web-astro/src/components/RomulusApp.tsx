import { useEffect, useState } from "react";

import { workspaceConnection } from "~/state/workspaceConnection";

import { installTauriDesktopBridge, type TauriDesktopBridge } from "~/bridge/tauriDesktopBridge";
import DesktopBrowserHost from "~/components/DesktopBrowserHost";
import { CommandPalette } from "~/components/CommandPalette";
import { QuitHoldOverlay } from "~/components/QuitHoldOverlay";
import { RomulusBackdropLayer } from "~/components/RomulusBackdropLayer";
import { I18nProvider } from "~/i18n/I18nProvider";
import { RomulusRouterProvider } from "~/routes/router";
import { themeController } from "~/theme/themeStore";
import { romThemeStudioStore } from "~/theme/themeStudioStore";

/**
 * Root client island of the static shell. The Tauri bridge installs before
 * anything renders; theme, i18n, and the router mount above it. The desktop
 * browser host stays outside the router so Tauri child webviews survive route
 * transitions, exactly like `apps/web/src/AppRoot.tsx`.
 */
export default function RomulusApp() {
  const [bridge] = useState<TauriDesktopBridge | null>(() => installTauriDesktopBridge());

  useEffect(() => {
    themeController();
    romThemeStudioStore();
    void bridge?.revealWindow().catch(() => undefined);
    return workspaceConnection.start(bridge);
  }, [bridge]);

  return (
    <I18nProvider>
      <RomulusBackdropLayer />
      <RomulusRouterProvider />
      <DesktopBrowserHost tabId="workspace-shell" className="pointer-events-none fixed inset-0" />
      <CommandPalette />
      <QuitHoldOverlay />
    </I18nProvider>
  );
}
