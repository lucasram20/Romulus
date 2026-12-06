import { Link } from "@tanstack/react-router";
import { useState, useSyncExternalStore } from "react";

import { RomPetSettingsSection } from "~/components/pets/RomPetSettingsSection";
import { ThemeStudioSection } from "~/components/ThemeStudioSection";
import { useI18n, ROMULUS_LOCALES, LOCALE_LABELS, type RomulusLocale } from "~/i18n/I18nProvider";
import { formatDecimal, formatDuration, formatPercent } from "~/i18n/formatNumber";
import {
  hiddenNavEntriesStore,
  OPTIONAL_NAV_ENTRIES,
  useHiddenNavEntries,
  type HiddenNavEntriesStore,
  type OptionalNavEntry,
} from "~/state/hiddenNavEntries";
import {
  formatEnvironmentLinkError,
  isMcpServerAlreadyImported,
  normalizeMcpServerName,
  validateMcpServerDraft,
  type McpServerTransportConfig,
} from "~/state/settingsHelpers";
import { themeController } from "~/theme/themeStore";

/** Settings at `/settings`: providers, keybindings, remote linking, MCP servers, benchmarks, and nav. */

const PROVIDERS: ReadonlyArray<{
  readonly id: string;
  readonly label: string;
  readonly kind: string;
}> = [
  { id: "mistral-vibe", label: "Mistral Vibe", kind: "ACP v2" },
  { id: "replay-dev", label: "Replay (dev)", kind: "Replay adapter" },
  { id: "claude-code", label: "Claude Code", kind: "CLI agent" },
  { id: "codex", label: "Codex", kind: "CLI agent" },
  { id: "cursor", label: "Cursor", kind: "CLI agent" },
  { id: "opencode", label: "OpenCode", kind: "CLI agent" },
];

const KEYBINDINGS: ReadonlyArray<{ readonly keys: string; readonly action: string }> = [
  { keys: "Cmd/Ctrl + K", action: "Command palette" },
  { keys: "Cmd/Ctrl + Enter", action: "Send and go to next thread" },
  { keys: "Cmd/Ctrl + N", action: "New thread" },
  { keys: "Cmd/Ctrl + ,", action: "Open settings" },
  { keys: "Cmd/Ctrl + Q", action: "Quit (hold)" },
];

const NAV_LABEL_KEYS: Readonly<Record<OptionalNavEntry, string>> = {
  pullRequests: "nav.pullRequests",
  issues: "nav.issues",
  usage: "nav.usage",
};

export interface DiscoveredMcpServer {
  readonly id: string;
  readonly name: string;
  readonly projectLabel: string;
  readonly transport: McpServerTransportConfig;
}

export interface SettingsBenchmarkSnapshot {
  readonly cacheHitShare: number;
  readonly typicalStepMs: number;
  readonly voiceSecondsPer30s: number;
  readonly voiceErrorPercent: number;
}

const DEFAULT_BENCHMARKS: SettingsBenchmarkSnapshot = {
  cacheHitShare: 0.842,
  typicalStepMs: 1_450,
  voiceSecondsPer30s: 2.35,
  voiceErrorPercent: 3.75,
};

export function SettingsView({
  navStore,
  initialLinkError = null,
  onLinkEnvironment,
  initialMcpServers = {},
  discoveredMcpServers = [],
  benchmarks = DEFAULT_BENCHMARKS,
}: {
  readonly navStore?: HiddenNavEntriesStore;
  readonly initialLinkError?: unknown;
  readonly onLinkEnvironment?: (peerTarget: string) => Promise<void>;
  readonly initialMcpServers?: Readonly<
    Record<string, { readonly transport: McpServerTransportConfig }>
  >;
  readonly discoveredMcpServers?: ReadonlyArray<DiscoveredMcpServer>;
  readonly benchmarks?: SettingsBenchmarkSnapshot;
}) {
  const activeNavStore = navStore ?? hiddenNavEntriesStore();
  const { t, locale, setLocale } = useI18n();
  const hiddenNavEntries = useHiddenNavEntries(activeNavStore);
  const theme = useSyncExternalStore(
    (listener) => themeController().subscribe(listener),
    () => themeController().getState(),
    () => themeController().getState(),
  );

  const [peerTarget, setPeerTarget] = useState("");
  const [linkError, setLinkError] = useState(() =>
    initialLinkError !== null && initialLinkError !== undefined
      ? formatEnvironmentLinkError(initialLinkError)
      : null,
  );
  const [mcpServers, setMcpServers] =
    useState<Readonly<Record<string, { readonly transport: McpServerTransportConfig }>>>(
      initialMcpServers,
    );
  const [mcpName, setMcpName] = useState("");
  const [mcpUrl, setMcpUrl] = useState("");
  const [mcpError, setMcpError] = useState<string | null>(null);

  const takenMcpNames = new Set(Object.keys(mcpServers));

  const handleLinkSubmit = async () => {
    const target = peerTarget.trim();
    if (target === "" || !onLinkEnvironment) return;
    setLinkError(null);
    try {
      await onLinkEnvironment(target);
      setPeerTarget("");
    } catch (failure: unknown) {
      setLinkError(formatEnvironmentLinkError(failure));
    }
  };

  const handleAddMcpServer = () => {
    const problem = validateMcpServerDraft(
      { name: mcpName, kind: "http", url: mcpUrl },
      takenMcpNames,
    );
    if (problem !== undefined) {
      if (problem.field === "url" && problem.reason === "missing") {
        setMcpError(t("settings.mcpUrlMissing"));
      } else if (problem.field === "url") {
        setMcpError(t("settings.mcpUrlInvalid"));
      } else if (problem.field === "name" && problem.reason === "duplicate") {
        setMcpError(t("settings.mcpNameDuplicate"));
      } else {
        setMcpError(t("settings.mcpNameInvalid"));
      }
      return;
    }
    const cleanName = mcpName.trim();
    setMcpServers((current) => ({
      ...current,
      [cleanName]: { transport: { type: "http", url: mcpUrl.trim() } },
    }));
    setMcpName("");
    setMcpUrl("");
    setMcpError(null);
  };

  const handleImportDiscovered = (server: DiscoveredMcpServer) => {
    const base = normalizeMcpServerName(server.name);
    let candidateName = base;
    let suffix = 2;
    while (candidateName in mcpServers) {
      candidateName = `${base}-${suffix}`;
      suffix += 1;
    }
    setMcpServers((current) => ({
      ...current,
      [candidateName]: { transport: server.transport },
    }));
  };

  return (
    <div className="mx-auto w-full max-w-2xl overflow-y-auto p-6">
      <h1 className="mb-6 text-xl font-semibold tracking-tight">{t("settings.title")}</h1>

      <section className="mb-6">
        <h2 className="mb-2 text-sm font-semibold">{t("settings.providers")}</h2>
        <p className="text-muted-foreground mb-2 text-xs">{t("settings.providersHint")}</p>
        <ul className="border-border divide-border divide-y rounded-lg border">
          {PROVIDERS.map((provider) => (
            <li key={provider.id} className="flex items-center justify-between px-3 py-2 text-sm">
              <span>{provider.label}</span>
              <span className="text-muted-foreground text-xs">{provider.kind}</span>
            </li>
          ))}
        </ul>
      </section>

      <section className="mb-6">
        <h2 className="mb-2 text-sm font-semibold">{t("settings.keybindings")}</h2>
        <ul className="border-border divide-border divide-y rounded-lg border">
          {KEYBINDINGS.map((binding) => (
            <li key={binding.keys} className="flex items-center justify-between px-3 py-2 text-sm">
              <span>{binding.action}</span>
              <kbd className="border-border rounded border px-1.5 py-0.5 font-mono text-xs">
                {binding.keys}
              </kbd>
            </li>
          ))}
        </ul>
      </section>

      <section className="mb-6" data-testid="settings-navigation-section">
        <div className="mb-2 flex items-center justify-between gap-2">
          <h2 className="text-sm font-semibold">{t("settings.navigation")}</h2>
          {hiddenNavEntries.length > 0 && (
            <button
              type="button"
              data-testid="settings-nav-show-all"
              onClick={() => activeNavStore.getState().showAll()}
              className="text-primary text-xs hover:underline"
            >
              {t("settings.navigationShowAll")}
            </button>
          )}
        </div>
        <p className="text-muted-foreground mb-2 text-xs">{t("settings.navigationHint")}</p>
        <div className="border-border divide-border divide-y rounded-lg border">
          {OPTIONAL_NAV_ENTRIES.map((entry) => {
            const visible = !hiddenNavEntries.includes(entry);
            return (
              <label
                key={entry}
                className="flex cursor-pointer items-center justify-between px-3 py-2 text-sm"
              >
                <span>{t(NAV_LABEL_KEYS[entry])}</span>
                <input
                  type="checkbox"
                  data-nav-toggle={entry}
                  checked={visible}
                  onChange={(event) =>
                    activeNavStore.getState().setEntryVisible(entry, event.target.checked)
                  }
                />
              </label>
            );
          })}
        </div>
      </section>

      <section className="mb-6" data-testid="settings-remote-section">
        <h2 className="mb-2 text-sm font-semibold">{t("settings.remote")}</h2>
        <p className="text-muted-foreground mb-3 text-sm">
          The server binds loopback by default. LAN, Tailscale, and SSH exposure are controlled from
          the desktop shell and always require explicit opt-in.
        </p>
        <form
          className="flex gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            void handleLinkSubmit();
          }}
        >
          <input
            type="text"
            value={peerTarget}
            placeholder={t("settings.linkEnvironmentPlaceholder")}
            aria-label={t("settings.linkEnvironment")}
            onChange={(event) => setPeerTarget(event.target.value)}
            className="border-border bg-background min-w-0 flex-1 rounded-md border px-2.5 py-1.5 text-sm outline-none"
          />
          <button
            type="submit"
            className="border-border hover:bg-accent rounded-md border px-3 py-1.5 text-xs font-medium"
          >
            {t("settings.linkEnvironment")}
          </button>
        </form>
        {linkError !== null && (
          <div
            role="alert"
            data-testid="environment-link-error"
            data-full-description={linkError.fullDescription ? "true" : "false"}
            className="border-rose-500/40 bg-rose-500/10 mt-3 rounded-lg border p-3 text-xs"
          >
            <p className="font-semibold">{t("settings.linkEnvironmentErrorTitle")}</p>
            <p className="text-muted-foreground mt-1 whitespace-pre-wrap break-words select-text">
              {linkError.message}
            </p>
          </div>
        )}
      </section>

      <section className="mb-6" data-testid="settings-mcp-section">
        <h2 className="mb-2 text-sm font-semibold">{t("settings.mcp")}</h2>
        <p className="text-muted-foreground mb-3 text-xs">{t("settings.mcpHint")}</p>
        <form
          className="flex flex-col gap-2 sm:flex-row"
          onSubmit={(event) => {
            event.preventDefault();
            handleAddMcpServer();
          }}
        >
          <input
            type="text"
            value={mcpName}
            placeholder={t("settings.mcpNamePlaceholder")}
            aria-label={t("settings.mcpNamePlaceholder")}
            onChange={(event) => setMcpName(event.target.value)}
            className="border-border bg-background rounded-md border px-2.5 py-1.5 text-xs outline-none sm:w-40"
          />
          <input
            type="text"
            value={mcpUrl}
            placeholder={t("settings.mcpUrlPlaceholder")}
            aria-label={t("settings.mcpUrlPlaceholder")}
            onChange={(event) => setMcpUrl(event.target.value)}
            className="border-border bg-background min-w-0 flex-1 rounded-md border px-2.5 py-1.5 font-mono text-xs outline-none"
          />
          <button
            type="submit"
            className="bg-primary text-primary-foreground shrink-0 rounded-md px-3 py-1.5 text-xs font-medium"
          >
            {t("settings.mcpAdd")}
          </button>
        </form>
        {mcpError !== null && (
          <p
            role="alert"
            data-testid="mcp-form-error"
            className="mt-2 text-xs text-rose-600 dark:text-rose-400"
          >
            {mcpError}
          </p>
        )}
        {Object.keys(mcpServers).length > 0 && (
          <ul className="border-border divide-border mt-3 divide-y rounded-lg border text-xs">
            {Object.entries(mcpServers).map(([name, config]) => (
              <li key={name} className="flex items-center justify-between gap-2 px-3 py-2">
                <span className="font-medium">{name}</span>
                <span className="text-muted-foreground truncate font-mono">
                  {config.transport.type === "http"
                    ? config.transport.url
                    : [config.transport.command, ...config.transport.args].join(" ")}
                </span>
              </li>
            ))}
          </ul>
        )}
        {discoveredMcpServers.length > 0 && (
          <ul
            data-testid="discovered-mcp-servers"
            className="border-border divide-border mt-3 divide-y rounded-lg border text-xs"
          >
            {discoveredMcpServers.map((server) => {
              const imported = isMcpServerAlreadyImported(server, mcpServers);
              return (
                <li
                  key={server.id}
                  data-mcp-imported={imported ? "true" : "false"}
                  className="flex items-center justify-between gap-2 px-3 py-2"
                >
                  <div className="min-w-0">
                    <p className="font-medium">
                      {server.name} ({server.projectLabel})
                    </p>
                    <p className="text-muted-foreground truncate font-mono">
                      {server.transport.type === "http"
                        ? server.transport.url
                        : [server.transport.command, ...server.transport.args].join(" ")}
                    </p>
                  </div>
                  <button
                    type="button"
                    disabled={imported}
                    onClick={() => handleImportDiscovered(server)}
                    className="border-border hover:bg-accent shrink-0 rounded border px-2 py-1 text-xs disabled:opacity-50"
                  >
                    {imported ? "Imported" : "Import"}
                  </button>
                </li>
              );
            })}
          </ul>
        )}
      </section>

      <section className="mb-6" data-testid="settings-benchmarks-section">
        <h2 className="mb-2 text-sm font-semibold">{t("settings.benchmarks")}</h2>
        <p className="text-muted-foreground mb-2 text-xs">{t("settings.benchmarksHint")}</p>
        <dl className="border-border divide-border divide-y rounded-lg border text-sm">
          <div className="flex items-center justify-between px-3 py-2">
            <dt>{t("settings.benchmarksCacheHit")}</dt>
            <dd data-testid="benchmark-cache-hit" className="font-mono text-xs tabular-nums">
              {formatPercent(benchmarks.cacheHitShare, locale)}
            </dd>
          </div>
          <div className="flex items-center justify-between px-3 py-2">
            <dt>{t("settings.benchmarksStepDuration")}</dt>
            <dd data-testid="benchmark-step-duration" className="font-mono text-xs tabular-nums">
              {formatDuration(benchmarks.typicalStepMs, locale)}
            </dd>
          </div>
          <div className="flex items-center justify-between px-3 py-2">
            <dt>{t("settings.benchmarksVoiceSpeed")}</dt>
            <dd data-testid="benchmark-voice-speed" className="font-mono text-xs tabular-nums">
              {formatDecimal(benchmarks.voiceSecondsPer30s, locale)} s / 30 s
            </dd>
          </div>
          <div className="flex items-center justify-between px-3 py-2">
            <dt>{t("settings.benchmarksVoiceError")}</dt>
            <dd data-testid="benchmark-voice-error" className="font-mono text-xs tabular-nums">
              {formatDecimal(benchmarks.voiceErrorPercent, locale)}%
            </dd>
          </div>
        </dl>
      </section>

      <section className="mb-6">
        <h2 className="mb-2 text-sm font-semibold">{t("settings.privacy")}</h2>
        <p className="text-muted-foreground text-sm">{t("settings.privacyHint")}</p>
        <div className="mt-2 flex gap-3 text-xs">
          <a className="text-primary hover:underline" href="/privacy">
            {t("nav.privacy")}
          </a>
          <a className="text-primary hover:underline" href="/licenses">
            {t("nav.licenses")}
          </a>
        </div>
      </section>

      <section className="mb-6">
        <h2 className="mb-2 text-sm font-semibold">{t("settings.storage")}</h2>
        <p className="text-muted-foreground text-sm">
          Threads, projects, and settings live in the local statev2 database under your Romulus home
          directory. Diagnostics stay strictly local and are never uploaded.
        </p>
      </section>

      <section className="mb-6" data-testid="settings-appearance-studio">
        <ThemeStudioSection />
      </section>

      <section className="mb-6" data-testid="settings-composer-pets">
        <RomPetSettingsSection />
      </section>

      <section className="mb-6 flex flex-wrap items-center gap-2">
        <h2 className="text-sm font-semibold">{t("theme.choice")}</h2>
        {(["light", "dark", "system"] as const).map((choice) => (
          <button
            key={choice}
            type="button"
            className={`rounded-md border px-2.5 py-1 text-xs ${
              theme.choice === choice
                ? "border-primary text-primary"
                : "border-border text-muted-foreground"
            }`}
            onClick={() => themeController().getState().setTheme(choice)}
          >
            {choice}
          </button>
        ))}
      </section>

      <section className="flex flex-wrap items-center gap-2">
        <h2 className="text-sm font-semibold">{t("settings.language")}</h2>
        {ROMULUS_LOCALES.map((candidate: RomulusLocale) => (
          <button
            key={candidate}
            type="button"
            className={`rounded-md border px-2.5 py-1 text-xs ${
              locale === candidate
                ? "border-primary text-primary"
                : "border-border text-muted-foreground"
            }`}
            onClick={() => setLocale(candidate)}
          >
            {LOCALE_LABELS[candidate]}
          </button>
        ))}
      </section>

      <footer className="border-border mt-8 border-t pt-4 text-sm">
        <Link className="text-primary hover:underline" to="/">
          {t("nav.workspace")}
        </Link>
      </footer>
    </div>
  );
}
