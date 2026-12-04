export const BRAND_ASSET_PATHS = {
  developmentIconComposerProject: "assets/dev/romulus-dev-ios-1024.png",
  developmentIosIconPng: "assets/dev/romulus-dev-ios-1024.png",
  developmentUniversalIconPng: "assets/dev/romulus-dev-universal-1024.png",

  productionIconComposerProject: "assets/prod/romulus-ios-1024.png",
  productionIosIconPng: "assets/prod/romulus-ios-1024.png",
  productionMacIconPng: "assets/prod/romulus-macos-1024.png",
  productionLinuxIconPng: "assets/prod/romulus-universal-1024.png",
  productionWindowsIconIco: "assets/prod/romulus-windows.ico",
  productionWebFaviconIco: "assets/prod/romulus-web-favicon.ico",
  productionWebFavicon16Png: "assets/prod/romulus-web-favicon-16x16.png",
  productionWebFavicon32Png: "assets/prod/romulus-web-favicon-32x32.png",
  productionWebAppleTouchIconPng: "assets/prod/romulus-web-apple-touch-180.png",
  productionWebIcon192Png: "assets/prod/romulus-web-icon-192x192.png",
  productionWebIcon512Png: "assets/prod/romulus-web-icon-512x512.png",

  nightlyIconComposerProject: "assets/nightly/romulus-nightly-ios-1024.png",
  nightlyIosIconPng: "assets/nightly/romulus-nightly-ios-1024.png",
  nightlyMacIconPng: "assets/nightly/romulus-nightly-macos-1024.png",
  nightlyLinuxIconPng: "assets/nightly/romulus-nightly-universal-1024.png",
  nightlyWindowsIconIco: "assets/nightly/romulus-nightly-windows.ico",
  nightlyWebFaviconIco: "assets/nightly/romulus-nightly-web-favicon.ico",
  nightlyWebFavicon16Png: "assets/nightly/romulus-nightly-web-favicon-16x16.png",
  nightlyWebFavicon32Png: "assets/nightly/romulus-nightly-web-favicon-32x32.png",
  nightlyWebAppleTouchIconPng: "assets/nightly/romulus-nightly-web-apple-touch-180.png",
  nightlyWebIcon192Png: "assets/nightly/romulus-nightly-web-icon-192x192.png",
  nightlyWebIcon512Png: "assets/nightly/romulus-nightly-web-icon-512x512.png",

  developmentDesktopIconPng: "assets/dev/romulus-dev-macos-1024.png",
  developmentWindowsIconIco: "assets/dev/romulus-dev-windows.ico",
  developmentWebFaviconIco: "assets/dev/romulus-dev-web-favicon.ico",
  developmentWebFavicon16Png: "assets/dev/romulus-dev-web-favicon-16x16.png",
  developmentWebFavicon32Png: "assets/dev/romulus-dev-web-favicon-32x32.png",
  developmentWebAppleTouchIconPng: "assets/dev/romulus-dev-web-apple-touch-180.png",
  developmentWebIcon192Png: "assets/dev/romulus-dev-web-icon-192x192.png",
  developmentWebIcon512Png: "assets/dev/romulus-dev-web-icon-512x512.png",
} as const;

export type WebAssetBrand = "development" | "nightly" | "production";

export const WEB_ASSET_CHANNELS = ["latest", "nightly"] as const;

export type WebAssetChannel = (typeof WEB_ASSET_CHANNELS)[number];

export function resolveWebAssetBrandForChannel(channel: WebAssetChannel): WebAssetBrand {
  return channel === "nightly" ? "nightly" : "production";
}

export interface IconOverride {
  readonly sourceRelativePath: string;
  readonly targetRelativePath: string;
}

const WEB_ICON_TARGET_FILENAMES = {
  faviconIco: "favicon.ico",
  favicon16Png: "favicon-16x16.png",
  favicon32Png: "favicon-32x32.png",
  appleTouchIconPng: "apple-touch-icon.png",
  icon192Png: "icon-192x192.png",
  icon512Png: "icon-512x512.png",
} as const;

const WEB_ICON_SOURCE_PATHS_BY_BRAND = {
  development: {
    faviconIco: BRAND_ASSET_PATHS.developmentWebFaviconIco,
    favicon16Png: BRAND_ASSET_PATHS.developmentWebFavicon16Png,
    favicon32Png: BRAND_ASSET_PATHS.developmentWebFavicon32Png,
    appleTouchIconPng: BRAND_ASSET_PATHS.developmentWebAppleTouchIconPng,
    icon192Png: BRAND_ASSET_PATHS.developmentWebIcon192Png,
    icon512Png: BRAND_ASSET_PATHS.developmentWebIcon512Png,
  },
  nightly: {
    faviconIco: BRAND_ASSET_PATHS.nightlyWebFaviconIco,
    favicon16Png: BRAND_ASSET_PATHS.nightlyWebFavicon16Png,
    favicon32Png: BRAND_ASSET_PATHS.nightlyWebFavicon32Png,
    appleTouchIconPng: BRAND_ASSET_PATHS.nightlyWebAppleTouchIconPng,
    icon192Png: BRAND_ASSET_PATHS.nightlyWebIcon192Png,
    icon512Png: BRAND_ASSET_PATHS.nightlyWebIcon512Png,
  },
  production: {
    faviconIco: BRAND_ASSET_PATHS.productionWebFaviconIco,
    favicon16Png: BRAND_ASSET_PATHS.productionWebFavicon16Png,
    favicon32Png: BRAND_ASSET_PATHS.productionWebFavicon32Png,
    appleTouchIconPng: BRAND_ASSET_PATHS.productionWebAppleTouchIconPng,
    icon192Png: BRAND_ASSET_PATHS.productionWebIcon192Png,
    icon512Png: BRAND_ASSET_PATHS.productionWebIcon512Png,
  },
} as const satisfies Record<WebAssetBrand, Record<keyof typeof WEB_ICON_TARGET_FILENAMES, string>>;

export function resolveWebIconOverrides(
  brand: WebAssetBrand,
  targetDirectory: string,
): ReadonlyArray<IconOverride> {
  const sourcePaths = WEB_ICON_SOURCE_PATHS_BY_BRAND[brand];
  return [
    {
      sourceRelativePath: sourcePaths.faviconIco,
      targetRelativePath: `${targetDirectory}/${WEB_ICON_TARGET_FILENAMES.faviconIco}`,
    },
    {
      sourceRelativePath: sourcePaths.favicon16Png,
      targetRelativePath: `${targetDirectory}/${WEB_ICON_TARGET_FILENAMES.favicon16Png}`,
    },
    {
      sourceRelativePath: sourcePaths.favicon32Png,
      targetRelativePath: `${targetDirectory}/${WEB_ICON_TARGET_FILENAMES.favicon32Png}`,
    },
    {
      sourceRelativePath: sourcePaths.appleTouchIconPng,
      targetRelativePath: `${targetDirectory}/${WEB_ICON_TARGET_FILENAMES.appleTouchIconPng}`,
    },
    {
      sourceRelativePath: sourcePaths.icon192Png,
      targetRelativePath: `${targetDirectory}/${WEB_ICON_TARGET_FILENAMES.icon192Png}`,
    },
    {
      sourceRelativePath: sourcePaths.icon512Png,
      targetRelativePath: `${targetDirectory}/${WEB_ICON_TARGET_FILENAMES.icon512Png}`,
    },
  ];
}

export const DEVELOPMENT_ICON_OVERRIDES = resolveWebIconOverrides("development", "dist/client");

export const DEVELOPMENT_PUBLIC_ICON_OVERRIDES = resolveWebIconOverrides(
  "development",
  "apps/web/public",
);
