import { readdirSync, readFileSync, statSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join, relative } from "node:path";

import { describe, expect, test } from "bun:test";

const APP_ROOT = fileURLToPath(new URL("..", import.meta.url));
const SRC_ROOT = join(APP_ROOT, "src");
const PAGES_ROOT = join(SRC_ROOT, "pages");

const SOURCE_EXTENSIONS = /\.(ts|tsx|css|astro)$/;

function listFiles(root: string): Array<string> {
  const files: Array<string> = [];
  const walk = (dir: string): void => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const full = join(dir, entry.name);
      if (entry.isDirectory()) walk(full);
      else if (SOURCE_EXTENSIONS.test(entry.name)) files.push(full);
    }
  };
  walk(root);
  return files;
}

const SOURCE_FILES = listFiles(SRC_ROOT);
const SCRIPT_FILES = SOURCE_FILES.filter((file) => /\.(ts|tsx)$/.test(file));
const CONFIG_FILES = ["astro.config.mjs", "tsconfig.json"].map((name) => join(APP_ROOT, name));
const STATIC_PAGES = ["index.astro", "epub-preview.astro", "privacy.astro", "licenses.astro"];

describe("privacy guardrails", () => {
  test("no Clerk imports anywhere in the shell", () => {
    const offenders = [...SOURCE_FILES, ...CONFIG_FILES]
      .filter((file) => /@clerk\//.test(readFileSync(file, "utf8")))
      .map((file) => relative(APP_ROOT, file));
    expect(offenders).toEqual([]);
  });

  test("no baked server origins (VITE_HTTP_URL / VITE_WS_URL)", () => {
    const offenders = [...SOURCE_FILES, ...CONFIG_FILES]
      .filter((file) => /VITE_HTTP_URL|VITE_WS_URL/.test(readFileSync(file, "utf8")))
      .map((file) => relative(APP_ROOT, file));
    expect(offenders).toEqual([]);
  });

  test("no upstream t3.codes references or analytics keys", () => {
    const offenders = [...SOURCE_FILES, ...CONFIG_FILES]
      .filter((file) => /t3\.codes|phc_[A-Za-z0-9]{10,}/i.test(readFileSync(file, "utf8")))
      .map((file) => relative(APP_ROOT, file));
    expect(offenders).toEqual([]);
  });

  test("no use of the any type in TypeScript sources", () => {
    const offenders = SCRIPT_FILES.filter((file) =>
      /:\s*any\b|\bas any\b|<any>|any\[\]/.test(readFileSync(file, "utf8")),
    ).map((file) => relative(APP_ROOT, file));
    expect(offenders).toEqual([]);
  });

  test("privacy and licenses pages ship zero JavaScript", () => {
    for (const page of ["privacy.astro", "licenses.astro"]) {
      const text = readFileSync(join(PAGES_ROOT, page), "utf8");
      expect(text).not.toMatch(/<script\b/i);
      expect(text).not.toMatch(/client:only|client:load|client:idle|client:visible/);
    }
  });

  test("pages carry no external links at all", () => {
    for (const page of STATIC_PAGES) {
      const text = readFileSync(join(PAGES_ROOT, page), "utf8");
      expect(text).not.toMatch(/https?:\/\//i);
    }
  });

  test("MIT attribution is preserved verbatim", () => {
    const text = readFileSync(join(PAGES_ROOT, "licenses.astro"), "utf8");
    expect(text).toContain("Copyright (c) 2026 T3 Tools Inc.");
    expect(text).toContain("Copyright (c) 2026 Romulus Contributors");
  });

  test("the Romulus mark ships as a static asset", () => {
    expect(statSync(join(APP_ROOT, "public", "romulus-mark.png")).size).toBeGreaterThan(0);
  });
});
