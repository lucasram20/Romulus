import { describe, expect, it, vi } from "vite-plus/test";

import {
  ROMULUS_MOBILE_RELEASES_API_URL,
  checkMobileGitHubReleaseUpdate,
  selectMobileGitHubUpdate,
  type MobileGitHubRelease,
} from "./github-release-updates";

const SAMPLE_RELEASES: ReadonlyArray<MobileGitHubRelease> = [
  {
    tag_name: "v0.2.8-nightly.1",
    draft: false,
    prerelease: true,
    assets: [
      {
        name: "Romulus-0.2.8-nightly.1-android-arm64.apk",
        browser_download_url:
          "https://github.com/lucasram20/Romulus/releases/download/v0.2.8-nightly.1/Romulus-0.2.8-nightly.1-android-arm64.apk",
      },
    ],
  },
  {
    tag_name: "v0.2.8",
    draft: false,
    prerelease: false,
    assets: [
      {
        name: "Romulus-Setup-0.2.8-x64.exe",
        browser_download_url:
          "https://github.com/lucasram20/Romulus/releases/download/v0.2.8/Romulus-Setup-0.2.8-x64.exe",
      },
      {
        name: "Romulus-0.2.8-android-arm64.apk",
        browser_download_url:
          "https://github.com/lucasram20/Romulus/releases/download/v0.2.8/Romulus-0.2.8-android-arm64.apk",
      },
      {
        name: "Romulus-0.2.8-ios-unsigned.ipa",
        browser_download_url:
          "https://github.com/lucasram20/Romulus/releases/download/v0.2.8/Romulus-0.2.8-ios-unsigned.ipa",
      },
    ],
  },
];

describe("selectMobileGitHubUpdate", () => {
  it("picks the Android APK for Android devices and skips prereleases on stable builds", () => {
    const result = selectMobileGitHubUpdate(SAMPLE_RELEASES, "0.2.7", "android");
    expect(result).toEqual({
      status: "available",
      version: "0.2.8",
      assetName: "Romulus-0.2.8-android-arm64.apk",
      downloadUrl:
        "https://github.com/lucasram20/Romulus/releases/download/v0.2.8/Romulus-0.2.8-android-arm64.apk",
      releaseUrl: "https://github.com/lucasram20/Romulus/releases/tag/v0.2.8",
    });
  });

  it("picks the iOS IPA for iOS devices", () => {
    const result = selectMobileGitHubUpdate(SAMPLE_RELEASES, "0.2.7", "ios");
    expect(result).toEqual({
      status: "available",
      version: "0.2.8",
      assetName: "Romulus-0.2.8-ios-unsigned.ipa",
      downloadUrl:
        "https://github.com/lucasram20/Romulus/releases/download/v0.2.8/Romulus-0.2.8-ios-unsigned.ipa",
      releaseUrl: "https://github.com/lucasram20/Romulus/releases/tag/v0.2.8",
    });
  });

  it("reports current when already on the latest release", () => {
    expect(selectMobileGitHubUpdate(SAMPLE_RELEASES, "0.2.8", "android")).toEqual({
      status: "current",
    });
  });

  it("rejects assets hosted outside lucasram20/Romulus", () => {
    const spoofed: ReadonlyArray<MobileGitHubRelease> = [
      {
        tag_name: "v0.2.9",
        draft: false,
        prerelease: false,
        assets: [
          {
            name: "Romulus-0.2.9-android-arm64.apk",
            browser_download_url:
              "https://github.com/other-org/other-repo/releases/download/v0.2.9/Romulus-0.2.9-android-arm64.apk",
          },
        ],
      },
    ];
    const result = selectMobileGitHubUpdate(spoofed, "0.2.8", "android");
    expect(result).toEqual({
      status: "available",
      version: "0.2.9",
      assetName: null,
      downloadUrl: "https://github.com/lucasram20/Romulus/releases/tag/v0.2.9",
      releaseUrl: "https://github.com/lucasram20/Romulus/releases/tag/v0.2.9",
    });
  });
});

describe("checkMobileGitHubReleaseUpdate", () => {
  it("queries lucasram20/Romulus GitHub Releases API", async () => {
    const fetchMock = vi.fn(
      async () => new Response(JSON.stringify(SAMPLE_RELEASES), { status: 200 }),
    );
    const result = await checkMobileGitHubReleaseUpdate({
      currentVersion: "0.2.7",
      platform: "android",
      fetchImpl: fetchMock as unknown as typeof fetch,
    });
    expect(fetchMock).toHaveBeenCalledWith(
      ROMULUS_MOBILE_RELEASES_API_URL,
      expect.objectContaining({
        headers: expect.objectContaining({ Accept: "application/vnd.github+json" }),
      }),
    );
    expect(result.status).toBe("available");
  });
});
