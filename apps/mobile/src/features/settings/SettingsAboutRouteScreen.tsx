import { T, useGT } from "gt-react-native";
import * as Dialog from "../../components/ui/Dialog";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import * as Application from "expo-application";
import Constants from "expo-constants";
import { settlePromise } from "@t3tools/client-runtime/state/runtime";
import { useRef, useState } from "react";
import { Platform, Pressable, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useDeadlinePassed } from "../../lib/clock";
import { tryOpenWebLink } from "../../lib/openExternalUrl";
import {
  type AppUpdateCheckState,
  isAppUpdateCheckAvailable,
  registerHiddenUpdateTap,
  runAppUpdateCheck,
} from "../updates/app-updates";
import {
  checkMobileGitHubReleaseUpdate,
  type MobileGitHubUpdateResult,
  type MobileReleasePlatform,
} from "../updates/github-release-updates";
import { SettingsRow } from "./components/SettingsRow";
import { SettingsSection } from "./components/SettingsSection";
import { SettingsScreen } from "./components/SettingsScreen";

export function SettingsAboutRouteScreen() {
  const gt = useGT();
  const insets = useSafeAreaInsets();

  return (
    <SettingsScreen title={gt`About`}>
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        showsVerticalScrollIndicator={false}
        className="flex-1"
        contentContainerClassName="gap-6 px-5 pt-4"
        contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 18) + 18 }}
      >
        <AppSettingsSection />
        <Text className="px-2 text-sm leading-normal text-foreground-muted">
          <T>
            Romulus is a privacy-hardened open-source fork with product telemetry, analytics, and
            crash reporting stripped out.
          </T>
        </Text>
      </ScrollView>
    </SettingsScreen>
  );
}

function AppSettingsSection() {
  const gt = useGT();
  const [checkState, setCheckState] = useState<{
    readonly state: AppUpdateCheckState;
    // "Up to date" is a confirmation that fades back to idle.
    readonly settledUntil: number | null;
  }>({ state: "idle", settledUntil: null });
  const [releaseCheckState, setReleaseCheckState] = useState<
    | { readonly status: "idle" }
    | { readonly status: "checking" }
    | { readonly status: "current" }
    | {
        readonly status: "available";
        readonly update: Extract<MobileGitHubUpdateResult, { status: "available" }>;
      }
  >({ status: "idle" });
  const confirmationExpired = useDeadlinePassed(checkState.settledUntil);
  const updateState =
    checkState.state === "current" && confirmationExpired ? "idle" : checkState.state;
  const updateInFlight = useRef(false);
  const releaseCheckInFlight = useRef(false);
  const hiddenUpdateTapCount = useRef(0);

  const version = Constants.expoConfig?.version ?? "0.0.0";
  // Match app.config.ts's production fallback to avoid mislabeling builds as development.
  const variant = (Constants.expoConfig?.extra?.appVariant as string | undefined) ?? "production";
  const variantLabel = variant === "production" ? "" : capitalize(variant);
  // EAS assigns build numbers remotely; only the installed binary knows its own.
  const build = Application.nativeBuildVersion;
  const versionWithBuild = build ? `${version} (${build})` : version;
  const versionLabel = variantLabel ? `${versionWithBuild} · ${variantLabel}` : versionWithBuild;
  const updateCheckAvailable = isAppUpdateCheckAvailable();
  const busy =
    updateState === "checking" || updateState === "downloading" || updateState === "restarting";
  const mobileReleasePlatform: MobileReleasePlatform | null =
    Platform.OS === "android" || Platform.OS === "ios" ? Platform.OS : null;

  async function checkForGitHubReleaseUpdate() {
    if (mobileReleasePlatform === null || releaseCheckInFlight.current) return;
    if (releaseCheckState.status === "available") {
      await tryOpenWebLink(releaseCheckState.update.downloadUrl);
      return;
    }
    releaseCheckInFlight.current = true;
    setReleaseCheckState({ status: "checking" });
    try {
      const result = await checkMobileGitHubReleaseUpdate({
        currentVersion: version,
        platform: mobileReleasePlatform,
      });
      if (result.status === "available") {
        setReleaseCheckState({ status: "available", update: result });
        Dialog.alert(
          gt`Update available`,
          gt`Romulus v${{ version: result.version }} is available on GitHub Releases.`,
          [
            { style: "cancel", text: gt`Later` },
            {
              text: gt`Download`,
              onPress: () => {
                void tryOpenWebLink(result.downloadUrl);
              },
            },
          ],
          { cancelable: true },
        );
      } else {
        setReleaseCheckState({ status: "current" });
      }
    } catch (error) {
      setReleaseCheckState({ status: "idle" });
      Dialog.alert(
        gt`Update check failed`,
        error instanceof Error ? error.message : gt`Could not check GitHub releases.`,
      );
    } finally {
      releaseCheckInFlight.current = false;
    }
  }

  async function checkForUpdate() {
    // disabled updates next render; the ref blocks same-frame double taps.
    if (updateInFlight.current) return;
    updateInFlight.current = true;
    // Failures arrive through onFailure; the settled result only matters for unlocking.
    await settlePromise(() =>
      runAppUpdateCheck({
        applyMode: "immediate",
        onFailure: (message) => Dialog.alert(gt`Update failed`, message),
        onStateChange: (state) =>
          setCheckState({
            state,
            settledUntil: state === "current" ? Date.now() + 3000 : null,
          }),
      }),
    );
    updateInFlight.current = false;
  }

  function handleVersionPress() {
    if (!updateCheckAvailable || updateInFlight.current) return;
    const tap = registerHiddenUpdateTap(hiddenUpdateTapCount.current);
    hiddenUpdateTapCount.current = tap.nextCount;
    if (tap.shouldCheck) {
      void checkForUpdate();
    }
  }

  const statusLabel =
    updateState === "checking"
      ? gt`Checking…`
      : updateState === "downloading"
        ? gt`Downloading…`
        : updateState === "ready"
          ? gt`Update ready`
          : updateState === "restarting"
            ? gt`Restarting…`
            : updateState === "current"
              ? gt`Up to date`
              : null;

  const versionRow = (
    <View className="flex-row items-center gap-4 p-4">
      <SymbolView
        name="info.circle"
        size={22}
        tintColorClassName="accent-icon"
        type="monochrome"
        weight="regular"
      />
      <Text className="flex-1 text-lg text-foreground">
        <T>Version</T>
      </Text>
      <View className="items-end">
        <Text className="text-lg text-foreground-muted">{versionLabel}</Text>
        {statusLabel ? (
          <Text className="text-xs text-foreground-muted/70">{statusLabel}</Text>
        ) : null}
      </View>
    </View>
  );

  return (
    <SettingsSection title={gt({ context: "settings section about this mobile app" })`App`}>
      <SettingsRow icon="internaldrive" label={gt`Client Storage`} target="SettingsClientStorage" />
      <SettingsRow icon="stethoscope" label={gt`Diagnostics`} target="SettingsDiagnostics" />
      <SettingsRow
        icon="doc.on.doc"
        label={gt`Open source licenses`}
        target="SettingsOpenSourceLicenses"
      />
      {mobileReleasePlatform !== null ? (
        <SettingsRow
          icon="arrow.down.circle"
          label={
            releaseCheckState.status === "available" ? gt`Download update` : gt`Check for updates`
          }
          value={
            releaseCheckState.status === "checking"
              ? gt`Checking…`
              : releaseCheckState.status === "current"
                ? gt`Up to date`
                : releaseCheckState.status === "available"
                  ? `v${releaseCheckState.update.version}`
                  : undefined
          }
          disabled={releaseCheckState.status === "checking"}
          onPress={() => {
            void checkForGitHubReleaseUpdate();
          }}
        />
      ) : null}
      {updateCheckAvailable ? (
        <Pressable
          accessibilityLabel={gt`Version ${{ version: versionLabel }}`}
          accessibilityRole="text"
          disabled={busy}
          onPress={handleVersionPress}
        >
          {versionRow}
        </Pressable>
      ) : (
        versionRow
      )}
    </SettingsSection>
  );
}

function capitalize(value: string): string {
  return value.length > 0 ? value.charAt(0).toUpperCase() + value.slice(1) : value;
}
