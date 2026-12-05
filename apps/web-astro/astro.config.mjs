import nodePath from "node:path";
import { fileURLToPath } from "node:url";

import react from "@astrojs/react";
import tailwindcss from "@tailwindcss/vite";
import { defineConfig } from "astro/config";

const projectRoot = nodePath.dirname(fileURLToPath(import.meta.url));
const monorepoPackagesRoot = nodePath.resolve(projectRoot, "..", "..", "packages");
const contractsSource = nodePath.resolve(monorepoPackagesRoot, "contracts", "src");

// Monorepo TypeScript packages resolve natively (no pnpm workspace hop). Regex
// subpath entries must precede the bare-specifier alias they extend, because a
// string alias also prefix-matches its own subpaths.
const aliases = [
  {
    find: /^@t3tools\/contracts\/(.+)$/,
    replacement: `${contractsSource}/$1`,
  },
  {
    find: "@t3tools/contracts",
    replacement: nodePath.join(contractsSource, "index.ts"),
  },
  {
    find: /^@t3tools\/shared\/(.+)$/,
    replacement: `${nodePath.resolve(monorepoPackagesRoot, "shared", "src")}/$1`,
  },
  {
    find: /^@t3tools\/client-runtime\/(.+)$/,
    replacement: `${nodePath.resolve(monorepoPackagesRoot, "client-runtime", "src")}/$1`,
  },
  {
    find: "~",
    replacement: nodePath.resolve(projectRoot, "src"),
  },
];

export default defineConfig({
  output: "static",
  integrations: [react()],
  vite: {
    plugins: [tailwindcss()],
    resolve: {
      alias: aliases,
    },
  },
});
