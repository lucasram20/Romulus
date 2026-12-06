import { RouterProvider } from "@tanstack/react-router";

import { TauriWindowControlsOverlay } from "./bridge/tauriWindowChrome";
import { ElectronBrowserHost } from "./browser/ElectronBrowserHost";
import { QuitHoldOverlay } from "./components/QuitHoldOverlay";
import { RomulusBackdropLayer } from "./components/RomulusBackdropLayer";
import { I18nProvider } from "./i18n/I18nProvider";
import { AppAtomRegistryProvider } from "./rpc/atomRegistry";
import type { AppRouter } from "./router";

// Keep webviews outside the router but inside its atom registry so route changes preserve them.
export function AppRoot({ router }: { readonly router: AppRouter }) {
  return (
    <I18nProvider>
      <AppAtomRegistryProvider>
        <RomulusBackdropLayer />
        <RouterProvider router={router} />
        <ElectronBrowserHost />
        <QuitHoldOverlay />
        <TauriWindowControlsOverlay />
      </AppAtomRegistryProvider>
    </I18nProvider>
  );
}
