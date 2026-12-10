import { compareSemverVersions } from "@t3tools/shared/semver";
import * as Schema from "effect/Schema";
import { msg } from "gt-react-native";

import { m } from "../../i18n/messages";

const ROMULUS_GITHUB_REPOSITORY = "lucasram20/Romulus";
export const ROMULUS_MOBILE_RELEASES_API_URL = `https://api.github.com/repos/${ROMULUS_GITHUB_REPOSITORY}/releases?per_page=10`;
const ROMULUS_RELEASES_URL_PREFIX = `https://github.com/${ROMULUS_GITHUB_REPOSITORY}/releases/`;

export type MobileReleasePlatform = "android" | "ios";

const GitHubReleaseAssetSchema = Schema.Struct({
  name: Schema.String,
  browser_download_url: Schema.String,
});

const GitHubReleaseSchema = Schema.Struct({
  tag_name: Schema.String,
  draft: Schema.optionalKey(Schema.Boolean),
  prerelease: Schema.optionalKey(Schema.Boolean),
  assets: Schema.optionalKey(Schema.Array(GitHubReleaseAssetSchema)),
});

const decodeGitHubReleases = Schema.decodeUnknownSync(Schema.Array(GitHubReleaseSchema));

export type MobileGitHubRelease = typeof GitHubReleaseSchema.Type;
export type MobileGitHubReleaseAsset = typeof GitHubReleaseAssetSchema.Type;

export type MobileGitHubUpdateResult =
  | { readonly status: "current" }
  | {
      readonly status: "available";
      readonly version: string;
      readonly assetName: string | null;
      readonly downloadUrl: string;
      readonly releaseUrl: string;
    };

function normalizeReleaseTag(tagName: string): string | null {
  const match = /^[vV]?(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)$/.exec(tagName.trim());
  return match?.[1] ?? null;
}

function isAuthorizedRomulusReleaseUrl(rawUrl: string): boolean {
  try {
    const parsed = new URL(rawUrl.trim());
    return (
      parsed.protocol === "https:" &&
      parsed.hostname.toLowerCase() === "github.com" &&
      parsed.pathname
        .toLowerCase()
        .startsWith(`/${ROMULUS_GITHUB_REPOSITORY.toLowerCase()}/releases/`) &&
      !parsed.pathname.includes("..")
    );
  } catch {
    return false;
  }
}

export function selectMobileReleaseAsset(
  assets: ReadonlyArray<MobileGitHubReleaseAsset>,
  platform: MobileReleasePlatform,
): MobileGitHubReleaseAsset | null {
  const ext = platform === "android" ? ".apk" : ".ipa";
  const candidates = assets.filter((asset) => {
    const lower = asset.name.toLowerCase();
    return lower.endsWith(ext) && isAuthorizedRomulusReleaseUrl(asset.browser_download_url);
  });
  if (candidates.length === 0) return null;

  if (platform === "android") {
    return (
      candidates.find((asset) => {
        const lower = asset.name.toLowerCase();
        return lower.includes("android") && (lower.includes("arm64") || lower.includes("aarch64"));
      }) ??
      candidates.find((asset) => asset.name.toLowerCase().includes("android")) ??
      candidates[0] ??
      null
    );
  }

  return (
    candidates.find((asset) => asset.name.toLowerCase().includes("ios")) ?? candidates[0] ?? null
  );
}

export function selectMobileGitHubUpdate(
  releases: ReadonlyArray<MobileGitHubRelease>,
  currentVersion: string,
  platform: MobileReleasePlatform,
): MobileGitHubUpdateResult {
  const normalizedCurrent = normalizeReleaseTag(currentVersion) ?? "0.0.0";
  const includePrereleases = normalizedCurrent.includes("-");

  const eligible: Array<{
    readonly version: string;
    readonly asset: MobileGitHubReleaseAsset | null;
    readonly hasAnyAssets: boolean;
  }> = [];

  for (const release of releases) {
    if (release.draft === true) continue;
    const version = normalizeReleaseTag(release.tag_name);
    if (version === null) continue;
    const isPrerelease = release.prerelease === true || version.includes("-");
    if (!includePrereleases && isPrerelease) continue;
    if (compareSemverVersions(version, normalizedCurrent) <= 0) continue;

    const assets = release.assets ?? [];
    eligible.push({
      version,
      asset: selectMobileReleaseAsset(assets, platform),
      hasAnyAssets: assets.length > 0,
    });
  }

  if (eligible.length === 0) {
    return { status: "current" };
  }

  eligible.sort((left, right) => compareSemverVersions(right.version, left.version));

  const chosen =
    eligible.find((entry) => entry.asset !== null) ??
    eligible.find((entry) => !entry.hasAnyAssets) ??
    eligible[0]!;

  const releaseUrl = `${ROMULUS_RELEASES_URL_PREFIX}tag/v${encodeURIComponent(chosen.version)}`;
  return {
    status: "available",
    version: chosen.version,
    assetName: chosen.asset?.name ?? null,
    downloadUrl: chosen.asset?.browser_download_url ?? releaseUrl,
    releaseUrl,
  };
}

export async function checkMobileGitHubReleaseUpdate(options: {
  readonly currentVersion: string;
  readonly platform: MobileReleasePlatform;
  readonly fetchImpl?: typeof fetch;
  readonly signal?: AbortSignal;
}): Promise<MobileGitHubUpdateResult> {
  const fetchFn = options.fetchImpl ?? fetch;
  const response = await fetchFn(ROMULUS_MOBILE_RELEASES_API_URL, {
    headers: {
      Accept: "application/vnd.github+json",
      "X-GitHub-Api-Version": "2022-11-28",
    },
    ...(options.signal ? { signal: options.signal } : {}),
  });
  if (!response.ok) {
    throw new Error(
      m(msg`Could not check GitHub releases (${{ status: response.status }}). Try again.`),
    );
  }
  const releases = decodeGitHubReleases(await response.json());
  return selectMobileGitHubUpdate(releases, options.currentVersion, options.platform);
}
