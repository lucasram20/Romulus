import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen } from "@tauri-apps/api/event";

import type {
  AdvertisedEndpoint,
  AuthAccessTokenResult,
  AuthSessionState,
  BrowserImportResult,
  BrowserImportSource,
  BrowserImportSourceId,
  ClientSettings,
  ContextMenuItem,
  ContextMenuSource,
  DatabaseMigrationProgress,
  DesktopAppActivationRequest,
  DesktopAppActivationResponse,
  DesktopAppBranding,
  DesktopBridge,
  DesktopCaptureConfigApplied,
  DesktopCaptureConfigPreview,
  DesktopCaptureConfigRequest,
  DesktopCliCommandState,
  DesktopDiscoveredSshHost,
  DesktopEnvironmentBootstrap,
  DesktopAppleSpeechResult,
  DesktopMediaRead,
  DesktopPortForward,
  DesktopPreviewAnnotationTheme,
  DesktopPreviewAnnotationVoiceEvent,
  DesktopPreviewAnnotationVoiceState,
  DesktopPreviewBridge,
  DesktopPreviewFindResultEvent,
  DesktopPreviewOpenLinkEvent,
  DesktopPreviewPointerEvent,
  DesktopPreviewRecordingArtifact,
  DesktopPreviewRecordingInputEvent,
  DesktopPreviewScreenshotArtifact,
  DesktopPreviewTabState,
  DesktopPreviewTunnelAccessRequest,
  DesktopPreviewWebviewConfig,
  DesktopSnapShot,
  DesktopSnapShotAnimationDestination,
  DesktopSnapShotEvent,
  DesktopSnapShotId,
  DesktopSnapShotSetupAction,
  DesktopSnapShotShortcutAvailability,
  DesktopSnapShotState,
  DesktopServerExposureMode,
  DesktopServerExposureState,
  DesktopSshEnvironmentBootstrap,
  DesktopSshEnvironmentEnsureOptions,
  DesktopSshEnvironmentTarget,
  DesktopSshPasswordPromptRequest,
  DesktopTheme,
  DesktopUpdateActionResult,
  DesktopUpdateChannel,
  DesktopUpdateCheckResult,
  DesktopUpdateState,
  DesktopWslState,
  EditorId,
  EnvironmentId,
  ExecutionEnvironmentDescriptor,
  PickFolderOptions,
  PickedThemeFile,
  PreviewAnnotationSubmissionResult,
  PreviewCaptureFailureEncoded,
  QuitShortcutHintEvent,
  SnapShotShortcut,
  SystemSettingsPane,
} from "@t3tools/contracts";

import { isTauriRuntime } from "./environment";

/**
 * Tauri command arguments are passed with camelCase keys (Tauri v2's default
 * mapping onto snake_case Rust parameters) and `undefined` values dropped
 * before serialization.
 */
export const TAURI_BRIDGE_COMMANDS = {
  appActivation: {
    setReady: "desktop_app_activation_set_ready",
    complete: "desktop_app_activation_complete",
  },
  appleSpeech: {
    supportedLocales: "desktop_apple_speech_supported_locales",
    prepare: "desktop_apple_speech_prepare",
    transcribe: "desktop_apple_speech_transcribe",
  },
  audio: {
    restartService: "desktop_restart_audio_service",
  },
  cliCommand: {
    getState: "desktop_cli_command_get_state",
    install: "desktop_cli_command_install",
    uninstall: "desktop_cli_command_uninstall",
    addToPath: "desktop_cli_command_add_to_path",
  },
  connection: {
    getCatalog: "desktop_get_connection_catalog",
    setCatalog: "desktop_set_connection_catalog",
  },
  database: {
    getMigrationProgress: "desktop_get_database_migration_progress",
  },
  dialogs: {
    pickFolder: "desktop_pick_folder",
    pickProjectFavicon: "desktop_pick_project_favicon",
    pickThemeFiles: "desktop_pick_theme_files",
    toLocalBackendPath: "desktop_to_local_backend_path",
  },
  editors: {
    probeRemote: "desktop_probe_remote_editors",
  },
  environments: {
    getLocalBootstraps: "desktop_get_local_environment_bootstraps",
    getLocalEnabled: "desktop_get_local_environment_enabled",
    setLocalEnabled: "desktop_set_local_environment_enabled",
    getHostEnvironmentId: "desktop_get_host_environment_id",
    getLocalBearerToken: "desktop_get_local_environment_bearer_token",
  },
  files: {
    startFileDrag: "desktop_start_file_drag",
    readMedia: "desktop_read_media",
  },
  menus: {
    showContextMenu: "desktop_show_context_menu",
    pasteAsText: "desktop_paste_as_text",
  },
  notifications: {
    setBadge: "desktop_set_notification_badge",
  },
  permissions: {
    openSystemSettings: "desktop_open_system_settings",
    checkSystemPermission: "desktop_check_system_permission",
  },
  preview: {
    setForwardedShortcuts: "preview_set_forwarded_shortcuts",
    createTab: "preview_create_tab",
    closeTab: "preview_close_tab",
    registerWebview: "preview_register_webview",
    navigate: "preview_navigate",
    goBack: "preview_go_back",
    goForward: "preview_go_forward",
    refresh: "preview_refresh",
    stopLoading: "preview_stop_loading",
    zoomIn: "preview_zoom_in",
    zoomOut: "preview_zoom_out",
    resetZoom: "preview_reset_zoom",
    setZoomFactor: "preview_set_zoom_factor",
    hardReload: "preview_hard_reload",
    setColorScheme: "preview_set_color_scheme",
    setAudioMuted: "preview_set_audio_muted",
    findInPage: "preview_find_in_page",
    stopFindInPage: "preview_stop_find_in_page",
    setShown: "preview_set_shown",
    setCaptureDrawn: "preview_set_capture_drawn",
    setBounds: "preview_set_bounds",
    openDevTools: "preview_open_dev_tools",
    clearCookies: "preview_clear_cookies",
    clearCache: "preview_clear_cache",
    getConfig: "preview_get_config",
    resolveTunnelAccess: "preview_resolve_tunnel_access",
    forwardPort: "preview_forward_port",
    stopPortForward: "preview_stop_port_forward",
    listPortForwards: "preview_list_port_forwards",
    sharesLoopback: "preview_shares_loopback",
    listBrowserImportSources: "preview_list_browser_import_sources",
    importBrowserCookies: "preview_import_browser_cookies",
    setAnnotationTheme: "preview_set_annotation_theme",
    setAnnotationSendEnabled: "preview_set_annotation_send_enabled",
    annotationVoiceUpdate: "preview_annotation_voice_update",
    pickElement: "preview_pick_element",
    cancelPickElement: "preview_cancel_pick_element",
    captureScreenshot: "preview_capture_screenshot",
    revealArtifact: "preview_reveal_artifact",
    copyArtifactToClipboard: "preview_copy_artifact_to_clipboard",
    readArtifact: "preview_read_artifact",
    pictureInPictureOpen: "preview_picture_in_picture_open",
    pictureInPictureClose: "preview_picture_in_picture_close",
    startScreencast: "preview_start_screencast",
    stopScreencast: "preview_stop_screencast",
    saveRecording: "preview_save_recording",
  },
  providers: {
    receiveAuthCallback: "desktop_receive_provider_auth_callback",
    cancelAuthCallback: "desktop_cancel_provider_auth_callback",
  },
  serverExposure: {
    getState: "desktop_get_server_exposure_state",
    setMode: "desktop_set_server_exposure_mode",
    setTailscaleServeEnabled: "desktop_set_tailscale_serve_enabled",
    getAdvertisedEndpoints: "desktop_get_advertised_endpoints",
  },
  settings: {
    getClientSettings: "desktop_get_client_settings",
    setClientSettings: "desktop_set_client_settings",
  },
  shell: {
    openExternal: "desktop_open_external",
  },
  snapShot: {
    requestPermissions: "desktop_request_snap_shot_permissions",
    getState: "desktop_get_snap_shot_state",
    setup: "desktop_setup_snap_shot",
    previewConfig: "desktop_preview_snap_shot_config",
    applyConfig: "desktop_apply_snap_shot_config",
    checkShortcut: "desktop_check_snap_shot_shortcut",
    setShortcutSuppressed: "desktop_set_snap_shot_shortcut_suppressed",
    listPending: "desktop_list_pending_snap_shots",
    read: "desktop_read_snap_shot",
    setAnimationDestination: "desktop_set_snap_shot_animation_destination",
    dismissAnimation: "desktop_dismiss_snap_shot_animation",
    acknowledge: "desktop_acknowledge_snap_shot",
  },
  ssh: {
    discoverHosts: "desktop_discover_ssh_hosts",
    resolveHost: "desktop_resolve_ssh_host",
    ensureEnvironment: "desktop_ensure_ssh_environment",
    releaseTunnelClaim: "desktop_release_ssh_tunnel_claim",
    disconnectEnvironment: "desktop_disconnect_ssh_environment",
    fetchEnvironmentDescriptor: "desktop_fetch_ssh_environment_descriptor",
    bootstrapBearerSession: "desktop_bootstrap_ssh_bearer_session",
    fetchSessionState: "desktop_fetch_ssh_session_state",
    resolvePasswordPrompt: "desktop_resolve_ssh_password_prompt",
  },
  updates: {
    getState: "desktop_get_update_state",
    setChannel: "desktop_set_update_channel",
    check: "desktop_check_for_update",
    download: "desktop_download_update",
    install: "desktop_install_update",
  },
  webLinks: {
    setReady: "desktop_web_links_set_ready",
  },
  window: {
    reveal: "desktop_reveal_window",
    setTheme: "desktop_set_theme",
    getFullscreenState: "desktop_get_window_fullscreen_state",
    getZoomFactor: "desktop_get_window_zoom_factor",
    startDrag: "desktop_start_window_drag",
  },
  wsl: {
    getState: "desktop_get_wsl_state",
    setBackendEnabled: "desktop_set_wsl_backend_enabled",
    setDistro: "desktop_set_wsl_distro",
    setOnly: "desktop_set_wsl_only",
  },
} as const;

/**
 * Tauri event names backing every `on*` subscription. `crates/rom-desktop`
 * emits these payloads: bare strings where the listener takes one, and
 * `{ tabId, ... }` records where the listener takes two arguments.
 */
export const TAURI_BRIDGE_EVENTS = {
  appActivationRequest: "desktop:app-activation-request",
  menuAction: "desktop:menu-action",
  notificationBadgeClear: "desktop:notification-badge-clear",
  preview: {
    annotationVoiceEvent: "preview:annotation-voice-event",
    findResult: "preview:find-result",
    openLink: "preview:open-link",
    pointerEvent: "preview:pointer-event",
    portForwards: "preview:port-forwards",
    recordingInput: "preview:recording-input",
    stateChange: "preview:state-change",
    tunnelAccessRequest: "preview:tunnel-access-request",
  },
  quitShortcut: "desktop:quit-shortcut",
  snapShotEvent: "desktop:snap-shot-event",
  sshPasswordPrompt: "desktop:ssh-password-prompt",
  sshPasswordPromptSettled: "desktop:ssh-password-prompt-settled",
  trackpadScrollBegin: "desktop:trackpad-scroll-begin",
  trackpadScrollEnd: "desktop:trackpad-scroll-end",
  updateState: "desktop:update-state",
  webLinksOpen: "desktop:web-links-open",
  windowFullscreenStateChange: "desktop:window-fullscreen-state-change",
} as const;

function flattenCommandNames(node: unknown, out: Array<string>): Array<string> {
  if (typeof node === "string") {
    out.push(node);
  } else if (typeof node === "object" && node !== null) {
    for (const value of Object.values(node)) flattenCommandNames(value, out);
  }
  return out;
}

/** Every command name in the manifest; `crates/rom-desktop` implements exactly these. */
export const TAURI_BRIDGE_COMMAND_NAMES: readonly string[] = Object.freeze(
  flattenCommandNames(TAURI_BRIDGE_COMMANDS, []),
);

/** Injectable Tauri IPC surface, structurally matching `@tauri-apps/api`. */
export type TauriInvoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;

export type TauriListen = <T>(
  event: string,
  handler: (event: { readonly payload: T }) => void,
) => Promise<() => void>;

export interface TauriBridgeDeps {
  readonly invoke: TauriInvoke;
  readonly listen: TauriListen;
}

export interface TauriDesktopBridge extends DesktopBridge {
  /** Fills the synchronous getter caches; safe to call again. */
  readonly warmup: () => Promise<void>;
}

export interface PreviewHostBounds {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly visible: boolean;
}

interface TauriBridgeCache {
  localEnvironmentBootstraps: readonly DesktopEnvironmentBootstrap[];
  localEnvironmentEnabled: boolean;
  windowFullscreen: boolean;
  windowZoomFactor: number;
}

const EMPTY_BOOTSTRAPS: readonly DesktopEnvironmentBootstrap[] = Object.freeze([]);

/**
 * Static per-build branding resolved from the build version/stage so stable
 * releases report `"Beta"` (`"Romulus"`) while nightly/dev builds keep their
 * distinct stage badge.
 */
function resolveRomulusAppBranding(): DesktopAppBranding {
  const env = (
    import.meta as { readonly env?: { readonly APP_VERSION?: unknown; readonly DEV?: unknown } }
  ).env;
  const version = typeof env?.APP_VERSION === "string" ? env.APP_VERSION : "";
  const isNightly = version.toLowerCase().includes("-nightly");
  const isDev = env?.DEV === true;
  const stageLabel: DesktopAppBranding["stageLabel"] = isNightly
    ? "Nightly"
    : isDev
      ? "Dev"
      : "Beta";
  return Object.freeze({
    baseName: "Romulus",
    stageLabel,
    displayName: stageLabel === "Beta" ? "Romulus" : `Romulus (${stageLabel})`,
  });
}

const ROMULUS_APP_BRANDING: DesktopAppBranding = resolveRomulusAppBranding();

/** Relay telemetry is permanently stripped from Romulus; the answer is always false. */
const RELAY_TELEMETRY_ENABLED = false;

function invokeCommand<T>(
  deps: TauriBridgeDeps,
  command: string,
  args?: Record<string, unknown>,
): Promise<T> {
  if (args === undefined) return deps.invoke<T>(command);
  const cleaned: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(args)) {
    if (value !== undefined) cleaned[key] = value;
  }
  return deps.invoke<T>(command, cleaned);
}

function subscribe<T>(
  deps: TauriBridgeDeps,
  event: string,
  handler: (payload: T) => void,
): () => void {
  let active = true;
  let unlisten: (() => void) | undefined;
  void deps
    .listen<T>(event, (event) => handler(event.payload))
    .then((dispose) => {
      if (active) unlisten = dispose;
      else dispose();
    })
    .catch(() => undefined);
  return () => {
    active = false;
    unlisten?.();
  };
}

interface PreviewTabStateEventPayload {
  readonly tabId: string;
  readonly state: DesktopPreviewTabState;
}

interface PreviewAnnotationVoiceEventPayload {
  readonly tabId: string;
  readonly event: DesktopPreviewAnnotationVoiceEvent;
}

/** Reads a dropped file's native path; Tauri injects `path` on drag-and-drop File objects. */
function droppedFilePath(file: File): string {
  const candidate = (file as File & { readonly path?: unknown }).path;
  return typeof candidate === "string" ? candidate : file.name;
}

/** Maps `navigator`'s platform hints onto Electron-style platform strings. */
function detectClientPlatform(): string {
  if (typeof navigator === "undefined") return "unknown";
  const userAgent = typeof navigator.userAgent === "string" ? navigator.userAgent : "";
  if (/Windows/i.test(userAgent)) return "win32";
  if (/Mac OS X|Macintosh/i.test(userAgent)) return "darwin";
  if (/Linux|X11/i.test(userAgent) && !/Android/i.test(userAgent)) return "linux";
  if (/Android/i.test(userAgent)) return "android";
  if (/iPhone|iPad|iPod/i.test(userAgent)) return "ios";
  return "unknown";
}

interface DesktopMediaReadWire extends Omit<DesktopMediaRead, "data"> {
  readonly data: readonly number[];
}

function createTauriPreviewBridge(deps: TauriBridgeDeps): DesktopPreviewBridge {
  return {
    setForwardedShortcuts: (shortcuts) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.setForwardedShortcuts, { shortcuts }),
    createTab: (tabId, defaults) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.createTab, {
        tabId,
        ...(defaults ? { defaults } : {}),
      }),
    closeTab: (tabId) => invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.closeTab, { tabId }),
    registerWebview: (tabId, webContentsId) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.registerWebview, { tabId, webContentsId }),
    navigate: (tabId, url) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.navigate, { tabId, url }),
    goBack: (tabId) => invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.goBack, { tabId }),
    goForward: (tabId) => invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.goForward, { tabId }),
    refresh: (tabId) => invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.refresh, { tabId }),
    stopLoading: (tabId) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.stopLoading, { tabId }),
    zoomIn: (tabId) => invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.zoomIn, { tabId }),
    zoomOut: (tabId) => invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.zoomOut, { tabId }),
    resetZoom: (tabId) => invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.resetZoom, { tabId }),
    setZoomFactor: (tabId, zoomFactor) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.setZoomFactor, { tabId, zoomFactor }),
    hardReload: (tabId) => invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.hardReload, { tabId }),
    setColorScheme: (tabId, colorScheme) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.setColorScheme, { tabId, colorScheme }),
    setAudioMuted: (tabId, audioMuted) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.setAudioMuted, { tabId, audioMuted }),
    findInPage: (tabId, text, options) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.findInPage, {
        tabId,
        text,
        forward: options.forward,
        newSession: options.newSession,
      }),
    stopFindInPage: (tabId) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.stopFindInPage, { tabId }),
    setShown: (tabId, shown) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.setShown, { tabId, shown }),
    setCaptureDrawn: (tabId, drawn) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.setCaptureDrawn, { tabId, drawn }),
    openDevTools: (tabId) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.openDevTools, { tabId }),
    clearCookies: (environmentId, profileId) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.clearCookies, {
        environmentId,
        ...(profileId !== undefined ? { profileId } : {}),
      }),
    clearCache: (environmentId, profileId) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.clearCache, {
        environmentId,
        ...(profileId !== undefined ? { profileId } : {}),
      }),
    getPreviewConfig: (environmentId, profileId, tunnelLoopback) =>
      invokeCommand<DesktopPreviewWebviewConfig>(deps, TAURI_BRIDGE_COMMANDS.preview.getConfig, {
        environmentId,
        ...(profileId !== undefined ? { profileId } : {}),
        ...(tunnelLoopback !== undefined ? { tunnelLoopback } : {}),
      }),
    onTunnelAccessRequest: (listener) =>
      subscribe<DesktopPreviewTunnelAccessRequest>(
        deps,
        TAURI_BRIDGE_EVENTS.preview.tunnelAccessRequest,
        listener,
      ),
    resolveTunnelAccess: (requestId, url) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.resolveTunnelAccess, { requestId, url }),
    forwardPort: (environmentId, remotePort) =>
      invokeCommand<DesktopPortForward>(deps, TAURI_BRIDGE_COMMANDS.preview.forwardPort, {
        environmentId,
        remotePort,
      }),
    stopPortForward: (environmentId, remotePort) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.stopPortForward, {
        environmentId,
        remotePort,
      }),
    listPortForwards: () =>
      invokeCommand<readonly DesktopPortForward[]>(
        deps,
        TAURI_BRIDGE_COMMANDS.preview.listPortForwards,
      ),
    sharesLoopback: (environmentId) =>
      invokeCommand<boolean>(deps, TAURI_BRIDGE_COMMANDS.preview.sharesLoopback, { environmentId }),
    onPortForwards: (listener) =>
      subscribe<readonly DesktopPortForward[]>(
        deps,
        TAURI_BRIDGE_EVENTS.preview.portForwards,
        listener,
      ),
    listBrowserImportSources: () =>
      invokeCommand<readonly BrowserImportSource[]>(
        deps,
        TAURI_BRIDGE_COMMANDS.preview.listBrowserImportSources,
      ),
    importBrowserCookies: (input) =>
      invokeCommand<BrowserImportResult>(deps, TAURI_BRIDGE_COMMANDS.preview.importBrowserCookies, {
        environmentId: input.environmentId,
        sourceId: input.sourceId satisfies BrowserImportSourceId,
        sourceProfileDirectory: input.sourceProfileDirectory,
        targetProfileId: input.targetProfileId,
      }),
    setAnnotationTheme: (theme: DesktopPreviewAnnotationTheme) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.setAnnotationTheme, { theme }),
    setAnnotationSendEnabled: (tabId, enabled) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.setAnnotationSendEnabled, {
        tabId,
        enabled,
      }),
    annotationVoice: {
      onEvent: (listener) =>
        subscribe<PreviewAnnotationVoiceEventPayload>(
          deps,
          TAURI_BRIDGE_EVENTS.preview.annotationVoiceEvent,
          (payload) => {
            listener(payload.tabId, payload.event);
          },
        ),
      update: (state: DesktopPreviewAnnotationVoiceState) =>
        invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.annotationVoiceUpdate, { state }),
    },
    pickElement: (tabId, voice) =>
      invokeCommand<PreviewAnnotationSubmissionResult | null>(
        deps,
        TAURI_BRIDGE_COMMANDS.preview.pickElement,
        { tabId, ...(voice ? { voice } : {}) },
      ),
    cancelPickElement: (tabId) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.cancelPickElement, { tabId }),
    captureScreenshot: (tabId) =>
      invokeCommand<DesktopPreviewScreenshotArtifact | PreviewCaptureFailureEncoded>(
        deps,
        TAURI_BRIDGE_COMMANDS.preview.captureScreenshot,
        { tabId },
      ),
    revealArtifact: (path) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.revealArtifact, { path }),
    copyArtifactToClipboard: (path) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.copyArtifactToClipboard, { path }),
    readArtifact: async (artifactId, maxBytes) => {
      const bytes = await invokeCommand<readonly number[]>(
        deps,
        TAURI_BRIDGE_COMMANDS.preview.readArtifact,
        { artifactId, maxBytes },
      );
      return Uint8Array.from(bytes);
    },
    pictureInPicture: {
      open: (tabId) =>
        invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.pictureInPictureOpen, { tabId }),
      close: (tabId) =>
        invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.pictureInPictureClose, { tabId }),
    },
    recording: {
      onInput: (listener) =>
        subscribe<DesktopPreviewRecordingInputEvent>(
          deps,
          TAURI_BRIDGE_EVENTS.preview.recordingInput,
          listener,
        ),
      startScreencast: (tabId) =>
        invokeCommand<void | PreviewCaptureFailureEncoded>(
          deps,
          TAURI_BRIDGE_COMMANDS.preview.startScreencast,
          { tabId },
        ),
      stopScreencast: (tabId) =>
        invokeCommand(deps, TAURI_BRIDGE_COMMANDS.preview.stopScreencast, { tabId }),
      save: async (tabId, mimeType, data) => {
        const artifact = await invokeCommand<DesktopPreviewRecordingArtifact>(
          deps,
          TAURI_BRIDGE_COMMANDS.preview.saveRecording,
          { tabId, mimeType, data: Array.from(data) },
        );
        return artifact;
      },
    },
    onStateChange: (listener) =>
      subscribe<PreviewTabStateEventPayload>(
        deps,
        TAURI_BRIDGE_EVENTS.preview.stateChange,
        (payload) => {
          listener(payload.tabId, payload.state);
        },
      ),
    onPointerEvent: (listener) =>
      subscribe<DesktopPreviewPointerEvent>(
        deps,
        TAURI_BRIDGE_EVENTS.preview.pointerEvent,
        listener,
      ),
    onOpenLink: (listener) =>
      subscribe<DesktopPreviewOpenLinkEvent>(deps, TAURI_BRIDGE_EVENTS.preview.openLink, listener),
    onFindResult: (listener) =>
      subscribe<DesktopPreviewFindResultEvent>(
        deps,
        TAURI_BRIDGE_EVENTS.preview.findResult,
        listener,
      ),
  };
}

/**
 * Builds the complete `DesktopBridge` over injected Tauri IPC. The synchronous
 * getters (`getLocalEnvironmentBootstraps`, `getLocalEnvironmentEnabled`,
 * `getWindowFullscreenState`, `getWindowZoomFactor`) read a cache that
 * `warmup()` fills from Rust right after install.
 */
export function createTauriDesktopBridge(deps: TauriBridgeDeps): TauriDesktopBridge {
  const cache: TauriBridgeCache = {
    localEnvironmentBootstraps: EMPTY_BOOTSTRAPS,
    localEnvironmentEnabled: false,
    windowFullscreen: false,
    windowZoomFactor: 1,
  };
  let inFlightWarmup: Promise<void> | null = null;

  const bridge: TauriDesktopBridge = {
    getAppBranding: () => ROMULUS_APP_BRANDING,
    getDatabaseMigrationProgress: () =>
      invokeCommand<DatabaseMigrationProgress | null>(
        deps,
        TAURI_BRIDGE_COMMANDS.database.getMigrationProgress,
      ),
    getRelayTelemetryEnabled: () => RELAY_TELEMETRY_ENABLED,
    getPathForFile: droppedFilePath,
    getClientPlatform: detectClientPlatform,
    restartAudioService: () =>
      invokeCommand<boolean>(deps, TAURI_BRIDGE_COMMANDS.audio.restartService),

    setNotificationBadge: (badge) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.notifications.setBadge, {
        count: badge.count,
        image: badge.image,
      }),
    onNotificationBadgeClear: (listener) =>
      subscribe(deps, TAURI_BRIDGE_EVENTS.notificationBadgeClear, listener),
    onTrackpadScrollBegin: (listener) =>
      subscribe(deps, TAURI_BRIDGE_EVENTS.trackpadScrollBegin, listener),
    onTrackpadScrollEnd: (listener) =>
      subscribe(deps, TAURI_BRIDGE_EVENTS.trackpadScrollEnd, listener),
    revealWindow: () => invokeCommand(deps, TAURI_BRIDGE_COMMANDS.window.reveal),
    getSystemLocale: () => (typeof navigator === "undefined" ? null : navigator.language || null),
    getPreferredSystemLanguages: () =>
      typeof navigator === "undefined" ? [] : Object.freeze([...navigator.languages]),
    getLocalEnvironmentBootstraps: () => cache.localEnvironmentBootstraps,
    getLocalEnvironmentEnabled: () => cache.localEnvironmentEnabled,
    setLocalEnvironmentEnabled: (enabled) => {
      cache.localEnvironmentEnabled = enabled;
      return invokeCommand(deps, TAURI_BRIDGE_COMMANDS.environments.setLocalEnabled, { enabled });
    },
    getHostEnvironmentId: () =>
      invokeCommand<string | null>(deps, TAURI_BRIDGE_COMMANDS.environments.getHostEnvironmentId),
    getLocalEnvironmentBearerToken: () =>
      invokeCommand<string>(deps, TAURI_BRIDGE_COMMANDS.environments.getLocalBearerToken),
    getClientSettings: () =>
      invokeCommand<ClientSettings | null>(deps, TAURI_BRIDGE_COMMANDS.settings.getClientSettings),
    setClientSettings: (settings) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.settings.setClientSettings, { settings }),
    getConnectionCatalog: () =>
      invokeCommand<string | null>(deps, TAURI_BRIDGE_COMMANDS.connection.getCatalog),
    setConnectionCatalog: (catalog, sshTunnelClaim) =>
      invokeCommand<boolean>(deps, TAURI_BRIDGE_COMMANDS.connection.setCatalog, {
        catalog,
        ...(sshTunnelClaim !== undefined ? { sshTunnelClaim } : {}),
      }),
    discoverSshHosts: () =>
      invokeCommand<readonly DesktopDiscoveredSshHost[]>(
        deps,
        TAURI_BRIDGE_COMMANDS.ssh.discoverHosts,
      ),
    resolveSshHost: (alias) =>
      invokeCommand<DesktopSshEnvironmentTarget>(deps, TAURI_BRIDGE_COMMANDS.ssh.resolveHost, {
        alias,
      }),
    requestSnapShotPermissions: (includeAccessibility) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.snapShot.requestPermissions, {
        includeAccessibility,
      }),
    getSnapShotState: () =>
      invokeCommand<DesktopSnapShotState>(deps, TAURI_BRIDGE_COMMANDS.snapShot.getState),
    setupSnapShot: (action: DesktopSnapShotSetupAction) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.snapShot.setup, { action }),
    previewSnapShotConfig: (request: DesktopCaptureConfigRequest) =>
      invokeCommand<DesktopCaptureConfigPreview | null>(
        deps,
        TAURI_BRIDGE_COMMANDS.snapShot.previewConfig,
        { request },
      ),
    applySnapShotConfig: (previewId) =>
      invokeCommand<DesktopCaptureConfigApplied>(deps, TAURI_BRIDGE_COMMANDS.snapShot.applyConfig, {
        previewId,
      }),
    checkSnapShotShortcut: (shortcut: SnapShotShortcut) =>
      invokeCommand<DesktopSnapShotShortcutAvailability>(
        deps,
        TAURI_BRIDGE_COMMANDS.snapShot.checkShortcut,
        { shortcut },
      ),
    setSnapShotShortcutSuppressed: (suppressed) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.snapShot.setShortcutSuppressed, { suppressed }),
    listPendingSnapShots: () =>
      invokeCommand<readonly DesktopSnapShot[]>(deps, TAURI_BRIDGE_COMMANDS.snapShot.listPending),
    readSnapShot: (id) =>
      invokeCommand<DesktopSnapShot>(deps, TAURI_BRIDGE_COMMANDS.snapShot.read, { id }),
    setSnapShotAnimationDestination: (destination: DesktopSnapShotAnimationDestination) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.snapShot.setAnimationDestination, { destination }),
    dismissSnapShotAnimation: (id: DesktopSnapShotId) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.snapShot.dismissAnimation, { id }),
    acknowledgeSnapShot: (id) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.snapShot.acknowledge, { id }),
    ensureSshEnvironment: (
      target: DesktopSshEnvironmentTarget,
      options?: DesktopSshEnvironmentEnsureOptions,
    ) =>
      invokeCommand<DesktopSshEnvironmentBootstrap>(
        deps,
        TAURI_BRIDGE_COMMANDS.ssh.ensureEnvironment,
        {
          target,
          ...(options ? { options } : {}),
        },
      ),
    releaseSshTunnelClaim: (claim) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.ssh.releaseTunnelClaim, { claim }),
    disconnectSshEnvironment: (target: DesktopSshEnvironmentTarget) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.ssh.disconnectEnvironment, { target }),
    fetchSshEnvironmentDescriptor: (httpBaseUrl) =>
      invokeCommand<ExecutionEnvironmentDescriptor>(
        deps,
        TAURI_BRIDGE_COMMANDS.ssh.fetchEnvironmentDescriptor,
        { httpBaseUrl },
      ),
    bootstrapSshBearerSession: (httpBaseUrl, credential) =>
      invokeCommand<AuthAccessTokenResult>(deps, TAURI_BRIDGE_COMMANDS.ssh.bootstrapBearerSession, {
        httpBaseUrl,
        credential,
      }),
    fetchSshSessionState: (httpBaseUrl, bearerToken) =>
      invokeCommand<AuthSessionState>(deps, TAURI_BRIDGE_COMMANDS.ssh.fetchSessionState, {
        httpBaseUrl,
        bearerToken,
      }),
    onSshPasswordPrompt: (listener) =>
      subscribe<DesktopSshPasswordPromptRequest>(
        deps,
        TAURI_BRIDGE_EVENTS.sshPasswordPrompt,
        listener,
      ),
    onSshPasswordPromptSettled: (listener) =>
      subscribe<string>(deps, TAURI_BRIDGE_EVENTS.sshPasswordPromptSettled, listener),
    resolveSshPasswordPrompt: (requestId, password) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.ssh.resolvePasswordPrompt, { requestId, password }),
    getServerExposureState: () =>
      invokeCommand<DesktopServerExposureState>(
        deps,
        TAURI_BRIDGE_COMMANDS.serverExposure.getState,
      ),
    setServerExposureMode: (mode: DesktopServerExposureMode) =>
      invokeCommand<DesktopServerExposureState>(
        deps,
        TAURI_BRIDGE_COMMANDS.serverExposure.setMode,
        {
          mode,
        },
      ),
    setTailscaleServeEnabled: (input) =>
      invokeCommand<DesktopServerExposureState>(
        deps,
        TAURI_BRIDGE_COMMANDS.serverExposure.setTailscaleServeEnabled,
        { enabled: input.enabled, ...(input.port !== undefined ? { port: input.port } : {}) },
      ),
    getAdvertisedEndpoints: () =>
      invokeCommand<readonly AdvertisedEndpoint[]>(
        deps,
        TAURI_BRIDGE_COMMANDS.serverExposure.getAdvertisedEndpoints,
      ),
    getWslState: () => invokeCommand<DesktopWslState>(deps, TAURI_BRIDGE_COMMANDS.wsl.getState),
    setWslBackendEnabled: (enabled) =>
      invokeCommand<DesktopWslState>(deps, TAURI_BRIDGE_COMMANDS.wsl.setBackendEnabled, {
        enabled,
      }),
    setWslDistro: (distro) =>
      invokeCommand<DesktopWslState>(deps, TAURI_BRIDGE_COMMANDS.wsl.setDistro, { distro }),
    setWslOnly: (enabled) =>
      invokeCommand<DesktopWslState>(deps, TAURI_BRIDGE_COMMANDS.wsl.setOnly, { enabled }),
    pickFolder: (options?: PickFolderOptions) =>
      invokeCommand<string | null>(deps, TAURI_BRIDGE_COMMANDS.dialogs.pickFolder, {
        initialPath: options?.initialPath ?? null,
        ...(options?.targetEnvironmentId !== undefined
          ? { targetEnvironmentId: options.targetEnvironmentId }
          : {}),
      }),
    toLocalBackendPath: (backendId, windowsPath) =>
      invokeCommand<string | null>(deps, TAURI_BRIDGE_COMMANDS.dialogs.toLocalBackendPath, {
        backendId,
        windowsPath,
      }),
    pickProjectFavicon: (initialPath?: string) =>
      invokeCommand<string | null>(
        deps,
        TAURI_BRIDGE_COMMANDS.dialogs.pickProjectFavicon,
        initialPath !== undefined ? { initialPath } : {},
      ),
    pickThemeFiles: () =>
      invokeCommand<readonly PickedThemeFile[] | null>(
        deps,
        TAURI_BRIDGE_COMMANDS.dialogs.pickThemeFiles,
      ),
    setTheme: (theme: DesktopTheme) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.window.setTheme, { theme }),
    showContextMenu: async <T extends string>(
      items: readonly ContextMenuItem<T>[],
      position?: { x: number; y: number },
      source?: ContextMenuSource,
    ) => {
      const selected = await invokeCommand<T | null>(
        deps,
        TAURI_BRIDGE_COMMANDS.menus.showContextMenu,
        {
          items,
          ...(position ? { position } : {}),
          ...(source !== undefined ? { source } : {}),
        },
      );
      return selected;
    },
    receiveProviderAuthCallback: (authorizationUrl) =>
      invokeCommand<string>(deps, TAURI_BRIDGE_COMMANDS.providers.receiveAuthCallback, {
        authorizationUrl,
      }),
    cancelProviderAuthCallback: (authorizationUrl) =>
      invokeCommand(deps, TAURI_BRIDGE_COMMANDS.providers.cancelAuthCallback, { authorizationUrl }),
    startFileDrag: (input: { environmentId: EnvironmentId; path: string }) =>
      invokeCommand<boolean>(deps, TAURI_BRIDGE_COMMANDS.files.startFileDrag, {
        environmentId: input.environmentId,
        path: input.path,
      }),
    openExternal: (url) =>
      invokeCommand<boolean>(deps, TAURI_BRIDGE_COMMANDS.shell.openExternal, { url }),
    readMedia: async (url) => {
      const media = await invokeCommand<DesktopMediaReadWire | null>(
        deps,
        TAURI_BRIDGE_COMMANDS.files.readMedia,
        { url },
      );
      return media ? { ...media, data: Uint8Array.from(media.data) } : null;
    },
    openSystemSettings: (pane: SystemSettingsPane) =>
      invokeCommand<boolean>(deps, TAURI_BRIDGE_COMMANDS.permissions.openSystemSettings, { pane }),
    checkSystemPermission: (pane: SystemSettingsPane) =>
      invokeCommand<boolean>(deps, TAURI_BRIDGE_COMMANDS.permissions.checkSystemPermission, {
        pane,
      }),
    probeRemoteEditors: () =>
      invokeCommand<readonly EditorId[]>(deps, TAURI_BRIDGE_COMMANDS.editors.probeRemote),
    pasteAsText: () => invokeCommand(deps, TAURI_BRIDGE_COMMANDS.menus.pasteAsText),
    onMenuAction: (listener) => subscribe<string>(deps, TAURI_BRIDGE_EVENTS.menuAction, listener),
    onSnapShotEvent: (listener) =>
      subscribe<DesktopSnapShotEvent>(deps, TAURI_BRIDGE_EVENTS.snapShotEvent, listener),
    onQuitShortcut: (listener) =>
      subscribe<QuitShortcutHintEvent>(deps, TAURI_BRIDGE_EVENTS.quitShortcut, listener),
    getWindowFullscreenState: () => cache.windowFullscreen,
    onWindowFullscreenStateChange: (listener) =>
      subscribe<boolean>(deps, TAURI_BRIDGE_EVENTS.windowFullscreenStateChange, (fullscreen) => {
        cache.windowFullscreen = fullscreen;
        listener(fullscreen);
      }),
    getWindowZoomFactor: () => cache.windowZoomFactor,
    getUpdateState: () =>
      invokeCommand<DesktopUpdateState>(deps, TAURI_BRIDGE_COMMANDS.updates.getState),
    setUpdateChannel: (channel: DesktopUpdateChannel, minimumVersion?: string) =>
      invokeCommand<DesktopUpdateState>(deps, TAURI_BRIDGE_COMMANDS.updates.setChannel, {
        channel,
        ...(minimumVersion !== undefined ? { minimumVersion } : {}),
      }),
    checkForUpdate: () =>
      invokeCommand<DesktopUpdateCheckResult>(deps, TAURI_BRIDGE_COMMANDS.updates.check),
    downloadUpdate: () =>
      invokeCommand<DesktopUpdateActionResult>(deps, TAURI_BRIDGE_COMMANDS.updates.download),
    installUpdate: (expectedVersion?: string) =>
      invokeCommand<DesktopUpdateActionResult>(
        deps,
        TAURI_BRIDGE_COMMANDS.updates.install,
        expectedVersion !== undefined ? { expectedVersion } : {},
      ),
    onUpdateState: (listener) =>
      subscribe<DesktopUpdateState>(deps, TAURI_BRIDGE_EVENTS.updateState, listener),
    cliCommand: {
      getState: () =>
        invokeCommand<DesktopCliCommandState>(deps, TAURI_BRIDGE_COMMANDS.cliCommand.getState),
      install: () =>
        invokeCommand<DesktopCliCommandState>(deps, TAURI_BRIDGE_COMMANDS.cliCommand.install),
      uninstall: () =>
        invokeCommand<DesktopCliCommandState>(deps, TAURI_BRIDGE_COMMANDS.cliCommand.uninstall),
      addToPath: () =>
        invokeCommand<DesktopCliCommandState>(deps, TAURI_BRIDGE_COMMANDS.cliCommand.addToPath),
    },
    webLinks: {
      setReady: (ready) => invokeCommand(deps, TAURI_BRIDGE_COMMANDS.webLinks.setReady, { ready }),
      onOpen: (listener) => subscribe<string>(deps, TAURI_BRIDGE_EVENTS.webLinksOpen, listener),
    },
    appActivation: {
      setReady: (ready) =>
        invokeCommand(deps, TAURI_BRIDGE_COMMANDS.appActivation.setReady, { ready }),
      complete: (response: DesktopAppActivationResponse) =>
        invokeCommand(deps, TAURI_BRIDGE_COMMANDS.appActivation.complete, { response }),
      onRequest: (listener) =>
        subscribe<DesktopAppActivationRequest>(
          deps,
          TAURI_BRIDGE_EVENTS.appActivationRequest,
          listener,
        ),
    },
    preview: createTauriPreviewBridge(deps),
    appleSpeech: {
      supportedLocales: () =>
        invokeCommand<readonly string[]>(deps, TAURI_BRIDGE_COMMANDS.appleSpeech.supportedLocales),
      prepare: (locale) =>
        invokeCommand<DesktopAppleSpeechResult>(deps, TAURI_BRIDGE_COMMANDS.appleSpeech.prepare, {
          locale,
        }),
      transcribe: (input) =>
        invokeCommand<DesktopAppleSpeechResult>(
          deps,
          TAURI_BRIDGE_COMMANDS.appleSpeech.transcribe,
          {
            locale: input.locale,
            pcm: Array.from(input.pcm),
          },
        ),
    },
    warmup: () => {
      if (inFlightWarmup !== null) return inFlightWarmup;
      const run = (async () => {
        const [bootstraps, enabled, fullscreen, zoomFactor] = await Promise.all([
          invokeCommand<readonly DesktopEnvironmentBootstrap[]>(
            deps,
            TAURI_BRIDGE_COMMANDS.environments.getLocalBootstraps,
          ).catch(() => EMPTY_BOOTSTRAPS),
          invokeCommand<boolean>(deps, TAURI_BRIDGE_COMMANDS.environments.getLocalEnabled).catch(
            () => false,
          ),
          invokeCommand<boolean>(deps, TAURI_BRIDGE_COMMANDS.window.getFullscreenState).catch(
            () => false,
          ),
          invokeCommand<number>(deps, TAURI_BRIDGE_COMMANDS.window.getZoomFactor).catch(() => 1),
        ]);
        cache.localEnvironmentBootstraps = bootstraps;
        cache.localEnvironmentEnabled = enabled;
        cache.windowFullscreen = fullscreen;
        cache.windowZoomFactor = zoomFactor;
      })().finally(() => {
        inFlightWarmup = null;
      });
      inFlightWarmup = run;
      return run;
    },
  };

  return bridge;
}

function isTauriDesktopBridge(value: DesktopBridge): value is TauriDesktopBridge {
  return "warmup" in value;
}

/**
 * Installs the bridge on the real Tauri IPC surface and exposes it as
 * `window.desktopBridge` before the app renders. Idempotent: repeat calls
 * return the installed instance. Returns `null` outside Tauri or without a
 * `window`, so plain-browser pages keep a no-op bridge environment.
 */
export function installTauriDesktopBridge(deps?: TauriBridgeDeps): TauriDesktopBridge | null {
  if (typeof window === "undefined") return null;
  const existing = window.desktopBridge;
  if (existing && isTauriDesktopBridge(existing)) return existing;
  if (!isTauriRuntime()) return null;
  const bridge = createTauriDesktopBridge(deps ?? { invoke: tauriInvoke, listen: tauriListen });
  window.desktopBridge = bridge;
  void bridge.warmup();
  return bridge;
}
