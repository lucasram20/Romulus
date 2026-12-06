import { createContext, useCallback, useContext, useMemo, useState, type ReactNode } from "react";

/**
 * Lightweight workspace i18n: six bundled catalogs, runtime locale switching,
 * and an English fallback for any missing key. The wordmark stays "Rom" in
 * every catalog; product names are never translated.
 */

export const ROMULUS_LOCALES = ["en", "es", "fr", "de", "ja", "zh"] as const;
export type RomulusLocale = (typeof ROMULUS_LOCALES)[number];

export const DEFAULT_LOCALE: RomulusLocale = "en";

export const LOCALE_STORAGE_KEY = "rom-locale";

export const LOCALE_LABELS: Readonly<Record<RomulusLocale, string>> = Object.freeze({
  en: "English",
  es: "Español",
  fr: "Français",
  de: "Deutsch",
  ja: "日本語",
  zh: "中文",
});

export type Catalog = Readonly<Record<string, string>>;

const en: Catalog = Object.freeze({
  "settings.language": "Language",
  "theme.choice": "Theme",
  "app.tagline": "Privacy-first control plane for coding agents.",
  "nav.workspace": "Workspace",
  "nav.settings": "Settings",
  "nav.welcome": "Welcome",
  "nav.privacy": "Privacy",
  "nav.licenses": "Licenses",
  "nav.pullRequests": "Pull requests",
  "nav.issues": "Issues",
  "nav.usage": "Usage",
  "workspace.inbox": "Inbox",
  "workspace.newThread": "New thread",
  "workspace.emptyTitle": "No threads yet",
  "workspace.emptyDetail": "Start a thread from the composer below.",
  "workspace.searchPlaceholder": "Search threads…",
  "workspace.recentSearches": "Recent searches",
  "workspace.clearSearchHistory": "Clear search history",
  "workspace.noSearchMatches": "No matching threads",
  "workspace.queue.active": "Active",
  "workspace.queue.pinned": "Pinned",
  "workspace.queue.settled": "Settled",
  "workspace.queue.snoozed": "Snoozed",
  "workspace.queue.archived": "Archived",
  "thread.composerPlaceholder": "Ask Rom anything…",
  "thread.send": "Send",
  "thread.sendAndNextHint": "{shortcut} sends and goes to next thread",
  "thread.working": "Working",
  "thread.subagents.one": "1 subagent",
  "thread.subagents.other": "{count} subagents",
  "thread.goal.title": "Goal",
  "thread.goal.resume": "Resume",
  "thread.goal.clear": "Clear",
  "thread.details.pullRequests": "Pull requests",
  "thread.details.issues": "Issues",
  "thread.details.showMore": "Show {count} more",
  "thread.details.showLess": "Show less",
  "thread.delete": "Delete thread",
  "thread.deleteConfirm": "Delete this thread?",
  "thread.deleteWorktreeOption": "Also remove worktree ({name})",
  "thread.deleteSharedWorktreeNote": "Worktree is shared with another thread and will be kept.",
  "thread.deleteAction": "Delete",
  "thread.model": "Model",
  "thread.effort": "Effort",
  "thread.mode": "Mode",
  "thread.diffs": "Diffs",
  "thread.terminal": "Terminal",
  "thread.preview": "Preview",
  "thread.permissions.title": "Permission requested",
  "thread.permissions.approve": "Approve",
  "thread.permissions.reject": "Reject",
  "diff.addToDraft": "Add to draft",
  "settings.title": "Settings",
  "settings.providers": "Providers",
  "settings.providersHint": "Mistral Vibe (ACP), Replay (dev), and every configured CLI agent.",
  "settings.keybindings": "Keybindings",
  "settings.remote": "Remote exposure",
  "settings.navigation": "Navigation",
  "settings.navigationHint":
    "Choose which links appear in the sidebar. Settings always stays visible. Saved on this device.",
  "settings.navigationShowAll": "Show all",
  "settings.mcp": "MCP servers",
  "settings.mcpHint":
    "HTTP MCP server URLs can reference environment variables such as $MCP_URL or ${MCP_URL}.",
  "settings.mcpNamePlaceholder": "Server name",
  "settings.mcpUrlPlaceholder": "https://mcp.${MCP_DOMAIN}/mcp or ${MCP_URL}",
  "settings.mcpAdd": "Add server",
  "settings.mcpUrlInvalid": "Enter a valid http(s) URL or environment variable reference.",
  "settings.mcpUrlMissing": "Server URL is required.",
  "settings.mcpNameInvalid": "Use letters, numbers, dots, underscores, or hyphens.",
  "settings.mcpNameDuplicate": "A server with this name already exists.",
  "settings.linkEnvironment": "Link environment",
  "settings.linkEnvironmentPlaceholder": "Peer address or pairing code",
  "settings.linkEnvironmentErrorTitle": "Could not link the environment",
  "settings.benchmarks": "Usage & voice benchmarks",
  "settings.benchmarksHint": "Numbers, percentages, and durations follow your selected language.",
  "settings.benchmarksCacheHit": "Cache hit rate",
  "settings.benchmarksStepDuration": "Typical step time",
  "settings.benchmarksVoiceSpeed": "Voice model speed",
  "settings.benchmarksVoiceError": "Voice error rate",
  "settings.privacy": "Privacy",
  "settings.privacyHint":
    "Zero telemetry. Nothing leaves this machine unless you connect a server.",
  "settings.storage": "Storage & diagnostics",
  "welcome.title": "Welcome to Rom",
  "welcome.detail": "Pair a local environment or connect to a remote one.",
  "welcome.pairLocal": "Use local environment",
  "welcome.pairRemote": "Connect over network",
  "common.cancel": "Cancel",
  "common.retry": "Retry",
  "palette.placeholder": "Type a command…",
  "palette.recentSearches": "Recent searches",
  "palette.clearHistory": "Clear history",
  "connection.connected": "Connected",
  "connection.connecting": "Connecting…",
  "connection.reconnecting": "Reconnecting…",
  "connection.disconnected": "Offline",
  "connection.failed": "Connection failed",
});

const es: Catalog = Object.freeze({
  "settings.language": "Idioma",
  "theme.choice": "Tema",
  "app.tagline": "Plano de control de agentes de código, sin telemetría.",
  "nav.workspace": "Espacio",
  "nav.settings": "Ajustes",
  "nav.welcome": "Bienvenida",
  "nav.pullRequests": "Pull requests",
  "nav.issues": "Incidencias",
  "nav.usage": "Uso",
  "workspace.inbox": "Bandeja",
  "workspace.newThread": "Nuevo hilo",
  "workspace.emptyTitle": "Aún no hay hilos",
  "workspace.emptyDetail": "Empieza un hilo desde el compositor.",
  "workspace.searchPlaceholder": "Buscar hilos…",
  "workspace.recentSearches": "Búsquedas recientes",
  "workspace.clearSearchHistory": "Borrar historial",
  "diff.addToDraft": "Añadir al borrador",
  "workspace.queue.active": "Activos",
  "workspace.queue.pinned": "Fijados",
  "workspace.queue.settled": "Cerrados",
  "workspace.queue.snoozed": "En pausa",
  "workspace.queue.archived": "Archivados",
  "thread.composerPlaceholder": "Pregunta a Rom…",
  "thread.send": "Enviar",
  "thread.model": "Modelo",
  "thread.effort": "Esfuerzo",
  "thread.mode": "Modo",
  "thread.diffs": "Diferencias",
  "thread.terminal": "Terminal",
  "thread.preview": "Vista previa",
  "thread.permissions.title": "Permiso solicitado",
  "thread.permissions.approve": "Aprobar",
  "thread.permissions.reject": "Rechazar",
  "settings.title": "Ajustes",
  "settings.providers": "Proveedores",
  "settings.privacy": "Privacidad",
  "settings.storage": "Almacenamiento y diagnóstico",
  "welcome.title": "Te damos la bienvenida a Rom",
  "welcome.pairLocal": "Usar entorno local",
  "welcome.pairRemote": "Conectar por red",
  "common.cancel": "Cancelar",
  "common.retry": "Reintentar",
  "palette.placeholder": "Escribe un comando…",
  "connection.connected": "Conectado",
  "connection.connecting": "Conectando…",
  "connection.reconnecting": "Reconectando…",
  "connection.disconnected": "Sin conexión",
  "connection.failed": "Fallo de conexión",
});

const fr: Catalog = Object.freeze({
  "settings.language": "Langue",
  "theme.choice": "Thème",
  "app.tagline": "Plan de contrôle des agents de code, sans télémétrie.",
  "nav.workspace": "Espace",
  "nav.settings": "Réglages",
  "nav.welcome": "Bienvenue",
  "nav.pullRequests": "Pull requests",
  "nav.issues": "Tickets",
  "nav.usage": "Utilisation",
  "workspace.inbox": "Boîte de réception",
  "workspace.newThread": "Nouveau fil",
  "workspace.emptyTitle": "Aucun fil pour l'instant",
  "workspace.emptyDetail": "Démarrez un fil depuis le composeur.",
  "workspace.searchPlaceholder": "Rechercher des fils…",
  "workspace.recentSearches": "Recherches récentes",
  "workspace.clearSearchHistory": "Effacer l'historique",
  "diff.addToDraft": "Ajouter au brouillon",
  "workspace.queue.active": "Actifs",
  "workspace.queue.pinned": "Épinglés",
  "workspace.queue.settled": "Cloturés",
  "workspace.queue.snoozed": "En pause",
  "workspace.queue.archived": "Archivés",
  "thread.composerPlaceholder": "Demandez à Rom…",
  "thread.send": "Envoyer",
  "thread.model": "Modèle",
  "thread.effort": "Effort",
  "thread.mode": "Mode",
  "thread.diffs": "Différences",
  "thread.terminal": "Terminal",
  "thread.preview": "Aperçu",
  "thread.permissions.title": "Permission demandée",
  "thread.permissions.approve": "Approuver",
  "thread.permissions.reject": "Refuser",
  "settings.title": "Réglages",
  "settings.providers": "Fournisseurs",
  "settings.privacy": "Confidentialité",
  "settings.storage": "Stockage et diagnostics",
  "welcome.title": "Bienvenue dans Rom",
  "welcome.pairLocal": "Utiliser l'environnement local",
  "welcome.pairRemote": "Se connecter au réseau",
  "common.cancel": "Annuler",
  "common.retry": "Réessayer",
  "palette.placeholder": "Tapez une commande…",
  "connection.connected": "Connecté",
  "connection.connecting": "Connexion…",
  "connection.reconnecting": "Reconnexion…",
  "connection.disconnected": "Hors ligne",
  "connection.failed": "Échec de connexion",
});

const de: Catalog = Object.freeze({
  "settings.language": "Sprache",
  "theme.choice": "Farbschema",
  "app.tagline": "Privacy-first Steuerzentrale für Coding-Agenten.",
  "nav.workspace": "Arbeitsbereich",
  "nav.settings": "Einstellungen",
  "nav.welcome": "Willkommen",
  "nav.pullRequests": "Pull Requests",
  "nav.issues": "Issues",
  "nav.usage": "Nutzung",
  "workspace.inbox": "Eingang",
  "workspace.newThread": "Neuer Thread",
  "workspace.emptyTitle": "Noch keine Threads",
  "workspace.emptyDetail": "Starte einen Thread im Editor.",
  "workspace.searchPlaceholder": "Threads durchsuchen…",
  "workspace.recentSearches": "Letzte Suchen",
  "workspace.clearSearchHistory": "Suchverlauf löschen",
  "diff.addToDraft": "Zum Entwurf hinzufügen",
  "workspace.queue.active": "Aktiv",
  "workspace.queue.pinned": "Angeheftet",
  "workspace.queue.settled": "Abgeschlossen",
  "workspace.queue.snoozed": "Pausiert",
  "workspace.queue.archived": "Archiviert",
  "thread.composerPlaceholder": "Frag Rom…",
  "thread.send": "Senden",
  "thread.model": "Modell",
  "thread.effort": "Aufwand",
  "thread.mode": "Modus",
  "thread.diffs": "Unterschiede",
  "thread.terminal": "Terminal",
  "thread.preview": "Vorschau",
  "thread.permissions.title": "Berechtigung angefragt",
  "thread.permissions.approve": "Genehmigen",
  "thread.permissions.reject": "Ablehnen",
  "settings.title": "Einstellungen",
  "settings.providers": "Anbieter",
  "settings.privacy": "Datenschutz",
  "settings.storage": "Speicher & Diagnose",
  "welcome.title": "Willkommen bei Rom",
  "welcome.pairLocal": "Lokale Umgebung nutzen",
  "welcome.pairRemote": "Über Netzwerk verbinden",
  "common.cancel": "Abbrechen",
  "common.retry": "Erneut versuchen",
  "palette.placeholder": "Befehl eingeben…",
  "connection.connected": "Verbunden",
  "connection.connecting": "Verbinden…",
  "connection.reconnecting": "Wiederherstellen…",
  "connection.disconnected": "Offline",
  "connection.failed": "Verbindung fehlgeschlagen",
});

const ja: Catalog = Object.freeze({
  "settings.language": "言語",
  "theme.choice": "テーマ",
  "app.tagline": "プライバシー第一のコーディングエージェント制御プレーン。",
  "nav.workspace": "ワークスペース",
  "nav.settings": "設定",
  "nav.welcome": "ようこそ",
  "nav.pullRequests": "プルリクエスト",
  "nav.issues": "イシュー",
  "nav.usage": "使用状況",
  "workspace.inbox": "受信箱",
  "workspace.newThread": "新しいスレッド",
  "workspace.emptyTitle": "スレッドはまだありません",
  "workspace.emptyDetail": "コンポーザーからスレッドを開始してください。",
  "workspace.searchPlaceholder": "スレッドを検索…",
  "workspace.recentSearches": "最近の検索",
  "workspace.clearSearchHistory": "検索履歴をクリア",
  "diff.addToDraft": "下書きに追加",
  "workspace.queue.active": "アクティブ",
  "workspace.queue.pinned": "ピン留め",
  "workspace.queue.settled": "終了",
  "workspace.queue.snoozed": "スヌーズ",
  "workspace.queue.archived": "アーカイブ",
  "thread.composerPlaceholder": "Rom に質問…",
  "thread.send": "送信",
  "thread.model": "モデル",
  "thread.effort": "努力",
  "thread.mode": "モード",
  "thread.diffs": "差分",
  "thread.terminal": "ターミナル",
  "thread.preview": "プレビュー",
  "thread.permissions.title": "権限のリクエスト",
  "thread.permissions.approve": "承認",
  "thread.permissions.reject": "拒否",
  "settings.title": "設定",
  "settings.providers": "プロバイダー",
  "settings.privacy": "プライバシー",
  "settings.storage": "ストレージと診断",
  "welcome.title": "Rom へようこそ",
  "welcome.pairLocal": "ローカル環境を使う",
  "welcome.pairRemote": "ネットワークで接続",
  "common.cancel": "キャンセル",
  "common.retry": "再試行",
  "palette.placeholder": "コマンドを入力…",
  "connection.connected": "接続済み",
  "connection.connecting": "接続中…",
  "connection.reconnecting": "再接続中…",
  "connection.disconnected": "オフライン",
  "connection.failed": "接続に失敗",
});

const zh: Catalog = Object.freeze({
  "settings.language": "语言",
  "theme.choice": "主题",
  "app.tagline": "隐私优先的编码代理控制台。",
  "nav.workspace": "工作区",
  "nav.settings": "设置",
  "nav.welcome": "欢迎",
  "nav.pullRequests": "PR",
  "nav.issues": "问题",
  "nav.usage": "用量",
  "workspace.inbox": "收件箱",
  "workspace.newThread": "新会话",
  "workspace.emptyTitle": "暂无会话",
  "workspace.emptyDetail": "在输入框中开始一个会话。",
  "workspace.searchPlaceholder": "搜索会话…",
  "workspace.recentSearches": "最近搜索",
  "workspace.clearSearchHistory": "清除搜索记录",
  "diff.addToDraft": "添加到草稿",
  "workspace.queue.active": "进行中",
  "workspace.queue.pinned": "已置顶",
  "workspace.queue.settled": "已结束",
  "workspace.queue.snoozed": "已延后",
  "workspace.queue.archived": "已归档",
  "thread.composerPlaceholder": "向 Rom 提问…",
  "thread.send": "发送",
  "thread.model": "模型",
  "thread.effort": "力度",
  "thread.mode": "模式",
  "thread.diffs": "差异",
  "thread.terminal": "终端",
  "thread.preview": "预览",
  "thread.permissions.title": "请求权限",
  "thread.permissions.approve": "批准",
  "thread.permissions.reject": "拒绝",
  "settings.title": "设置",
  "settings.providers": "提供商",
  "settings.privacy": "隐私",
  "settings.storage": "存储与诊断",
  "welcome.title": "欢迎使用 Rom",
  "welcome.pairLocal": "使用本地环境",
  "welcome.pairRemote": "通过网络连接",
  "common.cancel": "取消",
  "common.retry": "重试",
  "palette.placeholder": "输入命令…",
  "connection.connected": "已连接",
  "connection.connecting": "连接中…",
  "connection.reconnecting": "重新连接…",
  "connection.disconnected": "离线",
  "connection.failed": "连接失败",
});

export const CATALOGS: Readonly<Record<RomulusLocale, Catalog>> = Object.freeze({
  en,
  es,
  fr,
  de,
  ja,
  zh,
});

export function isRomulusLocale(value: string): value is RomulusLocale {
  return (ROMULUS_LOCALES as ReadonlyArray<string>).includes(value);
}

export function readStoredLocale(storage: { getItem(key: string): string | null }): RomulusLocale {
  const stored = storage.getItem(LOCALE_STORAGE_KEY);
  return stored !== null && isRomulusLocale(stored) ? stored : DEFAULT_LOCALE;
}

export interface I18nValue {
  readonly locale: RomulusLocale;
  setLocale: (locale: RomulusLocale) => void;
  /** The catalog string for `key`, falling back to English, then the key. */
  t: (key: string, params?: Readonly<Record<string, string | number>>) => string;
}

/**
 * Resolves one key for a locale: the locale's catalog, then English, then the
 * key itself.
 */
export function translate(
  locale: RomulusLocale,
  key: string,
  params?: Readonly<Record<string, string | number>>,
): string {
  const template = CATALOGS[locale][key] ?? en[key] ?? key;
  return params === undefined ? template : interpolate(template, params);
}

/** Replaces `{name}` placeholders; names the caller omits stay verbatim. */
export function interpolate(
  template: string,
  params: Readonly<Record<string, string | number>>,
): string {
  return template.replace(/\{(\w+)\}/g, (match, name: string) =>
    Object.prototype.hasOwnProperty.call(params, name) ? String(params[name]) : match,
  );
}

const I18nContext = createContext<I18nValue | null>(null);

export interface I18nProviderProps {
  readonly children: ReactNode;
  /** Overrides; tests pass a storage stub or a fixed locale. */
  readonly initialLocale?: RomulusLocale;
  readonly storage?: Pick<Storage, "getItem" | "setItem">;
}

function defaultStorage(): Pick<Storage, "getItem" | "setItem"> | null {
  return typeof localStorage === "undefined" ? null : localStorage;
}

export function I18nProvider({ children, initialLocale, storage }: I18nProviderProps) {
  const store = storage ?? defaultStorage();
  const [locale, setLocaleState] = useState<RomulusLocale>(
    () => initialLocale ?? (store ? readStoredLocale(store) : DEFAULT_LOCALE),
  );

  const setLocale = useCallback(
    (next: RomulusLocale) => {
      setLocaleState(next);
      store?.setItem(LOCALE_STORAGE_KEY, next);
    },
    [store],
  );

  const value = useMemo<I18nValue>(
    () => ({
      locale,
      setLocale,
      t: (key, params) => translate(locale, key, params),
    }),
    [locale, setLocale],
  );

  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

/** The workspace translation surface; safe to call without a provider (English). */
export function useI18n(): I18nValue {
  return useContext(I18nContext) ?? FALLBACK_I18N;
}

const FALLBACK_I18N: I18nValue = {
  locale: DEFAULT_LOCALE,
  setLocale: () => undefined,
  t: (key, params) => translate(DEFAULT_LOCALE, key, params),
};

/** The display name the brand always uses, in every locale. */
export function brandName(): string {
  return "Rom";
}
