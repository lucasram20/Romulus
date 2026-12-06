export interface DecimalFormatOptions {
  readonly minimumFractionDigits?: number;
  readonly maximumFractionDigits?: number;
}

const decimalFormatters = new Map<string, Intl.NumberFormat>();
const percentFormatters = new Map<string, Intl.NumberFormat>();
const tenthFormatters = new Map<string, Intl.NumberFormat>();

function resolveLocaleTag(locale?: string): string | undefined {
  const trimmed = locale?.trim();
  return trimmed && trimmed.length > 0 ? trimmed : undefined;
}

function getDecimalFormatter(
  locale: string | undefined,
  options: DecimalFormatOptions,
): Intl.NumberFormat {
  const min = options.minimumFractionDigits ?? 0;
  const max = options.maximumFractionDigits ?? Math.max(2, min);
  const key = `${locale ?? ""}:${min}:${max}`;
  let formatter = decimalFormatters.get(key);
  if (formatter === undefined) {
    formatter = new Intl.NumberFormat(locale, {
      minimumFractionDigits: min,
      maximumFractionDigits: max,
    });
    decimalFormatters.set(key, formatter);
  }
  return formatter;
}

function getPercentFormatter(locale: string | undefined, digits: number): Intl.NumberFormat {
  const key = `${locale ?? ""}:${digits}`;
  let formatter = percentFormatters.get(key);
  if (formatter === undefined) {
    formatter = new Intl.NumberFormat(locale, {
      style: "percent",
      minimumFractionDigits: digits,
      maximumFractionDigits: digits,
    });
    percentFormatters.set(key, formatter);
  }
  return formatter;
}

function getTenthFormatter(locale: string | undefined): Intl.NumberFormat {
  const key = locale ?? "";
  let formatter = tenthFormatters.get(key);
  if (formatter === undefined) {
    formatter = new Intl.NumberFormat(locale, {
      minimumFractionDigits: 1,
      maximumFractionDigits: 1,
    });
    tenthFormatters.set(key, formatter);
  }
  return formatter;
}

/** Formats decimal numbers (such as voice benchmark speeds and error rates) in the active locale. */
export function formatDecimal(
  value: number,
  locale?: string,
  options: DecimalFormatOptions = { maximumFractionDigits: 2 },
): string {
  const safeValue = Number.isFinite(value) ? value : 0;
  return getDecimalFormatter(resolveLocaleTag(locale), options).format(safeValue);
}

/**
 * Formats a 0..1 share as a localized percentage while preventing nonzero shares
 * from rounding to 0% or incomplete shares from rounding up to 100%.
 */
export function formatPercent(share: number, locale?: string, digits = 1): string {
  const safeShare = Number.isFinite(share) ? Math.max(0, share) : 0;
  const formatter = getPercentFormatter(resolveLocaleTag(locale), digits);
  const format = (percent: number) => formatter.format(Number(percent.toFixed(digits)) / 100);
  const percent = safeShare * 100;
  const smallest = 10 ** -digits;
  if (percent > 0 && percent < smallest) return `<${format(smallest)}`;
  const largest = 100 - smallest;
  if (percent < 100 && percent > largest) return `>${format(largest)}`;
  return format(percent);
}

/**
 * Formats step/benchmark durations using the active locale's decimal separator:
 * sub-10s non-whole values show one decimal (e.g. `1.4s` / `1,4s`), then whole seconds, then minutes.
 */
export function formatDuration(ms: number, locale?: string): string {
  if (!Number.isFinite(ms) || ms <= 0) return "0s";
  if (ms < 9_950 && ms % 1000 !== 0) {
    // Round with toFixed first so 1.45s stays consistent with tabular column rounding (1.4s).
    const rounded = Number((Math.max(ms, 100) / 1000).toFixed(1));
    return `${getTenthFormatter(resolveLocaleTag(locale)).format(rounded)}s`;
  }
  const seconds = Math.round(ms / 1000);
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  const remainder = seconds % 60;
  return `${minutes}m ${remainder}s`;
}
