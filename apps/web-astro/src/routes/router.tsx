import {
  createBrowserHistory,
  createMemoryHistory,
  createRootRoute,
  createRoute,
  createRouter,
  Link,
  Outlet,
  RouterProvider,
  useNavigate,
} from "@tanstack/react-router";
import { useEffect, useState, useSyncExternalStore, type ReactNode } from "react";

import { SettingsView } from "~/components/SettingsView";
import { ThreadView } from "~/components/ThreadView";
import { UsageDashboardView } from "~/components/UsageDashboardView";
import { WelcomeView } from "~/components/WelcomeView";
import { WorkspaceView } from "~/components/WorkspaceView";
import { useI18n } from "~/i18n/I18nProvider";
import { workspaceStore } from "~/state/workspaceStore";
import { themeController } from "~/theme/themeStore";

/**
 * Code-based TanStack Router tree for the static Astro SPA: `/`, the full
 * thread view, settings, and onboarding. Browser history serves the SPA
 * fallback; memory history covers non-URL hosts (tests, embedded shells).
 */

const WorkspaceRoute = () => <WorkspaceView />;

const ThreadRoute = () => {
  const { threadId } = threadRoute.useParams();
  const navigate = useNavigate();
  return (
    <ThreadView
      threadId={threadId}
      onNavigateThread={(nextThreadId) => {
        if (nextThreadId === null) {
          void navigate({ to: "/" });
        } else {
          void navigate({ to: "/threads/$threadId", params: { threadId: nextThreadId } });
        }
      }}
    />
  );
};

const SettingsRoute = () => <SettingsView />;

const UsageRoute = () => {
  const providers = useSyncExternalStore(
    workspaceStore.subscribe,
    () => workspaceStore.getState().usageProviders,
    () => workspaceStore.getState().usageProviders,
  );
  const theme = useSyncExternalStore(
    themeController().subscribe,
    () => themeController().getState(),
    () => themeController().getState(),
  );
  return <UsageDashboardView providers={providers} scheme={theme.resolved} />;
};

const WelcomeRoute = () => <WelcomeView />;

const NotFoundRoute = () => {
  const navigate = useNavigate();
  useEffect(() => {
    void navigate({ to: "/", replace: true });
  }, [navigate]);
  return null;
};

function RootShell({ children }: { readonly children?: ReactNode }) {
  const { t } = useI18n();
  return (
    <div className="flex h-dvh w-full flex-col">
      <nav className="border-border bg-card flex items-center gap-1 border-b px-3 py-1.5 text-sm">
        <span className="mr-2 font-semibold tracking-tight">Rom</span>
        <Link className="text-muted-foreground hover:text-foreground rounded px-2 py-1" to="/">
          {t("nav.workspace")}
        </Link>
        <Link className="text-muted-foreground hover:text-foreground rounded px-2 py-1" to="/usage">
          {t("nav.usage")}
        </Link>
        <Link
          className="text-muted-foreground hover:text-foreground rounded px-2 py-1"
          to="/settings"
        >
          {t("nav.settings")}
        </Link>
      </nav>
      <div className="min-h-0 flex-1">{children ?? <Outlet />}</div>
    </div>
  );
}

export const rootRoute = createRootRoute({
  component: RootShell,
  notFoundComponent: NotFoundRoute,
});

export const indexRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/",
  component: WorkspaceRoute,
});

export const threadRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/threads/$threadId",
  component: ThreadRoute,
});

export const settingsRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/settings",
  component: SettingsRoute,
});

export const usageRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/usage",
  component: UsageRoute,
});

export const welcomeRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/welcome",
  component: WelcomeRoute,
});

export const routeTree = rootRoute.addChildren([
  indexRoute,
  threadRoute,
  settingsRoute,
  usageRoute,
  welcomeRoute,
]);

export interface RouteLike {
  /** TanStack keeps the declared path on `options`, not on the route object. */
  readonly options?: { readonly path?: string };
  readonly children?: ReadonlyArray<RouteLike>;
}

function joinRoutePath(parent: string, declared: string): string {
  if (declared.startsWith("/")) return declared;
  if (declared === "") return parent;
  const base = parent === "/" ? "" : parent;
  return `${base}/${declared}`;
}

/** Flattens the route tree into the absolute path patterns it registers. */
export function routePaths(
  route: RouteLike = routeTree as unknown as RouteLike,
  parent = "",
): Array<string> {
  const declared = route.options?.path ?? (parent === "" ? "/" : "");
  const full = joinRoutePath(parent, declared);
  const children = route.children;
  if (children === undefined || children.length === 0) return [full === "" ? "/" : full];
  return children.flatMap((child) => routePaths(child, full));
}

export type RomRouter = ReturnType<typeof createRomRouter>;

/** Browser history on http(s) pages; memory history elsewhere (tests, embeds). */
function defaultHistory() {
  const protocol = typeof window === "undefined" ? null : window.location.protocol;
  if (protocol !== "http:" && protocol !== "https:") {
    const location = typeof window === "undefined" ? null : window.location;
    const initial =
      location === null ? "/" : `${location.pathname}${location.search}${location.hash}`;
    return createMemoryHistory({ initialEntries: [initial] });
  }
  return createBrowserHistory();
}

export function createRomRouter(history = defaultHistory()) {
  return createRouter({
    routeTree,
    history,
    defaultPreload: "intent",
  });
}

let activeRomRouter: RomRouter | null = null;

/** Navigates within the active SPA router when mounted (avoids 404 full-page reloads inside Tauri). */
export function navigateRomApp(to: "/" | "/usage" | "/settings" | "/welcome"): void {
  if (activeRomRouter !== null) {
    void activeRomRouter.navigate({ to });
    return;
  }
  if (typeof window !== "undefined") {
    window.location.assign(to);
  }
}

export function RomulusRouterProvider() {
  const [router] = useState(() => createRomRouter());
  useEffect(() => {
    activeRomRouter = router;
    return () => {
      if (activeRomRouter === router) activeRomRouter = null;
    };
  }, [router]);
  return <RouterProvider router={router} />;
}
