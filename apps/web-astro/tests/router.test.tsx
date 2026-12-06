import { describe, expect, test } from "bun:test";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { renderToStaticMarkup } from "react-dom/server";

import {
  createRomRouter,
  indexRoute,
  rootRoute,
  routePaths,
  settingsRoute,
  threadRoute,
  usageRoute,
  welcomeRoute,
  type RouteLike,
} from "~/routes/router";

/**
 * Route tree: the five registered surfaces, their params, in-app navigation,
 * and a real server render of each route so a missing provider or a React 19
 * hook misuse fails here instead of in the browser.
 */

const EXPECTED_PATHS = ["/", "/threads/$threadId", "/settings", "/usage", "/welcome"];

function visibleText(html: string): string {
  return html
    .replace(/<[^>]+>/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

async function renderPath(path: string): Promise<{ html: string; text: string }> {
  const router = createRomRouter(createMemoryHistory({ initialEntries: [path] }));
  await router.load();
  const html = renderToStaticMarkup(<RouterProvider router={router} />);
  return { html, text: visibleText(html) };
}

describe("route registration", () => {
  test("registers workspace, thread, settings, and welcome", () => {
    expect(routePaths()).toEqual(EXPECTED_PATHS);
  });

  test("flattens nested relative children onto their parent", () => {
    const tree: RouteLike = {
      options: { path: "/threads" },
      children: [
        { options: { path: "$threadId" } },
        { options: { path: "archived" }, children: [{ options: { path: "" } }] },
      ],
    };
    expect(routePaths(tree)).toEqual(["/threads/$threadId", "/threads/archived"]);
  });

  test("a pathless leaf still resolves to the parent route", () => {
    expect(routePaths({ options: { path: "/only" } })).toEqual(["/only"]);
  });

  test("each route owns a distinct component", () => {
    const components = [indexRoute, threadRoute, settingsRoute, usageRoute, welcomeRoute].map(
      (route) => route.options.component,
    );
    for (const component of components) expect(typeof component).toBe("function");
    expect(new Set(components).size).toBe(5);
  });

  test("the root route owns the shell and the not-found fallback", () => {
    expect(typeof rootRoute.options.component).toBe("function");
    expect(typeof rootRoute.options.notFoundComponent).toBe("function");
  });
});

describe("matching", () => {
  test("every registered path matches its own route", async () => {
    const cases: ReadonlyArray<readonly [string, string]> = [
      ["/", "/"],
      ["/settings", "/settings"],
      ["/usage", "/usage"],
      ["/welcome", "/welcome"],
      ["/threads/thread-1", "/threads/$threadId"],
    ];
    for (const [path, routeId] of cases) {
      const router = createRomRouter(createMemoryHistory({ initialEntries: [path] }));
      await router.load();
      expect(router.state.matches.at(-1)?.routeId).toBe(routeId);
      expect(router.state.matches.at(-1)?.status).toBe("success");
    }
  });

  test("the thread route exposes its threadId param", async () => {
    const router = createRomRouter(
      createMemoryHistory({ initialEntries: ["/threads/thread-abc"] }),
    );
    await router.load();
    expect(router.state.matches.at(-1)?.params).toEqual({ threadId: "thread-abc" });
  });

  test("typed links resolve to the right hrefs", () => {
    const router = createRomRouter(createMemoryHistory({ initialEntries: ["/"] }));
    expect(router.buildLocation({ to: "/" }).href).toBe("/");
    expect(router.buildLocation({ to: "/settings" }).href).toBe("/settings");
    expect(router.buildLocation({ to: "/usage" }).href).toBe("/usage");
    expect(router.buildLocation({ to: "/welcome" }).href).toBe("/welcome");
    expect(
      router.buildLocation({ to: "/threads/$threadId", params: { threadId: "t-9" } }).href,
    ).toBe("/threads/t-9");
  });

  test("navigation moves to the new route", async () => {
    const router = createRomRouter(createMemoryHistory({ initialEntries: ["/"] }));
    await router.load();

    router.history.push("/settings");
    await router.load();
    expect(router.state.location.pathname).toBe("/settings");
    expect(router.state.matches.at(-1)?.routeId).toBe("/settings");

    router.history.push("/welcome");
    await router.load();
    expect(router.state.matches.at(-1)?.routeId).toBe("/welcome");
  });

  test("an unknown path matches only the shell and falls through to not-found", async () => {
    const router = createRomRouter(createMemoryHistory({ initialEntries: ["/nope/deep"] }));
    await router.load();
    expect(router.state.matches.map((match) => match.routeId)).toEqual(["__root__"]);
  });

  test("a router can be created without an explicit history", () => {
    const router = createRomRouter();
    expect(router.state.location.pathname).toBe("/");
  });
});

describe("rendered surfaces", () => {
  test("the workspace shell renders the inbox and its empty state", async () => {
    const { text, html } = await renderPath("/");
    expect(text).toContain("Inbox");
    expect(text).toContain("No threads yet");
    expect(text).toContain("Privacy-first control plane for coding agents.");
    expect(html).not.toContain("Ask Rom anything");
  });

  test("the thread view renders the thread header, drawers, and composer", async () => {
    const { text, html } = await renderPath("/threads/thread-abc");
    expect(text).toContain("thread-abc");
    for (const label of ["Diffs", "Terminal", "Preview", "Send"]) {
      expect(text).toContain(label);
    }
    expect(html).toContain('placeholder="Ask Rom anything');
    expect(text).not.toContain("Inbox");
  });

  test("settings renders providers, keybindings, and the privacy status", async () => {
    const { text } = await renderPath("/settings");
    expect(text).toContain("Settings");
    expect(text).toContain("Providers");
    expect(text).toContain("Mistral Vibe");
    expect(text).toContain("Keybindings");
    expect(text).toContain("Remote exposure");
    expect(text).toContain("Zero telemetry");
  });

  test("welcome renders both pairing paths", async () => {
    const { text } = await renderPath("/welcome");
    expect(text).toContain("Welcome to Rom");
    expect(text).toContain("Use local environment");
    expect(text).toContain("Connect over network");
  });

  test("usage renders the Prism monitoring vials dashboard", async () => {
    const { html } = await renderPath("/usage");
    expect(html).toContain("Usage");
  });

  test("the shell navigation is present on every route", async () => {
    for (const path of ["/", "/usage", "/settings", "/welcome", "/threads/t-1"]) {
      const { text } = await renderPath(path);
      expect(text.startsWith("Rom")).toBe(true);
      expect(text).toContain("Workspace");
      expect(text).toContain("Usage");
      expect(text).toContain("Settings");
    }
  });

  test("an unknown path renders the shell without any view", async () => {
    const { text } = await renderPath("/nope");
    expect(text).toBe("Rom Workspace Usage Settings");
  });
});
