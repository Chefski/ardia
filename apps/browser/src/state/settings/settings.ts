import {
  allEngines, controllingExtensionEngine, customEnginesFrom, appUrlRoute, engineById, extensionEngineId, fixupUrl, makeCustomEngine, resolveInput,
  validateEngine, validSearchTemplate, isProviderEntryList, type CustomSearchEngine, type EngineInput, type ExtensionSearchEngine, type SearchEngine, type ProviderEntry,
} from "@ardia/core";
import type { StateCreator } from "zustand";
import { fromLegacyUrl } from "../../lib/legacy";
import type { BrowserState } from "../browser/store";
import { DEFAULT_SIDEBAR_WIDTH, PAGE_FRAME, validPageFrame } from "../../lib/windowLayout";
import { SIDEBAR_TEXT_SIZES } from "../../lib/themeLook";
import { TAB_CORNERS, validTabCorners } from "../../lib/tabCorners";
import { INTERFACE_SCALE, INTERFACE_SCALE_STEPS, validInterfaceScale } from "../../lib/interfaceScale";
import { DEFAULT_PAGE_ZOOM_STEPS, validDefaultPageZoom } from "../../lib/pageZoom";
import { isFields, isString, isStringList } from "../../lib/decode";
import type { SavedObject } from "../../lib/savedDocument";
import type { JsonSchema } from "../../lib/jsonSchema";
import { PROVIDERS_SCHEMA } from "../omnibox/providerSchema";
import { COMMAND_BAR_START_SCHEMA, isCommandBarStart, type CommandBarStart } from "../omnibox/commandBarStart";
import { PRESS_MOTIONS } from "../../lib/pressMotion";
import { READER_FONTS, READER_SIZE_NAMES } from "../reader/tokens";
import { noteSettingChoices } from "../telemetry/settingChoices";
import { checkedSettingsPatch, settledPatch } from "./settingsPatch";

export const DEFAULT_PROFILE_ID = "default";

export type SettingSpec<T> = { default: T; valid: (value: unknown) => boolean; synced: boolean; schema: JsonSchema; values?: readonly T[] };

const SYNCED = true;
const isPlain = (v: unknown): v is Record<string, unknown> => isFields(v) && [Object.prototype, null].includes(Object.getPrototypeOf(v));
const isRecordOf = (v: unknown, item: (x: unknown) => boolean) => isPlain(v) && Object.values(v).every(item);
const isWidth = (v: unknown) => typeof v === "number" && Number.isFinite(v) && v > 0;
const hasStrings = (v: unknown, keys: readonly string[]) => isFields(v) && keys.every((k) => isString(v[k]));

const STRING_LIST: JsonSchema = { type: "array", items: { type: "string" } };
const WIDTH: JsonSchema = { type: "number", exclusiveMinimum: 0 };
const engineRecords = (keys: string[]): JsonSchema => ({
  type: "array",
  items: { type: "object", properties: Object.fromEntries(keys.map((k) => [k, { type: "string" }])), required: keys },
});
const recordOf = (item: JsonSchema): JsonSchema => ({ type: "object", additionalProperties: item });

const flag = (d: boolean, synced = false): SettingSpec<boolean> => ({ default: d, valid: (v) => typeof v === "boolean", synced, schema: { type: "boolean" } });
const text = (d: string, synced = false): SettingSpec<string> => ({ default: d, valid: isString, synced, schema: { type: "string" } });
const width = (d: number): SettingSpec<number> => ({ default: d, valid: isWidth, synced: false, schema: WIDTH });
const fraction = (d: number, synced = false): SettingSpec<number> => ({ default: d, valid: (v) => typeof v === "number" && v >= 0 && v <= 1, synced, schema: { type: "number", minimum: 0, maximum: 1 } });
const oneOf = <const V extends readonly string[]>(values: V, d: V[number], synced = false): SettingSpec<V[number]> & { values: V } => ({
  default: d, values, valid: (v) => values.includes(v as string), synced, schema: { type: "string", enum: values },
});
const shaped = <T,>(d: T, valid: (v: unknown) => boolean, schema: JsonSchema, synced = false): SettingSpec<T> => ({ default: d, valid, synced, schema });

export const SETTING_SPECS = {
  warnBeforeQuitting: flag(false, SYNCED),
  warnBeforeClosingWindow: flag(true, SYNCED),
  restoreSession: flag(true),
  separateDownloadFolders: flag(false),
  searchEngine: text("google", SYNCED),
  customSearchUrl: text("", SYNCED),
  customSearchEngines: shaped<CustomSearchEngine[]>([], (v) => Array.isArray(v) && v.every((e) => hasStrings(e, ["id", "name", "keyword", "url"])), engineRecords(["id", "name", "keyword", "url"]), SYNCED),
  extensionSearchEngines: shaped<ExtensionSearchEngine[]>(
    [],
    (v) => Array.isArray(v) && v.every((e) => hasStrings(e, ["profile", "extensionId", "extensionName", "name", "keyword", "url"]) && (e.suggestUrl === undefined || isString(e.suggestUrl)) && typeof e.isDefault === "boolean"),
    { type: "array", items: { type: "object", properties: { ...Object.fromEntries(["profile", "extensionId", "extensionName", "name", "keyword", "url", "suggestUrl"].map((k) => [k, { type: "string" }])), isDefault: { type: "boolean" } }, required: ["profile", "extensionId", "extensionName", "name", "keyword", "url", "isDefault"] } },
  ),
  searchSuggestions: flag(true, SYNCED),
  commandBarHistory: flag(true, SYNCED),
  showSelectionSearch: flag(true, SYNCED),
  tabLayout: oneOf(["sidebar", "top"], "sidebar", SYNCED),
  sidebarSide: oneOf(["left", "right"], "left", SYNCED),
  autoHideTabs: flag(false, SYNCED),
  hideToolbarWhileScrolling: flag(false, SYNCED),
  newTabPosition: oneOf(["top", "bottom", "nextToCurrent"], "bottom", SYNCED),
  newTabButtonPosition: oneOf(["top", "bottom"], "bottom", SYNCED),
  tabStripMode: oneOf(["classic", "simple", "genius"], "simple", SYNCED),
  showTabMenuButton: flag(true, SYNCED),
  appLinksFirst: flag(false, SYNCED),
  newTabOpens: oneOf(["page", "commandBar"], "page", SYNCED),
  newTabUrl: text("", SYNCED),
  warnBeforeClosingLastTab: flag(true, SYNCED),
  afterClosingTab: oneOf(["previouslyActive", "tabAbove", "tabBelow"], "previouslyActive", SYNCED),
  tabSwitcherOrder: oneOf(["recent", "inOrder"], "recent", SYNCED), tabSwitcherView: oneOf(["thumbnails", "compactList", "none"], "thumbnails", SYNCED),
  keepTopAppsRunning: flag(false, SYNCED), pinnedTabsReopenAtPinnedUrl: flag(true, SYNCED),
  tabReorderHaptics: flag(true, SYNCED),
  swipeBetweenTabs: flag(true, SYNCED),
  undoReopensClosedTab: flag(false, SYNCED),
  warnBeforeMovingTabsToProfile: flag(true, SYNCED),
  shareTabsAcrossWindows: flag(false),
  extendWebsiteColor: flag(true, SYNCED),
  cmdClickCreatesTabGroup: flag(false, SYNCED),
  optShiftClickOpensInGroup: flag(true, SYNCED),
  peekModifier: oneOf(["alt", "shift", "off"], "shift", SYNCED),
  peekLinksToOtherSites: flag(true, SYNCED),
  newTabLinksOpenIn: oneOf(["tab", "peek", "littleArdia"], "peek", SYNCED),
  popupsOpenAsTabs: flag(false, SYNCED),
  peekButtons: oneOf(["top", "left", "right"], "top", SYNCED),
  splitLinkModifier: oneOf(["altShift", "alt"], "altShift", SYNCED),
  autoGroupMeetingTabs: flag(true, SYNCED),
  cleanUpInactiveTabsAfterMinutes: shaped<number | null>(null, (v) => v === null || isWidth(v), { type: ["number", "null"], exclusiveMinimum: 0 }, SYNCED),
  suggestCleanUp: flag(true, SYNCED),
  mutedSites: shaped<string[]>([], isStringList, STRING_LIST, SYNCED),
  showUnreadCounts: flag(false, SYNCED),
  showTopAppBadges: flag(false, SYNCED),
  showTabHoverMenu: flag(true, SYNCED),
  showFullUrlInTabHoverMenu: flag(false, SYNCED),
  closedTopAppTiles: flag(true, SYNCED), topAppFolders: flag(true, SYNCED),
  unreadHiddenSites: shaped<string[]>([], isStringList, STRING_LIST, SYNCED),
  neverTranslateSites: shaped<Record<string, string[]>>({}, (v) => isRecordOf(v, isStringList), recordOf(STRING_LIST)),
  developerModeSites: shaped<Record<string, boolean>>({}, (v) => isRecordOf(v, (on) => typeof on === "boolean"), recordOf({ type: "boolean" }), SYNCED),
  autoPictureInPicture: flag(true, SYNCED),
  playingNowAcrossProfiles: flag(false, SYNCED),
  sidebarMediaControls: flag(true, SYNCED),
  commandScrollZoom: flag(true, SYNCED), defaultPageZoom: shaped<number>(1, validDefaultPageZoom, { type: "number", enum: DEFAULT_PAGE_ZOOM_STEPS }),
  blockAutoplayEverywhere: flag(false, SYNCED),
  blockNotificationRequests: flag(false, SYNCED),
  videoUpscaling: flag(true, SYNCED),
  sidebarWidth: width(DEFAULT_SIDEBAR_WIDTH),
  showSidebarButton: flag(true, SYNCED),
  showClearButton: flag(true, SYNCED),
  tidyTabs: flag(false, SYNCED),
  balancedTopApps: flag(false, SYNCED),
  selectedTabGlow: oneOf(["full", "soft", "off"], "full", SYNCED),
  interfaceScale: shaped<number>(INTERFACE_SCALE.default, validInterfaceScale, { type: "number", enum: INTERFACE_SCALE_STEPS }),
  sidebarTextSize: oneOf(SIDEBAR_TEXT_SIZES, "default"),
  sidebarTextContrast: oneOf(["auto", "standard", "high"], "auto", SYNCED),
  selectedTopApp: oneOf(["ring", "fill", "outline"], "ring", SYNCED),
  elementOutlines: flag(true, SYNCED),
  interfaceStyle: oneOf(["glass", "classic"], "glass", SYNCED),
  windowButtons: oneOf(["native", "trafficLights", "hidden"], "native"),
  glassTintWithTheme: flag(false, SYNCED),
  glassTintAmount: fraction(0.8, SYNCED),
  fadeUnloadedTabs: flag(false, SYNCED),
  strikeSleepingTabs: flag(false, SYNCED),
  warnBeforeClosingTabGroup: flag(true, SYNCED),
  batterySaverWhen: oneOf(["lowBattery", "unplugged", "never"], "lowBattery"),
  unloadProfilesAfter: oneOf(["never", "5m", "15m", "1h", "2h"], "never"),
  memorySaver: flag(true),
  busyTabWarnings: flag(true),
  memorySaverMode: oneOf(["moderate", "balanced", "maximum"], "balanced"), sleepUnusedTabsAfter: oneOf(["never", "1h", "4h", "12h", "24h"], "never"),
  loadProfilesWhenOpened: flag(true),
  keepActiveSites: shaped<string[]>([], isStringList, STRING_LIST, SYNCED),
  extensionSidePanelWidth: width(360),
  showFullUrl: flag(false, SYNCED),
  allowJavaScriptFromAppleEvents: flag(false),
  cliControl: flag(false),
  showCliPill: flag(true, SYNCED), compactCliPill: flag(false, SYNCED),
  showBookmarks: flag(true, SYNCED),
  bookmarksBar: oneOf(["always", "newTab", "never"], "never", SYNCED),
  bookmarksImportDismissed: flag(false),
  appearance: oneOf(["auto", "light", "dark"], "auto", SYNCED),
  pageScrollBars: oneOf(["system", "thin"], "system", SYNCED),
  addressBar: oneOf(["toolbar", "sidebar"], "toolbar", SYNCED),
  compactToolbar: flag(false, SYNCED),
  addressBarButtons: oneOf(["hover", "always"], "hover", SYNCED),
  pageFrame: shaped<number>(PAGE_FRAME.default, validPageFrame, { type: "integer", minimum: PAGE_FRAME.min, maximum: PAGE_FRAME.max }, SYNCED),
  borderlessMode: flag(false, SYNCED),
  tabCornerRadius: shaped<number | null>(null, validTabCorners, { type: ["integer", "null"], minimum: TAB_CORNERS.min, maximum: TAB_CORNERS.max }, SYNCED),
  minimalismMode: flag(false, SYNCED),
  minimalismPinnedIcons: oneOf(["letters", "logos"], "letters", SYNCED),
  pageFrameZeroInFullScreen: flag(false, SYNCED),
  pageFrameZeroWhenTabsHidden: flag(false, SYNCED),
  commandBarPlacement: oneOf(["field", "centred", "centredOnClick"], "field", SYNCED),
  commandBarStart: shaped<CommandBarStart>({}, isCommandBarStart, COMMAND_BAR_START_SCHEMA),
  pressMotion: oneOf(PRESS_MOTIONS, "still"),
  folderStyle: oneOf(["profile", "neutral"], "profile"),
  liveFolderIcon: oneOf(["folder", "service"], "folder"),
  spacesFollowAppearance: flag(true),
  adaptTextToColor: flag(true, SYNCED),
  defaultProfileId: text(DEFAULT_PROFILE_ID),
  showProfileDots: flag(true, SYNCED), mouseButtonsSwitchProfiles: flag(true, SYNCED),
  shortcuts: shaped<Record<string, string[]>>({}, (v) => isRecordOf(v, isStringList), recordOf(STRING_LIST), SYNCED),
  mouseShortcuts: shaped<Record<string, string[]>>({}, (v) => isRecordOf(v, isStringList), recordOf(STRING_LIST), SYNCED), mouseGestures: flag(false, SYNCED),
  openLinksInLittleArdia: flag(true),
  littleArdiaOpensNewTabLinks: flag(true, SYNCED),
  littleArdiaShortcutFromAnyApp: flag(false),
  littleArdiaSize: shaped<[number, number]>([900, 640], (v) => Array.isArray(v) && v.length === 2 && isWidth(v[0]) && isWidth(v[1]), { type: "array", prefixItems: [WIDTH, WIDTH], minItems: 2, maxItems: 2 }),
  engineMode: oneOf(["automatic", "chromium", "webkit"], "automatic"),
  pageEngine: oneOf(["chromium", "webkit"], "chromium"),
  websiteEngines: shaped<Record<string, "chromium" | "webkit">>({}, (v) => isRecordOf(v, (e) => e === "chromium" || e === "webkit"), recordOf({ type: "string", enum: ["chromium", "webkit"] })),
  protectedVideoInWebKit: flag(true),
  offerWebKitForProtectedVideo: flag(true),
  engineSwitchKeepsPage: flag(true),
  engineSwitchAsksAboutUnsavedWork: flag(true),
  engineSwitchCarriesSiteData: flag(true),
  webKitFraudWarnings: flag(false),
  launchActions: shaped<string[]>([], (v) => isStringList(v) && v.length <= 20, { type: "array", items: { type: "string" }, maxItems: 20 }),
  omniboxProviders: shaped<ProviderEntry[]>([], isProviderEntryList, PROVIDERS_SCHEMA),
  readerTextSize: oneOf(READER_SIZE_NAMES, "medium", SYNCED),
  readerFont: oneOf(READER_FONTS, "serif", SYNCED),
};

type Specs = typeof SETTING_SPECS;
export type SettingKey = keyof Specs;
export const SETTING_KEYS = Object.keys(SETTING_SPECS) as SettingKey[];

export type Settings = { -readonly [K in SettingKey]: Specs[K]["default"] };
export type SettingsMeta = { chosen: string[]; inferred: string[]; chosenAt?: Record<string, number> };
const NO_SETTINGS_META: SettingsMeta = { chosen: [], inferred: [] };

export type BatterySaverWhen = Settings["batterySaverWhen"];
export type PeekModifier = Settings["peekModifier"];
export type PeekButtons = Settings["peekButtons"];
export type SplitLinkModifier = Settings["splitLinkModifier"];

export const splitLinkModifierOf = (settings: Pick<Settings, "peekModifier" | "splitLinkModifier">): SplitLinkModifier =>
  settings.splitLinkModifier === "alt" && settings.peekModifier === "alt" ? "altShift" : settings.splitLinkModifier;

function withLinkKeysApart(settings: Settings, patch: Partial<Settings>): Partial<Settings> {
  if ((patch.peekModifier ?? settings.peekModifier) !== "alt" || (patch.splitLinkModifier ?? settings.splitLinkModifier) !== "alt") return patch;
  return "splitLinkModifier" in patch && !("peekModifier" in patch) ? { ...patch, peekModifier: "shift" } : { ...patch, splitLinkModifier: "altShift" };
}

export const newTabOpensOf = (settings: Pick<Settings, "newTabOpens" | "minimalismMode">): Settings["newTabOpens"] => (settings.minimalismMode ? "commandBar" : settings.newTabOpens);

export const DEFAULT_SETTINGS = Object.fromEntries(SETTING_KEYS.map((key) => [key, SETTING_SPECS[key].default])) as Settings;

export function parseSettings(raw: unknown): Settings {
  const saved = isFields(raw) ? raw : {};
  const value = (key: SettingKey) => (SETTING_SPECS[key].valid(saved[key]) ? saved[key] : SETTING_SPECS[key].default);
  const settings = Object.fromEntries(SETTING_KEYS.map((key) => [key, value(key)])) as Settings;
  settings.customSearchEngines = customEnginesFrom(settings.customSearchEngines);
  if (saved.hideBookmarksBarImport === true) settings.bookmarksImportDismissed = true;
  return { ...settings, ...withLinkKeysApart(settings, {}) };
}

export function parseSettingsMeta(raw: unknown): SettingsMeta {
  const meta = isFields(raw) ? raw : {};
  const chosenAt = isFields(meta.chosenAt) ? Object.fromEntries(Object.entries(meta.chosenAt).filter((entry): entry is [string, number] => typeof entry[1] === "number" && Number.isFinite(entry[1]))) : {};
  return { chosen: isStringList(meta.chosen) ? meta.chosen : [], inferred: isStringList(meta.inferred) ? meta.inferred : [], ...(Object.keys(chosenAt).length ? { chosenAt } : {}) };
}

export const validSettingValue = (key: SettingKey, value: unknown) => SETTING_SPECS[key].valid(value);

const engineCache = new WeakMap<CustomSearchEngine[], { legacyUrl: string; extension: ExtensionSearchEngine[]; engines: SearchEngine[] }>();

export function searchEngines(settings: Settings): SearchEngine[] {
  const custom = settings.customSearchEngines;
  const extension = settings.extensionSearchEngines;
  const cached = engineCache.get(custom);
  if (cached && cached.legacyUrl === settings.customSearchUrl && cached.extension === extension) return cached.engines;
  const engines = allEngines(custom, extension);
  if (validSearchTemplate(settings.customSearchUrl)) {
    const at = engines.findIndex((e) => e.extension);
    engines.splice(at < 0 ? engines.length : at, 0, { id: "custom", name: "Custom", keyword: "custom", url: settings.customSearchUrl, custom: true });
  }
  engineCache.set(custom, { legacyUrl: settings.customSearchUrl, extension, engines });
  return engines;
}

export function controllingSearchExtension(settings: Settings): ExtensionSearchEngine | undefined {
  return controllingExtensionEngine(settings.extensionSearchEngines);
}

export function defaultSearchEngine(settings: Settings): SearchEngine {
  const controlling = controllingSearchExtension(settings);
  return engineById(searchEngines(settings), controlling ? extensionEngineId(controlling.extensionId) : settings.searchEngine);
}

export function searchUrlPrefix(settings: Settings): string {
  return defaultSearchEngine(settings).url;
}

export const resolveTyped = (settings: Settings, input: string): string => {
  const typed = fromLegacyUrl(input.trim());
  return /^(?:view-source:)?chrome:\/\/settings(?:[/?#]|$)/i.test(typed) ? typed : resolveInput(typed, searchUrlPrefix(settings));
};

export function customNewTabUrl(settings: Pick<Settings, "newTabOpens" | "minimalismMode" | "newTabUrl">): string | undefined {
  if (newTabOpensOf(settings) !== "page") return undefined;
  const url = fixupUrl(fromLegacyUrl(settings.newTabUrl.trim()));
  return url && opensAsNewTab(url) ? url : undefined;
}

const opensAsNewTab = (url: string) => /^https?:\/\/[^/?#]/i.test(url) || url === "about:blank" || /^chrome-extension:\/\/[a-p]{32}(?:[/?#]|$)/.test(url) || appUrlRoute(url)?.kind === "page";

function validateCustomEngine(settings: Settings, input: EngineInput, ignoreId?: string): string | null {
  return validateEngine(input, searchEngines(settings), ignoreId);
}

export function writableSettingsPatch(raw: Partial<Settings>): { patch: Partial<Settings>; rejected: string[] } {
  const { patch, rejected } = checkedSettingsPatch(raw, SETTING_SPECS);
  return { patch: "customSearchEngines" in patch ? { ...patch, customSearchEngines: customEnginesFrom(patch.customSearchEngines) } : patch, rejected };
}

export const settingsWith = (settings: Settings, patch: Partial<Settings>): Settings => ({ ...settings, ...writableSettingsPatch(patch).patch });

export function choose(s: Pick<BrowserState, "settings" | "settingsMeta">, patch: Partial<Settings>, { inferring = false } = {}): Pick<BrowserState, "settings" | "settingsMeta"> {
  const { chosen, inferred } = s.settingsMeta;
  patch = settledPatch(s.settings, patch, SETTING_SPECS);
  noteSettingChoices(s.settings, patch, inferring);
  const next = { ...s.settings, ...patch };
  const added = Object.keys(patch).filter((k) => !chosen.includes(k));
  const left = inferring ? [...new Set([...inferred, ...Object.keys(patch)])] : inferred.filter((k) => !(k in patch));
  const chosenAt = inferring ? s.settingsMeta.chosenAt : { ...s.settingsMeta.chosenAt, ...Object.fromEntries(Object.keys(patch).map((key) => [key, Date.now()])) };
  const settingsMeta = { chosen: added.length ? [...chosen, ...added] : chosen, inferred: left, ...(chosenAt ? { chosenAt } : {}) };
  return { settings: next, settingsMeta };
}

export function sessionWithSettingsMeta(doc: SavedObject): SavedObject {
  if (!isFields(doc.settings) || (isFields(doc.settingsMeta) && !("chosen" in doc.settings) && !("inferred" in doc.settings))) return doc;
  const raw = withNewTabButtonPosition(withoutBatterySaver(doc.settings as Partial<Settings & SettingsMeta> & { batterySaver?: unknown }))!;
  const legacy = !raw.chosen ? Object.keys(raw) : null;
  const { chosen, inferred, ...settings } = raw;
  return { ...doc, settings, settingsMeta: { chosen: legacy ?? (isStringList(chosen) ? chosen : []), inferred: legacy ?? (isStringList(inferred) ? inferred : []) } };
}

function withNewTabButtonPosition(saved: Partial<Settings & SettingsMeta> | undefined): Partial<Settings & SettingsMeta> | undefined {
  if (!saved || saved.newTabButtonPosition !== undefined || saved.newTabPosition !== "top") return saved;
  const alongside = (keys: string[]) => (keys.includes("newTabPosition") ? [...new Set([...keys, "newTabButtonPosition"])] : keys);
  return {
    ...saved,
    newTabButtonPosition: "top",
    ...(saved.chosen ? { chosen: alongside(saved.chosen) } : {}),
    ...(saved.inferred ? { inferred: alongside(saved.inferred) } : {}),
  };
}

function withoutBatterySaver(saved: (Partial<Settings & SettingsMeta> & { batterySaver?: unknown }) | undefined): Partial<Settings & SettingsMeta> | undefined {
  if (!saved || !("batterySaver" in saved)) return saved;
  const { batterySaver, ...rest } = saved;
  const explicit = batterySaver === false || (batterySaver === true && !!rest.chosen?.includes("batterySaver") && !rest.inferred?.includes("batterySaver"));
  const without = (keys: string[]) => keys.filter((k) => k !== "batterySaver");
  return {
    ...rest,
    ...(rest.chosen ? { chosen: explicit ? [...new Set([...without(rest.chosen), "batterySaverWhen"])] : without(rest.chosen) } : {}),
    ...(rest.inferred ? { inferred: without(rest.inferred) } : {}),
    ...(explicit && rest.batterySaverWhen === undefined ? { batterySaverWhen: batterySaver ? "unplugged" : "never" } : {}),
  };
}

function withoutUntouchedSetting(doc: SavedObject, key: string, oldDefault: unknown): SavedObject {
  if (!isFields(doc.settings) || doc.settings[key] !== oldDefault) return doc;
  const { chosen, inferred } = parseSettingsMeta(doc.settingsMeta);
  if (chosen.includes(key) && !inferred.includes(key)) return doc;
  const { [key]: _untouched, ...settings } = doc.settings;
  const without = (keys: string[]) => keys.filter((k) => k !== key);
  return { ...doc, settings, settingsMeta: { chosen: without(chosen), inferred: without(inferred) } };
}

export const sessionWithNewTabLinksInLittleArdia = (doc: SavedObject) => withoutUntouchedSetting(doc, "littleArdiaOpensNewTabLinks", false);

export const sessionWithUnreadCountsOffByDefault = (doc: SavedObject) => withoutUntouchedSetting(doc, "showUnreadCounts", true);

function windowsFollowingAutoHideTabs(s: Pick<BrowserState, "settings" | "windows">, patch: Partial<Settings>): Pick<BrowserState, "windows"> | {} {
  if (patch.autoHideTabs === undefined || patch.autoHideTabs === s.settings.autoHideTabs) return {};
  return { windows: Object.fromEntries(Object.entries(s.windows).map(([id, { autoHideTabs: _, ...w }]) => [id, w])) };
}

export type SettingsSlice = {
  settings: Settings;
  settingsMeta: SettingsMeta;
  updateSettings(patch: Partial<Settings>, options?: { fromSync?: boolean; inferred?: boolean }): void;
  setSearchEngine(id: string): void;
  addCustomEngine(input: EngineInput): { id: string } | { error: string };
  updateCustomEngine(id: string, input: EngineInput): string | null;
  removeCustomEngine(id: string): void;
};

let engineCounter = 0;
const newEngineId = () => `engine-${Date.now().toString(36)}-${(++engineCounter).toString(36)}`;

export const createSettingsSlice: StateCreator<BrowserState, [], [], SettingsSlice> = (set, get) => ({
  settings: DEFAULT_SETTINGS,
  settingsMeta: NO_SETTINGS_META,
  updateSettings(raw, { fromSync = false, inferred = false } = {}) {
    const { patch } = writableSettingsPatch(raw);
    set((s) => {
      const windows = windowsFollowingAutoHideTabs(s, patch);
      if (fromSync) return { settings: { ...s.settings, ...settledPatch(s.settings, patch, SETTING_SPECS) }, ...windows };
      return { ...choose(s, withLinkKeysApart(s.settings, patch), { inferring: inferred }), ...windows };
    });
  },

  setSearchEngine(id) {
    if (searchEngines(get().settings).some((e) => e.id === id)) get().updateSettings({ searchEngine: id });
  },

  addCustomEngine(input) {
    const { settings } = get();
    const error = validateCustomEngine(settings, input);
    if (error) return { error };
    const engine = makeCustomEngine(input, newEngineId());
    get().updateSettings({ customSearchEngines: [...settings.customSearchEngines, engine] });
    return { id: engine.id };
  },

  updateCustomEngine(id, input) {
    const { settings } = get();
    if (!settings.customSearchEngines.some((e) => e.id === id)) return "This search engine no longer exists.";
    const error = validateCustomEngine(settings, input, id);
    if (error) return error;
    get().updateSettings({ customSearchEngines: settings.customSearchEngines.map((e) => (e.id === id ? makeCustomEngine(input, id) : e)) });
    return null;
  },

  removeCustomEngine(id) {
    const { settings } = get();
    get().updateSettings({
      customSearchEngines: settings.customSearchEngines.filter((e) => e.id !== id),
      ...(settings.searchEngine === id ? { searchEngine: DEFAULT_SETTINGS.searchEngine } : {}),
    });
  },
});
