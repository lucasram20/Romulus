import { Link } from "@tanstack/react-router";
import { useSyncExternalStore } from "react";

import { useI18n, ROMULUS_LOCALES, LOCALE_LABELS, type RomulusLocale } from "~/i18n/I18nProvider";
import { themeController } from "~/theme/themeStore";

/**
 * Settings at `/settings`: providers (Mistral Vibe ACP, Replay (dev), CLIs),
 * keybindings, remote exposure, the privacy/zero-telemetry status, storage and
 * diagnostics pointers, and links to the static privacy and license pages.
 */

const PROVIDERS: ReadonlyArray<{ readonly id: string; readonly label: string; readonly kind: string }> = [
  { id: "mistral-vibe", label: "Mistral Vibe", kind: "ACP v2" },
  { id: "replay-dev", label: "Replay (dev)", kind: "Replay adapter" },
  { id: "claude-code", label: "Claude Code", kind: "CLI agent" },
  { id: "codex", label: "Codex", kind: "CLI agent" },
  { id: "cursor", label: "Cursor", kind: "CLI agent" },
  { id: "opencode", label: "OpenCode", kind: "CLI agent" },
];

const KEYBINDINGS: ReadonlyArray<{ readonly keys: string; readonly action: string }> = [
  { keys: "Cmd/Ctrl + K", action: "Command palette" },
  { keys: "Cmd/Ctrl + N", action: "New thread" },
  { keys: "Cmd/Ctrl + ,", action: "Open settings" },
  { keys: "Cmd/Ctrl + Q", action: "Quit (hold)" },
];

export function SettingsView() {
  const { t, locale, setLocale } = useI18n();
  const theme = useSyncExternalStore(
    (listener) => themeController().subscribe(listener),
    () => themeController().getState(),
    // Server rendering has no store updates to miss, so it reads the same state.
    () => themeController().getState(),
  );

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
              <kbd className="border-border rounded border px-1.5 py-0.5 font-mono text-xs">{binding.keys}</kbd>
            </li>
          ))}
        </ul>
      </section>

      <section className="mb-6">
        <h2 className="mb-2 text-sm font-semibold">{t("settings.remote")}</h2>
        <p className="text-muted-foreground text-sm">
          The server binds loopback by default. LAN, Tailscale, and SSH exposure are controlled from the
          desktop shell and always require explicit opt-in.
        </p>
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

      <section className="mb-6 flex flex-wrap items-center gap-2">
        <h2 className="text-sm font-semibold">{t("theme.choice")}</h2>
        {(["light", "dark", "system"] as const).map((choice) => (
          <button
            key={choice}
            type="button"
            className={`rounded-md border px-2.5 py-1 text-xs ${
              theme.choice === choice ? "border-primary text-primary" : "border-border text-muted-foreground"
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
              locale === candidate ? "border-primary text-primary" : "border-border text-muted-foreground"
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
