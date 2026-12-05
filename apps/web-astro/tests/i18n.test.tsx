import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";

import {
  CATALOGS,
  DEFAULT_LOCALE,
  LOCALE_LABELS,
  LOCALE_STORAGE_KEY,
  ROMULUS_LOCALES,
  I18nProvider,
  brandName,
  interpolate,
  isRomulusLocale,
  readStoredLocale,
  translate,
  useI18n,
  type I18nValue,
  type RomulusLocale,
} from "~/i18n/I18nProvider";

/**
 * Translation surface: catalog integrity, the English fallback for keys a
 * locale has not translated yet, placeholder interpolation, and the
 * provider-less fallback the shell relies on before hydration.
 */

class MemoryStorage {
  private readonly entries = new Map<string, string>();

  getItem(key: string): string | null {
    return this.entries.get(key) ?? null;
  }

  setItem(key: string, value: string): void {
    this.entries.set(key, value);
  }
}

const EN_KEYS = Object.keys(CATALOGS.en);

function Probe() {
  const { locale, t } = useI18n();
  return (
    <span>
      {locale}:{t("nav.settings")}:{t("missing.key")}
    </span>
  );
}

/** Reads the i18n value a component sees, without a provider of our own. */
function captureI18n(): I18nValue {
  const holder: { value: I18nValue | null } = { value: null };
  function Capture() {
    holder.value = useI18n();
    return null;
  }
  renderToStaticMarkup(<Capture />);
  const value = holder.value;
  if (value === null) throw new Error("useI18n did not resolve");
  return value;
}

describe("locale vocabulary", () => {
  test("ships six locales with english as the default", () => {
    expect(ROMULUS_LOCALES).toEqual(["en", "es", "fr", "de", "ja", "zh"]);
    expect(DEFAULT_LOCALE).toBe("en");
    expect(LOCALE_STORAGE_KEY).toBe("rom-locale");
  });

  test("labels cover every locale and never translate the wordmark", () => {
    expect(Object.keys(LOCALE_LABELS)).toEqual([...ROMULUS_LOCALES]);
    expect(LOCALE_LABELS.ja).toBe("日本語");
    expect(brandName()).toBe("Rom");
  });

  test("recognizes only bundled locales", () => {
    for (const locale of ROMULUS_LOCALES) expect(isRomulusLocale(locale)).toBe(true);
    expect(isRomulusLocale("en-US")).toBe(false);
    expect(isRomulusLocale("pt")).toBe(false);
    expect(isRomulusLocale("")).toBe(false);
  });

  test("reads the stored locale and falls back to english", () => {
    const storage = new MemoryStorage();
    expect(readStoredLocale(storage)).toBe("en");

    storage.setItem(LOCALE_STORAGE_KEY, "de");
    expect(readStoredLocale(storage)).toBe("de");

    storage.setItem(LOCALE_STORAGE_KEY, "klingon");
    expect(readStoredLocale(storage)).toBe("en");
  });
});

describe("catalog integrity", () => {
  test("every locale translates at least the core shell keys", () => {
    for (const locale of ROMULUS_LOCALES) {
      const catalog = CATALOGS[locale as RomulusLocale];
      for (const key of ["nav.workspace", "nav.settings", "workspace.inbox", "connection.failed"]) {
        expect(typeof catalog[key]).toBe("string");
      }
    }
  });

  test("no catalog defines a key english does not", () => {
    for (const locale of ROMULUS_LOCALES) {
      const orphans = Object.keys(CATALOGS[locale as RomulusLocale]).filter(
        (key) => !EN_KEYS.includes(key),
      );
      expect(orphans).toEqual([]);
    }
  });

  test("partial catalogs leave real gaps for the fallback to cover", () => {
    const missing = EN_KEYS.filter((key) => !(key in CATALOGS.es));
    expect(missing.length).toBeGreaterThan(0);
    expect(missing).toContain("settings.remote");
  });
});

describe("translate", () => {
  test("returns the locale string when present", () => {
    expect(translate("en", "nav.settings")).toBe("Settings");
    expect(translate("es", "nav.settings")).toBe("Ajustes");
    expect(translate("ja", "nav.settings")).toBe("設定");
  });

  test("falls back to english for an untranslated key", () => {
    expect(translate("es", "settings.remote")).toBe("Remote exposure");
    expect(translate("fr", "settings.remote")).toBe("Remote exposure");
  });

  test("falls back to the key itself when nothing matches", () => {
    expect(translate("en", "does.not.exist")).toBe("does.not.exist");
    expect(translate("de", "does.not.exist")).toBe("does.not.exist");
  });

  test("leaves strings without placeholders untouched", () => {
    expect(translate("en", "nav.settings", { name: "ignored" })).toBe("Settings");
    expect(translate("en", "nav.settings", {})).toBe("Settings");
  });
});

describe("interpolate", () => {
  test("substitutes named placeholders", () => {
    expect(interpolate("Hello {name}, {count} items", { name: "Rom", count: 3 })).toBe(
      "Hello Rom, 3 items",
    );
    expect(interpolate("{a}{a}", { a: "x" })).toBe("xx");
  });

  test("keeps unknown placeholders verbatim", () => {
    expect(interpolate("{known} and {unknown}", { known: "yes" })).toBe("yes and {unknown}");
  });

  test("tolerates values that look like placeholders and braces", () => {
    expect(interpolate("{a}", { a: "{b}" })).toBe("{b}");
    expect(interpolate("no placeholders", { a: 1 })).toBe("no placeholders");
  });

  test("rejects prototype keys as placeholders", () => {
    expect(interpolate("{toString}", {})).toBe("{toString}");
    expect(interpolate("{constructor}", {})).toBe("{constructor}");
  });
});

describe("I18nProvider", () => {
  test("renders the requested initial locale", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialLocale="es" storage={new MemoryStorage()}>
        <Probe />
      </I18nProvider>,
    );
    expect(html).toBe("<span>es:Ajustes:missing.key</span>");
  });

  test("reads the persisted locale when no override is given", () => {
    const storage = new MemoryStorage();
    storage.setItem(LOCALE_STORAGE_KEY, "fr");
    const html = renderToStaticMarkup(
      <I18nProvider storage={storage}>
        <Probe />
      </I18nProvider>,
    );
    expect(html).toBe("<span>fr:Réglages:missing.key</span>");
  });

  test("an explicit locale overrides storage", () => {
    const storage = new MemoryStorage();
    storage.setItem(LOCALE_STORAGE_KEY, "fr");
    const html = renderToStaticMarkup(
      <I18nProvider initialLocale="ja" storage={storage}>
        <Probe />
      </I18nProvider>,
    );
    expect(html).toBe("<span>ja:設定:missing.key</span>");
  });

  test("every locale renders a translation of the settings label", () => {
    for (const locale of ROMULUS_LOCALES) {
      const html = renderToStaticMarkup(
        <I18nProvider initialLocale={locale} storage={new MemoryStorage()}>
          <Probe />
        </I18nProvider>,
      );
      expect(html).toContain(`<span>${locale}:`);
      expect(html).not.toContain("nav.settings");
    }
  });
});

describe("provider-less fallback", () => {
  test("useI18n outside a provider answers in english without throwing", () => {
    expect(renderToStaticMarkup(<Probe />)).toBe("<span>en:Settings:missing.key</span>");
  });

  test("the fallback never persists anything", () => {
    const fallback = captureI18n();
    expect(fallback.locale).toBe("en");
    expect(fallback.setLocale("de")).toBeUndefined();
    expect(fallback.locale).toBe("en");
    expect(fallback.t("nav.settings")).toBe("Settings");
    expect(fallback.t("missing.key")).toBe("missing.key");
  });

  test("the fallback interpolates through the same helper", () => {
    expect(captureI18n().t("nav.settings", { anything: 1 })).toBe("Settings");
  });
});
