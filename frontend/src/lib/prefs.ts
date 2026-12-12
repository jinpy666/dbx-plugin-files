// UI 偏好持久化（A-FILES ①/④c）：宿主 host.storage 保存布局偏好（排序/侧栏）。
// 只存非敏感 UI 状态；通道与降级见 shared/frontend/pluginStorage.ts——
// 工作台 iframe 是 opaque origin，localStorage 会直接抛 SecurityError，
// 统一经 prefsStore（宿主桥 → guarded localStorage → 内存）读写，调用点
// 语义不变；显式注入 storage 仅测试用。
// 历史版本存过 rightTab（预览已改弹窗）、dualPane（已改为会话内开关），
// sanitize 直接忽略这些未知字段。

import { createPluginKvStore, type KvBacking } from "../../../shared/frontend/pluginStorage";
import type { SortState } from "./sorting";
import { DEFAULT_SORT } from "./sorting";
import { sanitizeConflictPolicy, type ConflictPolicy } from "./conflictPolicy";

/** 侧栏 tab（tree=目录树，quick=快捷目录，fav=收藏夹）；默认 tree。 */
export type SideTab = "tree" | "quick" | "fav";

export interface UiPrefs {
  sort: SortState;
  leftSideTab: SideTab;
  rightSideTab: SideTab;
  leftSideCollapsed: boolean;
  rightSideCollapsed: boolean;
  /** 预览浮窗尺寸（对齐 rclone-dashboard 的 per-layout 记忆）；缺省走居中默认。 */
  previewWin?: PreviewWin;
  /** 设置弹窗上次停留的分类：重开时回到原地，减少重复点击。 */
  settingsCategory?: "downloads" | "openWith" | "transfer" | "mounts";
  /** 设置弹窗记忆尺寸（对齐预览浮窗的 per-layout 记忆）；缺省走默认大小。 */
  settingsWin?: PreviewWin;
  /** 审计面板的操作类型筛选（空 = 全部）。 */
  auditActionFilter?: string;
  /** 文件表列自定义（列宽 + 显隐），全局生效（双栏共用）；缺省走默认列。 */
  columns?: ColumnPrefs;
  /** 侧栏（目录树面板）宽度（px，双栏共用）；缺省走 DEFAULT_SIDEBAR_WIDTH。 */
  sidebarWidth?: number;
  /** 文件表视图（issue #109）：紧凑列表 / 大图标平铺；双栏共用。 */
  viewMode?: ViewMode;
  /** 平铺视图图标尺寸（px，32–96）；双栏共用。 */
  iconSize?: number;
}

/** 文件表视图：list=现有紧凑表格，grid=大图标平铺（issue #109）。 */
export type ViewMode = "list" | "grid";

export const DEFAULT_VIEW_MODE: ViewMode = "list";
/** 平铺图标尺寸上下限：小于 32 退回列表更实用，大于 96 双栏放不下。 */
export const ICON_SIZE_MIN = 32;
export const ICON_SIZE_MAX = 96;
export const DEFAULT_ICON_SIZE = 56;

/** 图标尺寸钳制：非法值回落默认，越界收敛到 [min, max]（四舍五入）。 */
export function clampIconSize(value: number): number {
  const size = Number.isFinite(value) ? Math.round(value) : DEFAULT_ICON_SIZE;
  return Math.min(Math.max(size, ICON_SIZE_MIN), ICON_SIZE_MAX);
}

/** 视图偏好（双栏共享）：独立读-改-写，避免与列/排序偏好互相覆盖。 */
export interface ViewPrefs {
  viewMode: ViewMode;
  iconSize: number;
}

type ViewPrefsListener = (prefs: ViewPrefs) => void;
const viewPrefsListeners = new Set<ViewPrefsListener>();

/** 订阅视图偏好变更（同文档多实例同步，如双栏两个 FileTable）；返回退订函数。 */
export function onViewPrefsChange(listener: ViewPrefsListener): () => void {
  viewPrefsListeners.add(listener);
  return () => {
    viewPrefsListeners.delete(listener);
  };
}

function sanitizeViewPrefs(raw: ViewPrefs): ViewPrefs {
  return {
    viewMode: raw.viewMode === "grid" ? "grid" : DEFAULT_VIEW_MODE,
    iconSize: clampIconSize(raw.iconSize),
  };
}

/**
 * 读-改-写更新视图偏好：基于 storage 内最新值合并后整体写回，不覆盖
 * 并发其他键；写入前按同一规则清洗，并广播给订阅者。
 */
export function updateViewPrefs(mutate: (current: ViewPrefs) => ViewPrefs, storage?: KvBacking): ViewPrefs {
  const latest = loadUiPrefs(storage);
  const next = sanitizeViewPrefs(
    mutate({
      viewMode: latest.viewMode ?? DEFAULT_VIEW_MODE,
      iconSize: latest.iconSize ?? DEFAULT_ICON_SIZE,
    }),
  );
  saveUiPrefs({ ...latest, viewMode: next.viewMode, iconSize: next.iconSize }, storage);
  for (const listener of [...viewPrefsListeners]) listener(next);
  return next;
}

// —— 文件表列自定义（对标 WinSCP/Finder）——————————————————————————————
// 列宽与显隐存在 dbx-files.ui 顶层 columns 键；写入一律走 updateColumnPrefs
// 的读-改-写（先读 storage 最新值再合并写回），避免整对象覆盖吃掉并发写入
// 的其他键（sort / sideTab 等）。字段非法时按默认值兜底。

export interface ColumnPrefs {
  nameWidth: number;
  sizeWidth: number;
  modifiedWidth: number;
  /** 隐藏列；"name" 永不可隐藏（sanitize 强制剔除），合法值仅 size/modified。 */
  hidden: string[];
}

/** 列宽下限：名称 120、大小 90、时间 110（"YYYY-MM-DD HH:mm" @11px 约 100px，
 *  90px 会换行溢出 28px 行高，浏览器实测后收紧到 110）。 */
export const COLUMN_MIN_WIDTH: Record<"name" | "size" | "modified", number> = {
  name: 120,
  size: 90,
  modified: 110,
};
export const COLUMN_MAX_WIDTH = 1200;

// —— 侧栏宽度自定义（issue #90）———————————————————————————————————————
// 侧栏行名 white-space: nowrap，超长目录名会把 flex: 0 0 148px 面板的自动
// 最小尺寸（min-width: auto = min-content）顶起，面板被撑到内容宽、同栏文件
// 表被挤没。宽度改为用户可拖 + 持久化；缺省仍 148。
export const DEFAULT_SIDEBAR_WIDTH = 148;
export const SIDEBAR_MIN_WIDTH = 120;
export const SIDEBAR_MAX_WIDTH = 480;

/** 侧栏宽度钳制：非法值回落默认，越界收敛到 [min, max]。 */
export function clampSidebarWidth(width: number): number {
  const value = Number.isFinite(width) ? Math.round(width) : DEFAULT_SIDEBAR_WIDTH;
  return Math.min(Math.max(value, SIDEBAR_MIN_WIDTH), SIDEBAR_MAX_WIDTH);
}

/** 默认列：大小/时间沿用旧版内联宽度；名称列取常见双栏视口下的可读宽度。 */
export const DEFAULT_COLUMN_PREFS: ColumnPrefs = {
  nameWidth: 240,
  sizeWidth: 90,
  modifiedWidth: 130,
  hidden: [],
};

/** 列宽钳制：非法值回落最小值，越界收敛到 [min, max]。 */
export function clampColumnWidth(width: number, key: "name" | "size" | "modified"): number {
  const value = Number.isFinite(width) ? Math.round(width) : COLUMN_MIN_WIDTH[key];
  return Math.min(Math.max(value, COLUMN_MIN_WIDTH[key]), COLUMN_MAX_WIDTH);
}

function sanitizeColumnWidth(raw: unknown, key: "name" | "size" | "modified", fallback: number): number {
  const value = typeof raw === "number" ? raw : Number(raw);
  return Number.isFinite(value) ? clampColumnWidth(value, key) : fallback;
}

export function sanitizeColumnPrefs(raw: unknown): ColumnPrefs {
  if (!raw || typeof raw !== "object") return { ...DEFAULT_COLUMN_PREFS };
  const value = raw as Record<string, unknown>;
  // 名称列是唯一的内容锚点列，显隐集合里不允许出现。
  const hidden = Array.isArray(value.hidden)
    ? [...new Set(value.hidden.filter((item): item is "size" | "modified" => item === "size" || item === "modified"))]
    : [];
  return {
    nameWidth: sanitizeColumnWidth(value.nameWidth, "name", DEFAULT_COLUMN_PREFS.nameWidth),
    sizeWidth: sanitizeColumnWidth(value.sizeWidth, "size", DEFAULT_COLUMN_PREFS.sizeWidth),
    modifiedWidth: sanitizeColumnWidth(value.modifiedWidth, "modified", DEFAULT_COLUMN_PREFS.modifiedWidth),
    hidden,
  };
}

type ColumnPrefsListener = (columns: ColumnPrefs) => void;
const columnPrefsListeners = new Set<ColumnPrefsListener>();

/** 订阅列偏好变更（同文档多实例同步，如双栏两个 FileTable）；返回退订函数。 */
export function onColumnPrefsChange(listener: ColumnPrefsListener): () => void {
  columnPrefsListeners.add(listener);
  return () => {
    columnPrefsListeners.delete(listener);
  };
}

/**
 * 读-改-写更新列偏好：基于 storage 内最新值合并后整体写回，
 * 不覆盖并发其他键；写入前按同一规则清洗，并广播给订阅者。
 */
export function updateColumnPrefs(mutate: (current: ColumnPrefs) => ColumnPrefs, storage?: KvBacking): ColumnPrefs {
  const latest = loadUiPrefs(storage);
  const next = sanitizeColumnPrefs(mutate(latest.columns ?? { ...DEFAULT_COLUMN_PREFS }));
  saveUiPrefs({ ...latest, columns: next }, storage);
  for (const listener of [...columnPrefsListeners]) listener(next);
  return next;
}

export interface PreviewWin {
  width: number;
  height: number;
}

/** 预览浮窗拖拽缩放的上下限：避免缩到不可读或超出宿主视口。 */
export const PREVIEW_MIN = { width: 360, height: 240 };
export const PREVIEW_MAX = { width: 4096, height: 4096 };

function sanitizePreviewWin(raw: unknown): PreviewWin | undefined {
  if (!raw || typeof raw !== "object") return undefined;
  const value = raw as Record<string, unknown>;
  const width = Number(value.width);
  const height = Number(value.height);
  if (!Number.isFinite(width) || !Number.isFinite(height)) return undefined;
  if (width < PREVIEW_MIN.width || height < PREVIEW_MIN.height) return undefined;
  return {
    width: Math.min(Math.round(width), PREVIEW_MAX.width),
    height: Math.min(Math.round(height), PREVIEW_MAX.height),
  };
}

export const UI_PREFS_KEY = "dbx-files.ui";

function sanitize(raw: unknown): Partial<UiPrefs> {
  if (!raw || typeof raw !== "object") return {};
  const value = raw as Record<string, unknown>;
  const prefs: Partial<UiPrefs> = {};
  if (value.leftSideTab === "tree" || value.leftSideTab === "quick" || value.leftSideTab === "fav") prefs.leftSideTab = value.leftSideTab;
  if (value.rightSideTab === "tree" || value.rightSideTab === "quick" || value.rightSideTab === "fav") prefs.rightSideTab = value.rightSideTab;
  if (typeof value.leftSideCollapsed === "boolean") prefs.leftSideCollapsed = value.leftSideCollapsed;
  if (typeof value.rightSideCollapsed === "boolean") prefs.rightSideCollapsed = value.rightSideCollapsed;
  // 兼容旧版本的单侧栏偏好：作为两栏初始值，默认左栏仍优先收藏。
  if (value.sideTab === "tree" || value.sideTab === "quick") {
    prefs.leftSideTab ??= value.sideTab;
    prefs.rightSideTab ??= value.sideTab;
  }
  if (typeof value.sideCollapsed === "boolean") {
    prefs.leftSideCollapsed ??= value.sideCollapsed;
    prefs.rightSideCollapsed ??= value.sideCollapsed;
  }
  if (value.sort && typeof value.sort === "object") {
    const sort = value.sort as Record<string, unknown>;
    if (sort.column === "name" || sort.column === "size" || sort.column === "modified") {
      if (sort.direction === "asc" || sort.direction === "desc") {
        prefs.sort = { column: sort.column, direction: sort.direction };
      }
    }
  }
  prefs.previewWin = sanitizePreviewWin(value.previewWin);
  if (
    typeof value.settingsCategory === "string" &&
    ["downloads", "openWith", "transfer", "mounts"].includes(value.settingsCategory)
  ) {
    prefs.settingsCategory = value.settingsCategory as "downloads" | "openWith" | "transfer" | "mounts";
  }
  prefs.settingsWin = sanitizePreviewWin(value.settingsWin);
  if (typeof value.auditActionFilter === "string") {
    prefs.auditActionFilter = value.auditActionFilter.slice(0, 64);
  }
  // 缺失时不物化默认列（保持「未配置」语义）；消费方用 DEFAULT_COLUMN_PREFS 兜底。
  if (value.columns !== undefined) prefs.columns = sanitizeColumnPrefs(value.columns);
  // 侧栏宽度同列宽语义：缺失不物化，消费方用 DEFAULT_SIDEBAR_WIDTH 兜底。
  if (value.sidebarWidth !== undefined) prefs.sidebarWidth = clampSidebarWidth(Number(value.sidebarWidth));
  // 视图偏好（issue #109）：非法模式回默认 list，尺寸越界钳制。
  if (value.viewMode === "list" || value.viewMode === "grid") prefs.viewMode = value.viewMode;
  if (value.iconSize !== undefined) prefs.iconSize = clampIconSize(Number(value.iconSize));
  return prefs;
}

/** 读取偏好；损坏/缺失字段回退默认值。storage 可注入（测试用）。 */
export function loadUiPrefs(storage?: KvBacking): UiPrefs {
  let raw: string | null = null;
  try {
    raw = (storage ?? prefsStore).getItem(UI_PREFS_KEY);
  } catch {
    raw = null;
  }
  if (!raw) {
    return {
      sort: { ...DEFAULT_SORT },
      leftSideTab: "quick",
      rightSideTab: "tree",
      leftSideCollapsed: false,
      rightSideCollapsed: false,
      viewMode: DEFAULT_VIEW_MODE,
      iconSize: DEFAULT_ICON_SIZE,
    };
  }
  const prefs = sanitize(safeParse(raw));
  return {
    sort: prefs.sort ?? { ...DEFAULT_SORT },
    leftSideTab: prefs.leftSideTab ?? "quick",
    rightSideTab: prefs.rightSideTab ?? "tree",
    leftSideCollapsed: prefs.leftSideCollapsed ?? false,
    rightSideCollapsed: prefs.rightSideCollapsed ?? false,
    previewWin: prefs.previewWin,
    settingsCategory: ["downloads", "openWith", "transfer", "mounts"].includes(
      prefs.settingsCategory as string,
    )
      ? (prefs.settingsCategory as "downloads" | "openWith" | "transfer" | "mounts")
      : undefined,
    settingsWin: sanitizePreviewWin(prefs.settingsWin),
    auditActionFilter: typeof prefs.auditActionFilter === "string" ? prefs.auditActionFilter : undefined,
    columns: prefs.columns,
    sidebarWidth: prefs.sidebarWidth,
    viewMode: prefs.viewMode ?? DEFAULT_VIEW_MODE,
    iconSize: prefs.iconSize ?? DEFAULT_ICON_SIZE,
  };
}

export function saveUiPrefs(prefs: UiPrefs, storage?: KvBacking): void {
  try {
    (storage ?? prefsStore).setItem(UI_PREFS_KEY, JSON.stringify(prefs));
  } catch {
    /* 沙箱/隐私模式：偏好不可持久化，静默忽略 */
  }
}

// —— 下载保存目录（对标 ssh 插件 downloadDir 设置）——————————————
// localStorage 持久化用户偏好的落盘目录；空值 = 跟随 sidecar 默认（系统下载
// 目录）。目录字符串由用户手输或系统目录选择器提供；sidecar 在保存和
// 下载前校验。

export const DOWNLOAD_DIR_KEY = "dbx-files.downloadDir";

/** 读取下载目录偏好；未设置/不可用返回空串（跟随默认）。storage 可注入。 */
export function loadDownloadDir(storage?: KvBacking): string {
  let raw: string | null = null;
  try {
    raw = (storage ?? prefsStore).getItem(DOWNLOAD_DIR_KEY);
  } catch {
    raw = null;
  }
  return raw?.trim() ?? "";
}

/** 保存下载目录偏好；空串 = 清除偏好（恢复默认目录）。 */
export function persistDownloadDir(value: string, storage?: KvBacking): void {
  const normalized = value.trim();
  try {
    if (normalized) (storage ?? prefsStore).setItem(DOWNLOAD_DIR_KEY, normalized);
    else (storage ?? prefsStore).removeItem(DOWNLOAD_DIR_KEY);
  } catch {
    /* 偏好仅对当前会话生效 */
  }
}

// —— 传输同名冲突策略（对标 ssh 插件 downloadConflictPolicy 三档）———————
// 同时作用于上传（前端预检：一次 list 目标目录）与下载落盘（conflict 参数
// 透传 sidecar）：ask（默认，弹「覆盖/自动重命名/取消」）/ rename / overwrite。

export const CONFLICT_POLICY_KEY = "dbx-files.conflictPolicy";

/** 读取冲突策略；未设置/非法值回退默认 ask。storage 可注入。 */
export function loadConflictPolicy(storage?: KvBacking): ConflictPolicy {
  let raw: string | null = null;
  try {
    raw = (storage ?? prefsStore).getItem(CONFLICT_POLICY_KEY);
  } catch {
    raw = null;
  }
  return sanitizeConflictPolicy(raw ?? undefined);
}

/** 保存冲突策略。 */
export function persistConflictPolicy(value: ConflictPolicy, storage?: KvBacking): void {
  try {
    (storage ?? prefsStore).setItem(CONFLICT_POLICY_KEY, value);
  } catch {
    /* 偏好仅对当前会话生效 */
  }
}

// —— 外部打开应用（issue #11，补齐「默认应用打开」的自定义能力）—————————
// 用户可为下载产物指定外部应用（如 notepad++）打开，覆盖系统默认应用：
// defaultApp 是全局默认可执行文件路径，mappings 按扩展名覆盖（如 ini）。
// 路径在前端只做基础清洗（trim/小写扩展名）；存在性与绝对路径校验由
// sidecar 在保存偏好（files/local/validate-open-app）和打开（files/local/
// open 的 app 参数）时执行。

export const OPEN_APP_KEY = "dbx-files.openApp";

/** 单条扩展名映射：ext 为小写、不含点；app 为可执行文件绝对路径。 */
export interface OpenAppMapping {
  ext: string;
  app: string;
}

export interface OpenAppPrefs {
  /** 全局默认外部应用；空串 = 跟随系统默认应用。 */
  defaultApp: string;
  /** 按扩展名覆盖，命中时优先于 defaultApp。 */
  mappings: OpenAppMapping[];
}

/** 扩展名归一化：去前导点、trim、小写（ini / .INI 都映射到 ini）。 */
function normalizeExt(raw: unknown): string {
  return typeof raw === "string" ? raw.trim().replace(/^\.+/, "").toLowerCase() : "";
}

function sanitizeOpenAppPath(raw: unknown): string {
  return typeof raw === "string" ? raw.trim() : "";
}

function sanitizeOpenAppPrefs(raw: unknown): OpenAppPrefs {
  if (!raw || typeof raw !== "object") return { defaultApp: "", mappings: [] };
  const value = raw as Record<string, unknown>;
  const mappings: OpenAppMapping[] = [];
  if (Array.isArray(value.mappings)) {
    for (const entry of value.mappings) {
      if (!entry || typeof entry !== "object") continue;
      const record = entry as Record<string, unknown>;
      const ext = normalizeExt(record.ext);
      const app = sanitizeOpenAppPath(record.app);
      // 半成品行（只填了扩展名或只填了应用）不落盘。
      if (ext && app) mappings.push({ ext, app });
    }
  }
  return { defaultApp: sanitizeOpenAppPath(value.defaultApp), mappings };
}

/** 读取外部应用偏好；损坏/缺失字段回退默认值（系统默认应用）。storage 可注入。 */
export function loadOpenAppPrefs(storage?: KvBacking): OpenAppPrefs {
  let raw: string | null = null;
  try {
    raw = (storage ?? prefsStore).getItem(OPEN_APP_KEY);
  } catch {
    raw = null;
  }
  if (!raw) return { defaultApp: "", mappings: [] };
  return sanitizeOpenAppPrefs(safeParse(raw));
}

/** 保存外部应用偏好；写入前按同一规则清洗（默认 + 空 mappings = 系统默认应用）。 */
export function persistOpenAppPrefs(prefs: OpenAppPrefs, storage?: KvBacking): void {
  const normalized = sanitizeOpenAppPrefs(prefs);
  try {
    (storage ?? prefsStore).setItem(OPEN_APP_KEY, JSON.stringify(normalized));
  } catch {
    /* 沙箱/隐私模式：偏好仅对当前会话生效 */
  }
}

/** 解析某文件应使用的外部应用：扩展名映射优先，其次全局默认；空串 = 系统默认应用。 */
export function resolveOpenApp(prefs: OpenAppPrefs, fileName: string): string {
  const dot = fileName.lastIndexOf(".");
  if (dot >= 0 && dot + 1 < fileName.length) {
    const ext = fileName.slice(dot + 1).toLowerCase();
    const mapped = prefs.mappings.find((mapping) => mapping.ext === ext);
    if (mapped) return mapped.app;
  }
  return prefs.defaultApp;
}

// —— 收藏夹（rclone-ui parity）：按连接记忆用户星标的目录路径 ————————————
// favorites 以 connectionId 为键：切换连接（含双栏本地 __local__ 面）即切换
// 列表，重启后由 localStorage 恢复。只存路径字符串（非敏感 UI 状态）。

export const FAVORITES_KEY = "dbx-files.favorites";

/** connectionId → 该连接下已收藏的目录路径（保持加入顺序）。 */
export type FavoriteMap = Record<string, string[]>;

function sanitizeFavorites(raw: unknown): FavoriteMap {
  if (!raw || typeof raw !== "object") return {};
  const value = raw as Record<string, unknown>;
  const map: FavoriteMap = {};
  for (const [key, paths] of Object.entries(value)) {
    if (!key || !Array.isArray(paths)) continue;
    const seen = new Set<string>();
    const cleaned: string[] = [];
    for (const path of paths) {
      if (typeof path !== "string") continue;
      const trimmed = path.trim();
      if (!trimmed || seen.has(trimmed)) continue;
      seen.add(trimmed);
      cleaned.push(trimmed);
    }
    if (cleaned.length) map[key] = cleaned;
  }
  return map;
}

/** 读取收藏夹；损坏/缺失字段回退空表。storage 可注入（测试用）。 */
export function loadFavorites(storage?: KvBacking): FavoriteMap {
  let raw: string | null = null;
  try {
    raw = (storage ?? prefsStore).getItem(FAVORITES_KEY);
  } catch {
    raw = null;
  }
  if (!raw) return {};
  return sanitizeFavorites(safeParse(raw));
}

/** 保存收藏夹；写入前按同一规则清洗（空数组与坏键丢弃）。 */
export function persistFavorites(favorites: FavoriteMap, storage?: KvBacking): void {
  const normalized = sanitizeFavorites(favorites);
  try {
    (storage ?? prefsStore).setItem(FAVORITES_KEY, JSON.stringify(normalized));
  } catch {
    /* 沙箱/隐私模式：收藏仅对当前会话生效 */
  }
}

function safeParse(raw: string): unknown {
  try {
    return JSON.parse(raw);
  } catch {
    return null;
  }
}

// —— 持久化通道（shared/frontend/pluginStorage.ts）———————————————————————
// 宿主 host.storage → guarded localStorage（web 直连/dev）→ 内存，三级降级；
// 启动时 main.ts await prefsStore.ready 完成水合（含旧 localStorage 键搬家），
// 之后读写全同步。键常量集中在此声明后统一建 store。

/** 本插件全部 UI 状态键（宿主 storage 无列键方法，水合需显式声明）。 */
export const PREFS_STORE_KEYS = [
  UI_PREFS_KEY,
  DOWNLOAD_DIR_KEY,
  OPEN_APP_KEY,
  FAVORITES_KEY,
  CONFLICT_POLICY_KEY,
  // 编辑器关联配置单键（editorRules.ts，1:1 复刻 ssh editorRules）。
  "dbx-files.editor-config",
];

export const prefsStore = createPluginKvStore(PREFS_STORE_KEYS);
