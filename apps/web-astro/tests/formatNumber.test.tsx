import { describe, expect, test } from "bun:test";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { renderToStaticMarkup } from "react-dom/server";

import { SettingsView } from "~/components/SettingsView";
import { I18nProvider } from "~/i18n/I18nProvider";
import { formatDecimal, formatDuration, formatPercent } from "~/i18n/formatNumber";
import { createRomRouter } from "~/routes/router";

describe("formatDecimal", () => {
  test("follows the active locale decimal separator", () => {
    expect(formatDecimal(2.35, "en")).toBe("2.35");
    expect(formatDecimal(2.35, "de")).toBe("2,35");
    expect(formatDecimal(2.35, "fr")).toBe("2,35");
    expect(formatDecimal(2.35, "es")).toBe("2,35");
    expect(formatDecimal(Number.NaN, "en")).toBe("0");
  });
});

describe("formatPercent", () => {
  test("formats percentages in the active locale and protects boundary shares", () => {
    expect(formatPercent(0.842, "en")).toBe("84.2%");
    expect(formatPercent(0.842, "de")).toContain("84,2");
    expect(formatPercent(0.842, "fr")).toContain("84,2");

    expect(formatPercent(0.0001, "en")).toBe("<0.1%");
    expect(formatPercent(0.0001, "de")).toMatch(/^<0,1/);

    expect(formatPercent(0.9999, "en")).toBe(">99.9%");
    expect(formatPercent(0.9999, "de")).toMatch(/^>99,9/);

    expect(formatPercent(0, "en")).toBe("0.0%");
    expect(formatPercent(1, "en")).toBe("100.0%");
  });
});

describe("formatDuration", () => {
  test("keeps tabular step-time precision and uses localized decimal separators", () => {
    expect(formatDuration(0, "en")).toBe("0s");
    expect(formatDuration(9, "en")).toBe("0.1s");
    expect(formatDuration(342, "en")).toBe("0.3s");
    expect(formatDuration(1_450, "en")).toBe("1.4s");
    expect(formatDuration(9_700, "en")).toBe("9.7s");
    expect(formatDuration(9_949, "en")).toBe("9.9s");
    expect(formatDuration(9_950, "en")).toBe("10s");
    expect(formatDuration(4_000, "en")).toBe("4s");
    expect(formatDuration(59_499, "en")).toBe("59s");
    expect(formatDuration(59_500, "en")).toBe("1m 0s");

    expect(formatDuration(1_500, "de")).toBe("1,5s");
    expect(formatDuration(1_500, "fr")).toBe("1,5s");
    expect(formatDuration(1_500, "es")).toBe("1,5s");
  });
});

describe("SettingsView locale-aware benchmark formatting", () => {
  test("renders dot separators in English and comma separators in German", async () => {
    const router = createRomRouter(createMemoryHistory({ initialEntries: ["/settings"] }));
    await router.load();
    const benchmarks = {
      cacheHitShare: 0.842,
      typicalStepMs: 1_500,
      voiceSecondsPer30s: 2.35,
      voiceErrorPercent: 3.75,
    };

    const enHtml = renderToStaticMarkup(
      <I18nProvider initialLocale="en">
        <RouterProvider
          router={router}
          InnerWrap={() => <SettingsView benchmarks={benchmarks} />}
        />
      </I18nProvider>,
    );
    expect(enHtml).toContain("84.2%");
    expect(enHtml).toContain("1.5s");
    expect(enHtml).toContain("2.35 s / 30 s");
    expect(enHtml).toContain("3.75%");

    const deHtml = renderToStaticMarkup(
      <I18nProvider initialLocale="de">
        <RouterProvider
          router={router}
          InnerWrap={() => <SettingsView benchmarks={benchmarks} />}
        />
      </I18nProvider>,
    );
    expect(deHtml).toContain("84,2");
    expect(deHtml).toContain("1,5s");
    expect(deHtml).toContain("2,35 s / 30 s");
    expect(deHtml).toContain("3,75%");
  });
});
