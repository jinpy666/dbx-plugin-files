<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch, type Component } from "vue";
import {
  Archive,
  ArrowLeft,
  ArrowRight,
  ArrowRightLeft,
  Calculator,
  FileCheck,
  FolderMinus,
  Copy,
  ArrowUp,
  Download,
  Eject,
  ExternalLink,
  Eye,
  FileArchive,
  FileOutput,
  FilePlus,
  FileText,
  FolderInput,
  FolderOpen,
  FolderPlus,
  FolderSymlink,
  Globe,
  HardDrive,
  Info,
  Keyboard,
  Link,
  Link2,
  PanelLeft,
  PanelRight,
  Pencil,
  RefreshCw,
  Search,
  AppWindow,
  Check,
  ChevronRight,
  Gauge,
  Scale,
  Share2,
  ShieldCheck,
  Star,
  StarOff,
  Trash2,
  X,
} from "@lucide/vue";
import FileTable from "./components/FileTable.vue";
import FileToolbar from "./components/FileToolbar.vue";
// 宿主文件桥失败时由 App 主动唤起工具栏里的原生文件选择器（见 fallbackToNativeUploadPicker）。
const fileToolbarRef = ref<InstanceType<typeof FileToolbar> | null>(null);
import TransferPanel from "./components/TransferPanel.vue";
import StatsPanel from "./components/StatsPanel.vue";
import SettingsPanel from "./components/SettingsPanel.vue";
import MountDialog from "./components/MountDialog.vue";
import type { SettingsSection } from "./components/SettingsPanel.vue";
import SyncDialog, { type SyncDialogOptions } from "./components/SyncDialog.vue";
import DesktopOnlyCard from "./components/DesktopOnlyCard.vue";
import ConfirmDialog from "./components/ConfirmDialog.vue";
import SchedulesPanel from "./components/SchedulesPanel.vue";
import ScheduleDialog, { type ScheduleDraft } from "./components/ScheduleDialog.vue";
import { schedulesApi, type ScheduleRun, type ScheduleTask } from "./lib/schedules";
import {
  defaultPatternFor,
  loadEditorConfig,
  newCustomEditorId,
  resolveEditorForFile,
  sanitizeEditorConfig,
  saveEditorConfig,
  type CustomEditor,
  type EditorConfig,
  type KnownEditor,
  type ResolvedEditor,
} from "./lib/editorRules";
import PathBrowseField from "./components/PathBrowseField.vue";
import DropActionDialog from "./components/DropActionDialog.vue";
import DetailDialog, { type DetailInfo, type DetailSaveState } from "./components/DetailDialog.vue";
import FileConflictDialog from "./components/FileConflictDialog.vue";
import AuditPanel from "./components/AuditPanel.vue";
import PreviewPane from "./components/PreviewPane.vue";
import BatchRenameDrawer from "./components/BatchRenameDrawer.vue";
import ShortcutsHelp from "./components/ShortcutsHelp.vue";
import CustomConfigEditor from "./components/CustomConfigEditor.vue";
import PathField from "./components/PathField.vue";
import ConnectionSelect from "./components/ConnectionSelect.vue";
import SideNavPanel from "./components/SideNavPanel.vue";
import { isDbxPluginTheme, onHostThemeChange, themeToAppearance } from "./lib/hostTheme";
import { DBX_POPOVER, resolveAppearance, type DbxPluginAppearanceInput } from "./lib/appearance";
import { bridgeBinaryBytes } from "../../shared/frontend/binaryEvent";
import { applyAppearanceColorVars, subscribeHostEnvironment } from "../../shared/frontend/hostThemeRuntime";
import { useUiIntent, type UiIntentOutcome, type UiIntentSummary } from "../../shared/frontend/uiIntent";
import {
  bindApi,
  baseName,
  call,
  entryKey,
  errorMessage,
  formatBytes,
  isHostMethodMissing,
  isMethodMissing,
  joinPath,
  normalizeEntries,
  normalizeEntry,
  parentPath,
  pathFromEntryKey,
  type FileCapabilities,
  type FileEntry,
} from "./lib/api";
import { createTransferTracker, isActive, isRetryableKind, type TransferJob, type TransferKind } from "./lib/transfers";
import { filesFromClipboard } from "./lib/clipboardFiles";
import { groupByRemoteDir, resolveUploadNames, type ConflictPolicy, type UploadQueueItem } from "./lib/conflictPolicy";
import { inspect, type DangerousHit } from "./lib/dangerousPaths";
import { errorBannerOf, i18nTextOf, workbenchMessage, type ErrorBannerState, type I18nInput, type I18nText } from "./lib/i18n";
import { isArchivePath } from "./lib/archive";
import { DEFAULT_ICON_SIZE, DEFAULT_SIDEBAR_WIDTH, DEFAULT_VIEW_MODE, PREVIEW_MIN, clampIconSize, clampSidebarWidth, loadConflictPolicy, loadDownloadDir, loadFavorites, loadOpenAppPrefs, loadUiPrefs, persistConflictPolicy, persistDownloadDir, persistFavorites, persistOpenAppPrefs, saveUiPrefs, resolveOpenApp, updateViewPrefs, type FavoriteMap, type OpenAppPrefs, type PreviewWin, type ViewMode } from "./lib/prefs";
import { sortEntries, toggleSortState, type SortColumn, type SortState } from "./lib/sorting";
import { withDisplayName } from "./lib/charset";
import { filterEntries } from "./lib/searchFilter";
import { isLargeDirectory } from "./lib/largeDir";
import { applyTreeChildren, createTreeRoot, findTreeNode, markTreeStale, type DirTreeNode } from "./lib/dirTree";
import { normalizeQuickPaths, type QuickPath } from "./lib/quickPaths";
import { isNarrowViewport } from "./lib/responsive";
import { defaultChmodMode, isValidChmodMode } from "./lib/chmodMode";
import { resolveUploadTarget, type UploadTarget } from "./lib/uploadTarget";
import { MENU_ITEM_SELECTOR, onMenuArrowKeys, onTablistArrowKeys, trapTabKey } from "./lib/a11y";
import { friendlyError, isConnectionNotReadyMessage, isNotFoundMessage, isTransportFailure } from "./lib/friendlyError";
import { decideBootRestoreRetry } from "./lib/bootRestoreRetry";
import { TRANSPORT_PROBE_TIMEOUT_MS, useTransportWatch } from "./lib/useTransportWatch";
import { createNavGuard } from "./lib/navGuard";
import { resolveToolbarTarget } from "./lib/toolbarTarget";
import { S3_FAMILY_PROTOCOL_IDS } from "./lib/rcloneServices";
import { validateFileName } from "./lib/fileName";
import { runBatchTasks } from "./lib/batchRunner";
import { createChunkHoldback, createListStreamBrowse, ListStreamPartialError, type ListStreamAck, type ListStreamBrowse, type ListStreamChunk, type ListStreamResult } from "./lib/listStream";

type ConfirmKind = "delete" | "purge" | "newFolder" | "newFile" | "rename" | "copy" | "move" | "extract" | "compress" | "overwrite" | "check" | "cleanup" | "copyurl" | "indexDir";
type PaneSide = "left" | "right";
type MenuAction =
  | "open" | "preview" | "download" | "rename" | "delete" | "copyPath" | "copyName"
  // 文件详情面板（files/info，issue #98 只读先行）
  | "entryInfo"
  | "syncDir" | "copyDir" | "copy" | "move" | "extract" | "archiveContents" | "compress"
  // 对标 rclone-dashboard：目录体积统计（files/size）与公开链接（files/publicLink）
  | "computeSize" | "copyPublicLink" | "copyPublicLinkExpiring" | "copyPublicLinkHeaders"
  // S3 兼容协议桶级外链域名绑定（issue #113，不含原生 gcs）
  | "bucketDomain"
  // POSIX 权限修改（files/chmod，issue #97，仅 SFTP）
  | "chmod"
  // rclone 深度能力：SUM 校验文件 / 清理空目录 / 目录内容比对（files/check）
  // 批次7：右键 SUM 校验文件 → 核验所在目录（files/checksum/verify）
  | "hashsum" | "rmdirs" | "checkDir" | "verifySum"
  // rclone 双向同步（sync/bisync，beta）
  | "bisyncDir"
  // rclone URL 导入（operations/copyurl）
  | "copyurl"
  // 静态目录清单（rclone v1.76 operations/index）
  | "indexDir"
  // 本地挂载（docs/MOUNT.zh-CN.md M1）：rclone mount 优先，WebDAV 网关兜底
  | "mountLocal"
  // 本机共享（对标 rclone serve 家族）：远端目录经回环 HTTP/WebDAV 分享
  | "serveHttp" | "serveWebdav"
  // 目录打包下载（files/archiveDownload，download/start 同形任务）
  | "archiveDownload"
  // 批量（多选右键，P-FILES 压缩轮 + parity-tools 批量重命名）
  | "downloadSelected" | "copySelected" | "moveSelected" | "deleteSelected" | "compressSelected" | "archiveDownloadSelected" | "batchRenameSelected";

interface ConnectionSummary {
  name?: string;
  host?: string;
  username?: string;
  readOnly?: boolean;
  protocol?: string;
  color?: string;
}

// UI 偏好（A-FILES ①/④c）：布局偏好存 localStorage（非敏感）。
const prefs = loadUiPrefs();

const hostContext = ref<Record<string, unknown>>({});
let hostContextVersion = 0;
const locale = ref("zh-CN");
const connectionId = computed(() => String(hostContext.value.connectionId || ""));
// 每连接的 FTP 显示字符集（files/list 响应携带；空 = 不解码，issue #32）。
const displayCharsetByConnection = reactive(new Map<string, string>());
function paneDisplayCharset(side: PaneSide): string {
  return displayCharsetByConnection.get(sideConnectionId(side) ?? connectionId.value) ?? "";
}

const connection = computed<ConnectionSummary>(() => {
  const value = hostContext.value.connection;
  return value && typeof value === "object" ? (value as ConnectionSummary) : {};
});
const connectionLabel = computed(() => {
  const host = connection.value.host || connection.value.name || connectionId.value || "storage";
  const user = connection.value.username ? `${connection.value.username}@` : "";
  return `${user}${host}`;
});
// 写权限 = 宿主 context 未标记只读 且 后端策略层未开启只读门禁
// （files/capabilities.readOnly：表单 read_only ∥ 宿主标准 read_only）。
const canWrite = computed(() => !capabilitiesLoading.value && !connection.value.readOnly && !capabilities.value?.readOnly);

const t = (key: string, values: Record<string, string | number> = {}) => workbenchMessage(locale.value, key, values);

// R3-P2-8：html lang 跟随 locale——mock.html 写死 lang="en"，locale 切 zh/ja
// 后屏幕阅读器按英语音素读中文；真实宿主下同样由插件侧兜底同步。
watch(locale, (next) => (document.documentElement.lang = next || "zh-CN"), { immediate: true });

// ---- 源栏（左栏）-----------------------------------------------------------
const path = ref("/");
const entries = ref<FileEntry[]>([]);
// issue #49：本次列表是否被后端封顶截断（footer 显示 N+，导航时提示）。
const entriesTruncated = ref(false);
const selection = ref<string[]>([]);
const activePath = ref("");
const sort = ref<SortState>(prefs.sort);
// issue #109：双栏共用的文件表视图/平铺尺寸；两个 FileTable 通过同一组 props 同步。
const viewMode = ref<ViewMode>(prefs.viewMode ?? DEFAULT_VIEW_MODE);
const iconSize = ref(prefs.iconSize ?? DEFAULT_ICON_SIZE);

function setViewMode(mode: ViewMode) {
  const next = updateViewPrefs((current) => ({ ...current, viewMode: mode }));
  viewMode.value = next.viewMode;
}

/** 滑杆拖动中（input）：只更新内存值做实时预览。一次拖拽几十个 input 事件，
 *  逐个读-改-写存储没有必要。 */
function previewIconSize(size: number) {
  iconSize.value = clampIconSize(size);
}

/** 松手（change）才落 prefs；键盘微调时 input/change 成对触发，同样只落一次。 */
function commitIconSize(size: number) {
  const next = updateViewPrefs((current) => ({ ...current, iconSize: size }));
  iconSize.value = next.iconSize;
}
const loading = ref(true);
const listingFailed = ref(false);
// 流式目录列表（files/listStream P1）：chunk 陆续到达期间 sortedEntries 跳过
// 列排序（每帧全量重排 10 万条目会带来 CPU 抖动），按到达顺序展示；done 帧
// 交付后置回 false，恢复既有排序语义（排序/过滤/全选最终语义不变）。
const leftStreaming = ref(false);
// 顶栏连接状态 pill（对标 ssh session-pill）：存储连接（非本地栏）最近一次
// files/list 成败，在 fetchListing 统一挂钩。
const connState = ref<"connecting" | "connected" | "disconnected">("connecting");

const error = ref<ErrorBannerState>("");
// R5-P2-7 同类收尾：错误横幅/顶部提示不存已翻译字符串，渲染时经 locale 求值
// ——横幅存活期间切 locale 文案即时跟随。errorDetail 为悬停展示的 sidecar 原文
// （P2-1：friendlyError 映射后的文案为主显示）。
const errorText = computed(() => errorBannerOf(error.value, locale.value));
const errorDetail = computed(() => (error.value ? error.value.detail : ""));
// P2-4：错误所属栏位（重试按出错栏位重放，而不是永远只刷左栏）。
const errorSide = ref<PaneSide | "global">("global");
const notice = ref<I18nInput>("");
const noticeText = computed(() => i18nTextOf(notice.value, locale.value));
const capabilities = ref<FileCapabilities | undefined>();
const capabilitiesLoading = ref(false);
// namespace 连接（根目录直接列出桶）：路径栏根 crumb 与新建动作换桶语义。
const bucketRootLabel = computed(() => (capabilities.value?.bucketNamespace ? t("bucketRootLabel") : ""));
// 根 crumb 按栏取值：本地 __local__ 栏是本地 fs 空间，不因宿主当前连接是
// namespace 连接而在面包屑显示「桶」（双栏左=本地时出现「桶 / Users / …」）。
const leftRootLabel = computed(() => (sideConnectionId("left") === LOCAL_CONNECTION_ID ? "" : bucketRootLabel.value));
const initialized = ref(false);

// ---- 目标栏（右栏，A-FILES ①）---------------------------------------------
// 双栏为会话内开关（工具栏可切），不再持久化：每次打开默认只开远程单栏。
const dualPane = ref(false);
// 左右侧栏状态完全独立；本地左栏默认收藏（quick），右栏默认目录树。
// tab 三态（tree/quick/fav）随偏好持久化（SideTab 含 fav）。
const leftSideTab = ref<"tree" | "quick" | "fav">(prefs.leftSideTab);
const rightSideTab = ref<"tree" | "quick" | "fav">(prefs.rightSideTab);
const leftSideCollapsed = ref(prefs.leftSideCollapsed);
const rightSideCollapsed = ref(prefs.rightSideCollapsed);
// issue #90：侧栏宽度双栏共用一份（与列自定义同口径），拖拽实时生效、松手落盘。
const sidebarWidth = ref(prefs.sidebarWidth ?? DEFAULT_SIDEBAR_WIDTH);
const rightPath = ref("/");
const rightEntries = ref<FileEntry[]>([]);
const rightEntriesTruncated = ref(false);
const rightSelection = ref<string[]>([]);
const rightActivePath = ref("");
const rightLoading = ref(false);
const rightListingFailed = ref(false);
// 右栏流式标志（与左栏 leftStreaming 对称，见上方注释）。
const rightStreaming = ref(false);
/** "" = 与左栏同连接；宿主提供连接枚举时可切换其它连接（cross-connection 走 targetConnectionId）。 */
const targetConnectionId = ref("");
const targetConnections = ref<Array<{ id: string; name: string }>>([]);
const dragOverSide = ref<PaneSide | null>(null);

// ---- 本地文件系统（双栏左栏默认面，对标 tiny-rdm/FileZilla 本地栏）-------------
// sidecar 内置保留连接 `__local__`（engine 合成的 root="/" fs 连接），无需
// 用户建连；双栏开启时左栏默认指向本地，右栏保持当前（远端）连接。
const LOCAL_CONNECTION_ID = "__local__";
// filesystem-provider 贡献点 id：宿主 openFilesystem 按它路由到本插件的
// 原生文件管理器实现（manifest 声明的 provider id，前后端各写一份需一致）。
const FS_PROVIDER_ID = "io.dbx.files.fs";
/** 左栏连接（仅双栏模式路由）：__local__=本地，""=当前连接，其余=宿主其它连接。 */
const leftConnectionId = ref<string>(LOCAL_CONNECTION_ID);
const leftConnections = computed(() => [
  { id: LOCAL_CONNECTION_ID, name: t("localFiles") },
  { id: "", name: t("sameConnection") },
  ...targetConnections.value,
]);
/** 右栏连接面：""=与左栏同连接（跟随宿主当前连接）+ 宿主其它连接。 */
const rightConnections = computed(() => [{ id: "", name: t("sameConnection") }, ...targetConnections.value]);
/** 计划任务可选连接：本地 + 当前连接 + 宿主其它连接（去重、剔除空 id）。 */
const scheduleConnections = computed(() => {
  const seen = new Set<string>();
  const list: Array<{ id: string; label: string }> = [];
  for (const entry of [
    { id: LOCAL_CONNECTION_ID, label: t("localFiles") },
    { id: connectionId.value, label: connectionLabel.value || connectionId.value },
    ...targetConnections.value.map((item) => ({ id: item.id, label: item.name })),
  ]) {
    if (!entry.id || seen.has(entry.id)) continue;
    seen.add(entry.id);
    list.push(entry);
  }
  return list;
});

// ---- 快速目录（tiny-rdm quick paths 对标）------------------------------------
// §8.1：后端按协议/根约束/stat 过滤后返回候选（根目录 + fs 协议的用户目录族）；
// 展示形态为侧栏 quick tab（SideNavPanel），tree tab 为懒加载目录树（默认）。
const leftQuickPaths = ref<QuickPath[]>([]);
const rightQuickPaths = ref<QuickPath[]>([]);

// ---- 侧栏目录树（tree tab）----------------------------------------------------
// 每栏一棵：根 = 连接根目录 "/"，展开时经 files/list 懒加载子目录（仅目录），
// collapse 保留缓存，侧栏刷新按钮 markTreeStale 后重拉根。
const leftTree = ref<DirTreeNode>(createTreeRoot("/", "/"));
const rightTree = ref<DirTreeNode>(createTreeRoot("/", "/"));

function refreshTree(side: PaneSide) {
  const tree = side === "left" ? leftTree.value : rightTree.value;
  markTreeStale(tree);
  tree.expanded = false;
  // 单次 followTreePath 收敛重拉与定位（issue #66 审查 I-1）：follow 对
  // loaded=false 的根会自行重拉并展开；token 递增使旧的在途 follow 链路全部
  // 失效，避免旧链路回灌已刷新的树，也避免根加载失败时双重报错。
  void followTreePath(side, paneDirPath(side));
}

/** 变更操作（mkdir/rename/delete/传输/上传/批量改名）后的目录树同步。
 * tree tab 不可见或侧栏收起时只整树标 stale（零网络）：树缓存保留展开形态，
 * 切回 tree tab 的 follow watcher 会对 loaded=false 的路径链自动重拉。
 * 可见时优先重拉当前目录节点让变更即时上树；节点不在已加载树里（懒加载
 * 前沿之外）同样退回整树标 stale，交由展开/跟随时的重拉兜底。 */
function syncTreeAfterMutation(side: PaneSide) {
  const tree = side === "left" ? leftTree.value : rightTree.value;
  const tabVisible = (side === "left" ? leftSideTab.value : rightSideTab.value) === "tree"
    && !(side === "left" ? leftSideCollapsed.value : rightSideCollapsed.value);
  const node = tabVisible ? findTreeNode(tree, paneDirPath(side)) : null;
  if (node?.loaded) {
    void loadTreeChildren(side, node);
    return;
  }
  markTreeStale(tree);
}

// ---- 树跟随定位（issue #66）----------------------------------------------------
// tree tab 可见时，本栏当前目录变化沿路径链自动展开祖先并定位（is-current 高亮
// 由 DirTree 的 currentPath prop 承担）。每栏 token：新一轮跟随作废旧链路；
// 任何 await 后校验 token 与树引用，失效即退出；已加载节点只置 expanded=true
// （绝不折叠任何节点），child 缺失或加载失败静默停止。
const treeFollowTokens: Record<PaneSide, number> = { left: 0, right: 0 };
// 树代数（审查 M-2）：每次整树重建（updateHostContext 重连/上下文切换）递增；
// loadTreeChildren 在 await 前快照、await 后比对，过期结果整包丢弃。
const treeGenerations: Record<PaneSide, number> = { left: 0, right: 0 };
// 在途加载去重（审查 M-1）：同节点并发加载复用同一 promise，消除显式展开与
// 跟随定位的双拉与双错误横幅。键为响应式节点对象（同源代理身份稳定）。
const treeLoadInflight = new WeakMap<DirTreeNode, Promise<boolean>>();

/**
 * 拉取并挂载节点子目录（applyTreeChildren 已置 expanded=true）；成功 true。
 * 返回 false 的情形：树被重建（引用比对 + 代数快照不一致，结果丢弃）、
 * 加载失败。isStale 谓词由调用方声明过期（follow 传其 token/根引用判断，
 * 显式展开不传）：过期时不弹 showError，仅静默返回 false。并发调用同一节点
 * 复用在途 promise（去重以首个调用方的 isStale 为准）。
 */
async function loadTreeChildren(side: PaneSide, node: DirTreeNode, isStale?: () => boolean): Promise<boolean> {
  const pending = treeLoadInflight.get(node);
  if (pending) return pending;
  const promise = (async () => {
    const generation = treeGenerations[side];
    node.loading = true;
    const tree = side === "left" ? leftTree.value : rightTree.value;
    try {
      const list = await fetchListing(node.path, sideConnectionId(side), { pill: false });
      if (tree !== (side === "left" ? leftTree.value : rightTree.value) || treeGenerations[side] !== generation) return false;
      return applyTreeChildren(tree, node.path, list.entries) !== null;
    } catch (cause) {
      const rebuilt = tree !== (side === "left" ? leftTree.value : rightTree.value) || treeGenerations[side] !== generation;
      if (!rebuilt && !isStale?.()) showError(cause);
      return false;
    } finally {
      node.loading = false;
      treeLoadInflight.delete(node);
    }
  })();
  treeLoadInflight.set(node, promise);
  return promise;
}

async function expandTreeNode(side: PaneSide, node: DirTreeNode) {
  if (node.expanded) {
    node.expanded = false;
    return;
  }
  if (!node.loaded) {
    await loadTreeChildren(side, node);
    return;
  }
  node.expanded = true;
}

async function followTreePath(side: PaneSide, targetPath: string): Promise<void> {
  const token = ++treeFollowTokens[side];
  const treeOf = () => (side === "left" ? leftTree.value : rightTree.value);
  // 树引用失效指整棵树被重建（重连/刷新）：快照根节点比对，而不是拿沿树下行
  // 的当前节点比对（那样第一步之后永远“失效”）。
  const root = treeOf();
  const stale = () => token !== treeFollowTokens[side] || treeOf() !== root;
  let node = root;
  let prefix = "";
  for (const segment of targetPath.split("/").filter(Boolean)) {
    if (stale()) return;
    if (!node.loaded && !(await loadTreeChildren(side, node, stale))) return;
    if (stale()) return;
    node.expanded = true;
    prefix += `/${segment}`;
    const child = node.children.find((candidate) => candidate.path === prefix);
    if (!child) return;
    node = child;
  }
  // 目标节点自身（目标即根时链为空，同样只确保根已加载展开）。
  if (stale()) return;
  if (!node.loaded && !(await loadTreeChildren(side, node, stale))) return;
  if (stale()) return;
  node.expanded = true;
}

/** 该栏显式使用的连接 id；undefined = 当前连接（由 api 层默认注入）。 */
function sideConnectionId(side: PaneSide): string | undefined {
  if (side === "right") return targetConnectionId.value || undefined;
  // 左栏仅双栏模式按选择路由（默认本地）；单栏即当前连接本体。
  return dualPane.value && leftConnectionId.value ? leftConnectionId.value : undefined;
}

/** files/quickPaths（§8.1）：方法缺失或探针失败时下拉隐藏（旧 sidecar 降级）。 */
async function loadQuickPaths(side: PaneSide) {
  const id = sideConnectionId(side) ?? connectionId.value;
  const usesHostConnection = sideConnectionId(side) === undefined;
  const version = hostContextVersion;
  try {
    const result = await call<{ paths: QuickPath[] }>("files/quickPaths", { connectionId: id });
    if ((usesHostConnection && version !== hostContextVersion) || id !== (sideConnectionId(side) ?? connectionId.value)) return;
    const list = normalizeQuickPaths(result.paths);
    if (side === "left") leftQuickPaths.value = list;
    else rightQuickPaths.value = list;
  } catch {
    /* 方法缺失或探针失败：隐藏下拉（旧 sidecar 降级） */
  }
}

// R3-P1-1：按栏请求序号守卫——慢响应晚到不得覆盖新导航（先点慢 /docs 再点
// 快 /10k，晚到的 docs 响应会把面包屑/列表/选中态整体拖回 /docs）。响应到达
// 时验号，过期序号的结果（含错误与 loading 收尾）一律丢弃。
const leftNav = createNavGuard();
const rightNav = createNavGuard();

function navigateQuickPath(side: PaneSide, targetPath: string) {
  markActiveSide(side);
  if (side === "left") void loadDirectory(targetPath).catch(() => undefined);
  else void loadRightDirectory(targetPath).catch(() => undefined);
}

// 右侧 dock（transfers/audit/connection）不持久化，默认收起；settings 已拆为
// 独立弹窗（对标 ssh 插件 settings-modal），不再占 dock 页签。
const dockOpen = ref(false);
const dockTab = ref<"transfers" | "audit" | "connection" | "stats" | "schedules">("transfers");
// ---- 计划任务（scheduler dock 页签，files/schedule/*）------------------------
// 任务列表/运行历史以 sidecar 推送（files/schedule/changed|run）为主，打开
// 页签与动作后拉取兜底；旧 sidecar（无此方法族）静默降级为空态。
const scheduleTasks = ref<ScheduleTask[]>([]);
const scheduleRuns = ref<ScheduleRun[]>([]);
const scheduleDialogOpen = ref(false);
const scheduleDialogTask = ref<ScheduleTask | null>(null);
const scheduleBusy = ref(false);
const scheduleDeleteTarget = ref<ScheduleTask | null>(null);
const auditRef = ref<InstanceType<typeof AuditPanel>>();

// ---- 独立设置弹窗（对标 ssh 插件 settings-modal）：左导航分类 + 内容面板 --------
type SettingsCategory = "downloads" | "openWith" | "transfer" | "mounts";
// 每个分类的导航图标（设置弹窗左侧），扫读时先见图再读字。
const SETTINGS_CATEGORY_ICONS = { downloads: Download, openWith: AppWindow, transfer: Gauge, mounts: HardDrive } as const;
// 「本地挂载」分类仅桌面端（canSaveLocal）可见：挂载发生在 sidecar 所在机器。
const settingsCategories = computed<ReadonlyArray<{ id: SettingsCategory; labelKey: string; icon: Component }>>(() =>
  [
    { id: "downloads", labelKey: "settingsNav.downloads", icon: SETTINGS_CATEGORY_ICONS.downloads },
    { id: "openWith", labelKey: "settingsNav.openWith", icon: SETTINGS_CATEGORY_ICONS.openWith },
    { id: "transfer", labelKey: "settingsNav.transfer", icon: SETTINGS_CATEGORY_ICONS.transfer },
    // Web 下也可见：点进去给出「仅桌面客户端支持」的友好卡片，而不是隐藏入口。
    { id: "mounts", labelKey: "settingsNav.mounts", icon: SETTINGS_CATEGORY_ICONS.mounts },
  ],
);
const settingsOpen = ref(false);
// 统一「保存更改」：任一区块草稿变化即点亮；保存走当前区块面板暴露的 save()。
const settingsDirty = ref(false);
/** 设置弹窗记忆尺寸（拖右下角调节；对齐预览浮窗的持久化模式）。 */
const settingsWin = ref<PreviewWin | undefined>(prefs.settingsWin);
const settingsWinStyle = computed(() => {
  if (!settingsWin.value) return undefined;
  return {
    width: `${settingsWin.value.width}px`,
    height: `${settingsWin.value.height}px`,
  };
});

const SETTINGS_MIN = { width: 680, height: 480 };
function clampSettingsSize(width: number, height: number): PreviewWin {
  const maxWidth = Math.max(SETTINGS_MIN.width, window.innerWidth - 40);
  const maxHeight = Math.max(SETTINGS_MIN.height, window.innerHeight - 40);
  return {
    width: Math.min(maxWidth, Math.max(SETTINGS_MIN.width, Math.round(width))),
    height: Math.min(maxHeight, Math.max(SETTINGS_MIN.height, Math.round(height))),
  };
}

let settingsGripActive = false;
function onSettingsGripPointerdown(event: PointerEvent) {
  const start = { x: event.clientX, y: event.clientY, width: settingsWin.value?.width ?? 0, height: settingsWin.value?.height ?? 0 };
  const modal = document.querySelector<HTMLElement>(".wb-settings-modal");
  if (!modal) return;
  if (!settingsWin.value) {
    const rect = modal.getBoundingClientRect();
    start.width = rect.width;
    start.height = rect.height;
  }
  settingsGripActive = true;
  (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
  const onMove = (move: PointerEvent) => {
    if (!settingsGripActive) return;
    settingsWin.value = clampSettingsSize(start.width + (move.clientX - start.x), start.height + (move.clientY - start.y));
  };
  const onUp = () => {
    settingsGripActive = false;
    window.removeEventListener("pointermove", onMove);
    window.removeEventListener("pointerup", onUp);
    window.removeEventListener("pointercancel", onCancel);
    prefs.settingsWin = settingsWin.value;
    saveUiPrefs({ ...loadUiPrefs(), settingsWin: settingsWin.value });
  };
  // 系统手势打断拖拽时 pointercancel 收尾，避免 window 级监听滞留（0.1.81 扫描）。
  const onCancel = () => onUp();
  window.addEventListener("pointermove", onMove);
  window.addEventListener("pointerup", onUp);
  window.addEventListener("pointercancel", onCancel);
}
const settingsSaving = ref(false);
const settingsPanelRef = ref<{ save: () => Promise<void> } | null>(null);
/** 当前挂到 SettingsPanel 的 section（mounts 是自定义面板，不在组件内）。 */
const panelSection = computed<SettingsSection | undefined>(() =>
  settingsCategory.value === "mounts" ? undefined : settingsCategory.value,
);
const settingsCategory = ref<SettingsCategory>(
  ["downloads", "openWith", "transfer", "mounts"].includes(prefs.settingsCategory as string)
    ? (prefs.settingsCategory as SettingsCategory)
    : "downloads",
);
const settingsOverlayEl = ref<HTMLElement>();
// 设置弹窗焦点归还（0.1.89 review）：打开前记触发元素，关闭时归还——
// 否则焦点落 body，Tab 会落到被遮罩挡住的背景控件。
let settingsReturnFocus: HTMLElement | null = null;

function openSettings(category?: SettingsCategory) {
  // 不带参（工具栏齿轮）= 回到上次停留的分类；显式传参（挂载/下载入口）按意图直达。
  settingsDirty.value = false;
  settingsCategory.value = category ?? (prefs.settingsCategory ?? "downloads");
  if (!settingsOpen.value) {
    settingsReturnFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  }
  settingsOpen.value = true;
  if (category === "mounts") {
    void loadMounts();
    void loadShares();
  }
  // 已知编辑器目录每次打开设置都重探（ssh 同行为）：本机安装状态可能已变化；
  // 静默失败——旧 sidecar 缺方法时不该每次开设置都弹错误。
  externalEditorsLoaded = false;
  void ensureExternalEditors({ silent: true });
  void nextTick(() => document.querySelector<HTMLElement>(".wb-settings-nav .is-active")?.focus());
}

function closeSettings() {
  settingsOpen.value = false;
  settingsReturnFocus?.focus();
  settingsReturnFocus = null;
}

watch(settingsCategory, (category) => {
  // 记忆上次停留的分类（重开设置回到原地）；同步回快照避免下次打开读旧值。
  prefs.settingsCategory = category;
  saveUiPrefs({ ...loadUiPrefs(), settingsCategory: category });
  if (category === "mounts") settingsDirty.value = false;
  if (category === "transfer") void loadBwlimit();
  if (category === "mounts") {
    void loadMounts();
    void loadShares();
  }
});

/** 焦点陷阱：Tab 在设置弹窗内循环（同预览/确认弹窗实现）。 */
function onSettingsTabKeydown(event: KeyboardEvent) {
  trapTabKey(event, settingsOverlayEl.value);
}

const previewPath = ref<string | null>(null);
/** 预览条目所属栏连接：openPreview 时固化为快照——单栏预览会顺手开启双栏
 * （左栏随即切到本地），read/write 必须仍指向预览来源连接而非切换后的左栏。 */
const previewConnectionId = ref<string | undefined>(undefined);
/** 预览条目所属栏：关闭时用于把焦点归还该栏列表容器。 */
const previewSide = ref<PaneSide>("left");
const contextMenu = ref<{ x: number; y: number; entry: FileEntry; side: PaneSide; selection: string[] }>();
// 空白区右键（P-FILES）：列表空白处不再弹浏览器菜单，改弹新建/刷新动作面。
const blankMenu = ref<{ x: number; y: number; side: PaneSide }>();
// 侧栏（目录树/快捷目录）行右键：打开 / 在另一栏打开 / 复制路径、文件名。
const sideMenu = ref<{ x: number; y: number; side: PaneSide; path: string; name: string }>();
// 三个右键菜单互斥，共用同一模板 ref；渲染后按视口钳位，
// 避免右键屏幕边缘时菜单溢出被裁。
const menuEl = ref<HTMLElement>();
// 审计#8：右键菜单键盘可达——打开聚焦首项，↑↓/Home/End 在项间移动（Enter
// 由 menuitem 按钮原生触发），Esc 关闭并归还焦点到触发元素；鼠标行为不变。
let menuReturnFocus: HTMLElement | null = null;

function captureMenuOrigin() {
  menuReturnFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
}

/** Esc 关闭菜单并归还焦点；点击关闭路径（点击菜单项/空白处）不动焦点。 */
function closeMenusRestoreFocus() {
  contextMenu.value = undefined;
  blankMenu.value = undefined;
  sideMenu.value = undefined;
  menuReturnFocus?.focus();
  menuReturnFocus = null;
}

watch([contextMenu, blankMenu, sideMenu], async () => {
  await nextTick();
  const element = menuEl.value;
  const current = contextMenu.value ?? blankMenu.value ?? sideMenu.value;
  if (!element || !current) return;
  const rect = element.getBoundingClientRect();
  if (rect.right > window.innerWidth - 8) current.x = Math.max(8, window.innerWidth - rect.width - 8);
  if (rect.bottom > window.innerHeight - 8) current.y = Math.max(8, window.innerHeight - rect.height - 8);
  // 审计#8：菜单渲染完成后聚焦首个可用项（禁用项跳过），键盘即可继续操作。
  element.querySelector<HTMLElement>(MENU_ITEM_SELECTOR)?.focus();
});

/** 该栏当前所在目录（新建文件夹/新建文件落点）。 */
function paneDirPath(side: PaneSide): string {
  return side === "left" ? path.value : rightPath.value;
}

const tracker = createTransferTracker();
const transferJobs = computed(() => Object.values(tracker.jobs));
// P2-5：审计面板写操作后自动刷新（面板开着才刷；另有面板内手动刷新钮）。
function refreshAuditPanel() {
  if (dockOpen.value && dockTab.value === "audit") auditRef.value?.refresh();
}
// P-FILES ①b：等待终态后刷新目录的 job 集（transport=job 的 copy/move/rename）。
const awaitingRefresh = new Set<string>();

// P-FILES ⑦：失败任务重试——提交时登记原始请求（方法 + 连接快照 + 参数），
// 失败后 TransferPanel 的 ↻ 按原样重发。会话级 Map（store 里的历史记录
// 无参数形态，跨会话的历史任务不显示重试按钮）。
interface TransferRetryParams {
  method: string;
  params: Record<string, unknown>;
}
const transferRetryParams = reactive(new Map<string, TransferRetryParams>());

function transferRequest(id: string, method: string, params: Record<string, unknown>): TransferRetryParams {
  return {
    method,
    params: {
      ...params,
      connectionId: id,
      // DirJobRequest 不接受 connectionId 作为源/目标连接的默认值。
      ...(method === "files/copyDir" || method === "files/syncDir" || method === "files/check" || method === "files/bisync/start" ? { sourceConnectionId: id, targetConnectionId: id } : {}),
    },
  };
}

/** 登记 sidecar 侧异步 job（提交后 jobId 已返回，首个进度事件未到达前的占位）。 */
function trackSidecarJob(jobId: string, kind: TransferKind, remotePath: string, retry?: TransferRetryParams) {
  registerJob({
    jobId,
    connectionId: String(retry?.params.sourceConnectionId ?? retry?.params.connectionId ?? connectionId.value),
    kind,
    remotePath,
    state: "queued",
    size: 0,
    transferred: 0,
    updatedAt: Date.now(),
  });
  if (retry) transferRetryParams.set(jobId, retry);
  else transferRetryParams.delete(jobId);
  awaitingRefresh.add(jobId);
}

/** P-FILES ⑦：失败任务一键重试——按登记的原始请求原样重发，产生新 job。 */
const retryTransferBusy = new Set<string>();
async function retryTransfer(jobId: string) {
  const retry = transferRetryParams.get(jobId);
  const job = tracker.jobs[jobId];
  if (!retry || job?.state !== "failed" || !isRetryableKind(job.kind) || retryTransferBusy.has(jobId)) return;
  retryTransferBusy.add(jobId);
  try {
    const result = await call<{ success?: boolean; jobId?: string | null; transport?: string }>(retry.method, retry.params);
    const newJobId = result.jobId;
    if (!newJobId) {
      if (result.success !== true || result.transport === "job") {
        showError({ key: "featureMissing", values: { method: retry.method } });
        return;
      }
      transferRetryParams.delete(jobId);
      await Promise.all([
        loadDirectory().catch(() => undefined),
        dualPane.value ? loadRightDirectory().catch(() => undefined) : Promise.resolve(),
      ]);
      refreshAuditPanel();
      showNotice({ key: "transferStatus.completed" });
      return;
    }
    trackSidecarJob(String(newJobId), job.kind, job.remotePath ?? "", retry);
    transferRetryParams.delete(jobId);
    showNotice({ key: "jobStarted", values: { name: baseName(String(retry.params.targetPath ?? retry.params.newPath ?? "")) } });
  } catch (cause) {
    showError(cause);
  } finally {
    retryTransferBusy.delete(jobId);
  }
}

/** TransferPanel 的重试按钮可用集：失败 + kind 可重发 + 有登记参数。 */
const retryableTransferIds = computed(() => {
  const ids: string[] = [];
  for (const job of Object.values(tracker.jobs)) {
    if (job.state === "failed" && isRetryableKind(job.kind) && transferRetryParams.has(job.jobId)) ids.push(job.jobId);
  }
  return ids;
});

const confirmOpen = ref(false);
const confirmKind = ref<ConfirmKind>();
// R5-P2-7：弹层标题/正文改存 i18n key + 参数（i18nTextOf 渲染时经 t 求值）——
// 弹层打开中途切 locale（宿主/ mock 顶栏切换），标题正文即时跟随新语言，
// 不再固化打开瞬间的译文形成混语言窗口。数组形态用于既有双段拼接正文。
const confirmTitle = ref<I18nText>({ key: "" });
const confirmBody = ref<I18nText | I18nText[]>({ key: "" });
const confirmDanger = ref(false);
const confirmHits = ref<DangerousHit[]>([]);
const confirmBusy = ref(false);
const confirmDraft = ref("");
const confirmTarget = ref<{ path?: string; entry?: FileEntry; targets?: FileEntry[] }>({});
const confirmSide = ref<PaneSide>("left");
// R3-P2-4：新建/重命名文件名行内校验提示（七语），弹层保持打开可直接改名重提。
const confirmNameIssue = ref("");
// R3-P2-5：copy/move 目标冲突——首次提交预检命中后转入覆盖确认（二次确认），
// confirmForcePath 记录已确认的路径；草稿再改动则重新预检。
const confirmForce = ref(false);
const confirmForcePath = ref("");
// R3-P2-5：跨栏 copy/move 冲突预检命中时挂起整批传输，弹「覆盖确认」后原样执行。
const pendingPaneTransfer = ref<{ from: PaneSide; move: boolean; list: FileEntry[]; destPath: string }>();
// 右键表单字段规格：每个 ConfirmKind 的标签/占位/提示与是否带目录选择器
// （路径目标类），ConfirmDialog 的 slot 按此渲染，替代一份通用文案。
// 返回 null = 非输入类确认（删除/覆盖等），弹层不渲染表单。
const confirmFieldSpec = computed(() => {
  switch (confirmKind.value) {
    case "newFolder": {
      // namespace 列根（确认侧所在栏）：占位随桶语义；本地栏不随宿主连接换桶。
      const bucketRoot = capabilities.value?.bucketNamespace
        && sideConnectionId(confirmSide.value) !== LOCAL_CONNECTION_ID
        && paneDirPath(confirmSide.value) === "/";
      const key = bucketRoot ? "newBucketPlaceholder" : "newFolderPlaceholder";
      return { label: t(key), placeholder: t(key) };
    }
    case "newFile":
      return { label: t("newFilePlaceholder"), placeholder: t("newFilePlaceholder") };
    case "rename":
      return { label: t("renameNewLabel") };
    case "copy":
    case "move":
    case "check":
      return { label: t("syncTargetLabel"), placeholder: t("pathPlaceholder"), browse: true };
    case "extract":
      return { label: t("extractToLabel"), placeholder: t("pathPlaceholder"), browse: true };
    case "compress":
      return { label: t("compressTargetLabel"), placeholder: t("pathPlaceholder"), browse: true, mode: "file" as const, hint: t("compressSuffixHint") };
    case "copyurl":
      return { label: t("copyurlUrlLabel"), placeholder: "https://…", hint: t("copyurlFilenameHint") };
    case "indexDir":
      return { label: t("indexDirNameLabel"), placeholder: "index.html", hint: t("indexDirNameHint") };
    default:
      return null;
  }
});
/** 确认按钮与 Enter 的可用性：输入类表单空草稿禁用；压缩目标后缀非法禁用。 */
const confirmInputBlocked = computed(() => {
  if (!confirmFieldSpec.value) return false;
  const draft = confirmDraft.value.trim();
  if (!draft) return true;
  if (confirmKind.value === "compress" && !/\.(?:tar\.gz|tgz|tar|zip)$/i.test(draft)) return true;
  // 静态清单文件名：裸文件名，不允许路径分隔符或隐藏文件名。
  if (confirmKind.value === "indexDir" && (draft.includes("/") || draft.includes("\\") || draft.startsWith("."))) return true;
  return false;
});
/** 行内警告：压缩后缀非法实时提示；其余沿用提交期的文件名校验文案。 */
const confirmFormWarning = computed(() => {
  if (confirmKind.value === "compress" && confirmDraft.value.trim()
    && !/\.(?:tar\.gz|tgz|tar|zip)$/i.test(confirmDraft.value.trim())) {
    return t("compressSuffixInvalid");
  }
  return confirmNameIssue.value;
});
/** 表单里路径选择器浏览的连接（与 onConfirm 提交用的连接一致）。 */
const confirmConnectionId = computed(() => sideConnectionId(confirmSide.value) ?? connectionId.value);
// P2-2：危险确认列表走 i18n 七语（lib 侧 label 为英文兜底，路径类条目原样展示）。
const confirmDangerList = computed(() =>
  confirmHits.value.map((hit) => {
    switch (hit.id) {
      case "purge-root":
        return t("dangerPurgeRoot");
      case "purge":
        return t("dangerPurge", { path: hit.path ?? hit.label });
      case "recursive-delete":
        return t("dangerRecursiveDelete");
      case "bulk-delete":
        return t("dangerBulkDelete", { count: hit.count ?? 0 });
      // system-path / sync-overwrite / copy-overwrite 的 label 本身就是路径
      default:
        return hit.label;
    }
  }),
);
/** R5-P2-7：弹层标题/正文渲染时求值，随 locale 响应式刷新。 */
const confirmTitleText = computed(() => i18nTextOf(confirmTitle.value, locale.value));
const confirmBodyText = computed(() => i18nTextOf(confirmBody.value, locale.value));

const confirmLabel = computed(() => {
  if (confirmKind.value === "overwrite" || confirmForce.value) return t("overwrite");
  if (confirmKind.value === "newFolder" || confirmKind.value === "newFile") return t("create");
  if (confirmKind.value === "rename") return t("save");
  if (confirmKind.value === "compress") return t("compressAction");
  return t("confirm");
});

// 流式浏览（listStream）期间跳过列排序：避免每个 chunk 全量重排（10 万条目
// 级别的 CPU 抖动），流式期间按到达顺序展示；done 交付后 streaming 落 false，
// computed 自动恢复 sortEntries 路径，排序/过滤/全选最终语义不变。
const sortedEntries = computed(() => (leftStreaming.value ? entries.value : sortEntries(entries.value, sort.value)));
// 当前目录文件名过滤（tiny-rdm 对标缺口#7）：仅影响展示，不影响选择/删除语义。
const searchQuery = ref("");
const filteredEntries = computed(() => filterEntries(sortedEntries.value, searchQuery.value));
// P2-12：右栏排序状态独立（双栏各自连接，排序互不联动；左栏排序仍持久化）。
const rightSort = ref<SortState>(prefs.sort);
const rightSorted = computed(() => (rightStreaming.value ? rightEntries.value : sortEntries(rightEntries.value, rightSort.value)));
// 右栏同款过滤（双栏对称性修复）：与左栏共用 filterEntries 语义。
const rightSearchQuery = ref("");
const filteredRightEntries = computed(() => filterEntries(rightSorted.value, rightSearchQuery.value));

// R3-P1-2：最近活动栏（最后点击/键盘操作侧）——工具栏「新建/上传/下载/删除」
// 路由到该栏（上传除外：P1-5 已定「上传=传向远端」，固定走 resolveUploadTarget）。
const activeSide = ref<PaneSide>("left");
const toolbarTarget = computed(() =>
  resolveToolbarTarget({
    dualPane: dualPane.value,
    activeSide: activeSide.value,
    leftSelection: selection.value,
    rightSelection: rightSelection.value,
  }),
);
function markActiveSide(side: PaneSide) {
  activeSide.value = side;
}
/** FileTable 选择回写（同时把该栏标记为活动栏）；选中行变化后发快照型 report。 */
function setPaneSelection(side: PaneSide, paths: string[]) {
  markActiveSide(side);
  if (side === "left") selection.value = paths;
  else rightSelection.value = paths;
  reportPaneSnapshot(side);
}
function setPaneActivePath(side: PaneSide, value: string) {
  markActiveSide(side);
  if (side === "left") activePath.value = value;
  else rightActivePath.value = value;
}
function sortRouted(side: PaneSide, column: SortColumn) {
  markActiveSide(side);
  toggleSort(side, column);
}
function openContextMenu(side: PaneSide, payload: { entry: FileEntry; x: number; y: number }) {
  markActiveSide(side);
  captureMenuOrigin();
  // 「打开方式」子菜单的展开态跨右键会话复位（0.1.89 review）：否则上次
  // 展开后关掉菜单，下一次右键任意文件子菜单直接处于展开态。
  openWithSubOpen.value = false;
  contextMenu.value = { ...payload, side, selection: [...(side === "left" ? selection.value : rightSelection.value)] };
}
/** 多选菜单的条目集（批量打包下载「全为目录」门控据此计算）。 */
const contextMenuEntries = computed(() =>
  contextMenu.value ? pickSideEntries(contextMenu.value.side, contextMenu.value.selection) : [],
);
const contextMenuAllDirs = computed(() =>
  contextMenuEntries.value.length > 0 && contextMenuEntries.value.every((entry) => entry.kind === "directory"),
);
function openBlank(side: PaneSide, payload: { x: number; y: number }) {
  markActiveSide(side);
  openBlankMenu(side, payload);
}
/** 工具栏「删除所选」：按活动栏解析选择集对应条目。 */
function toolbarSelectionEntries(side: PaneSide): FileEntry[] {
  const pool = side === "right" ? rightSorted.value : sortedEntries.value;
  const sel = side === "right" ? rightSelection.value : selection.value;
  // issue #82：selection 元素是条目身份 key（kind+path），同名文件+目录各自命中。
  return pool.filter((entry) => sel.includes(entryKey(entry)));
}

// ---- 收藏夹（rclone-ui parity）------------------------------------------------
// 按连接键入的星标目录（prefs 落 localStorage，重启恢复）：切换连接/本地栏
// 即切换列表。星标入口 = 工具栏星标（活动栏当前目录）+ 侧栏行右键「收藏」；
// SideNavPanel fav tab 只读列表，增删全部回流 App 单一数据源。
const favoriteMap = ref<FavoriteMap>(loadFavorites());

/** 收藏键 = 该栏当前生效的连接 id（undefined 即宿主当前连接；本地栏为 __local__）。 */
function sideFavoriteKey(side: PaneSide): string {
  return sideConnectionId(side) ?? connectionId.value;
}

function favoritesOf(side: PaneSide): string[] {
  return favoriteMap.value[sideFavoriteKey(side)] ?? [];
}

const leftFavorites = computed(() => favoritesOf("left"));
const rightFavorites = computed(() => favoritesOf("right"));

/** 工具栏星标态：活动栏当前目录是否已收藏（点亮即再次点击取消）。 */
const toolbarStarred = computed(() => favoritesOf(toolbarTarget.value.side).includes(paneDirPath(toolbarTarget.value.side)));

/** 收藏切换：target 缺省取该栏当前目录；空连接 id（宿主未就绪）不动。 */
function toggleFavorite(side: PaneSide, target?: string) {
  const key = sideFavoriteKey(side);
  const targetPath = target ?? paneDirPath(side);
  if (!key || !targetPath) return;
  const current = favoriteMap.value[key] ?? [];
  const next = current.includes(targetPath) ? current.filter((item) => item !== targetPath) : [...current, targetPath];
  const map = { ...favoriteMap.value };
  if (next.length) map[key] = next;
  else delete map[key];
  favoriteMap.value = map;
  persistFavorites(map);
}

/** 侧栏右键菜单的收藏态：决定「收藏 / 从收藏移除」文案与图标。 */
const sideMenuFavorited = computed(() => {
  const menu = sideMenu.value;
  return Boolean(menu && favoritesOf(menu.side).includes(menu.path));
});

/** 工具栏挂载入口：挂活动栏当前目录；本地 __local__ 栏没有远端可挂（禁用）。 */
// 挂载是桌面能力：web/docker 下 sidecar 不在用户本机，挂载无从谈起
// （mountStatus/mount 走的都是 sidecar 所在机器），入口整体隐藏。
const canUseMount = computed(() => canSaveLocal.value);
const canMountToolbar = computed(() => canUseMount.value && sideConnectionId(toolbarTarget.value.side) !== LOCAL_CONNECTION_ID);

function mountToolbarTarget() {
  if (!canMountToolbar.value) return;
  openMountDialog(paneDirPath(toolbarTarget.value.side), sideConnectionId(toolbarTarget.value.side) ?? connectionId.value);
}

// ---- 在 DBX 文件管理器中打开（filesystem-provider 交接）------------------------
// 沙箱工作台的浏览位置交接回宿主原生文件管理器：旧宿主没有 openFilesystem，
// 按 typeof 探测整体隐藏入口（对标 fileTransfer 的按需判空，零噪音降级）。
const canOpenInHost = computed(() => typeof window.dbxPlugin?.openFilesystem === "function");
// 交接目标 = 活动栏当前目录：本地 __local__ 栏本来就在用户文件管理器里，禁用。
const canOpenInHostToolbar = computed(() => sideConnectionId(toolbarTarget.value.side) !== LOCAL_CONNECTION_ID);

function openToolbarInHost() {
  const open = window.dbxPlugin?.openFilesystem;
  if (!open || !canOpenInHostToolbar.value) return;
  const side = toolbarTarget.value.side;
  const connId = sideConnectionId(side) ?? connectionId.value;
  // 路径段逐段 percent-encode（宿主按段解码）：空格/中文不会破坏段边界；
  // 根目录无段，落到 `rclone://<conn>/`（带尾斜杠的 authority 形态）。
  const segments = paneDirPath(side).split("/").filter(Boolean).map(encodeURIComponent);
  void open(FS_PROVIDER_ID, { uri: `rclone://${connId}/${segments.join("/")}` }).catch((cause: unknown) => {
    showNotice(t("operationFailed", { error: errorMessage(cause) }));
  });
}

// 双栏开关不持久化；两侧侧栏状态分别持久化，切换一侧不影响另一侧。
watch([sort, leftSideTab, rightSideTab, leftSideCollapsed, rightSideCollapsed], () => {
  // 合并进快照再整体写入：这里曾用"只含本组键的新对象"覆盖，抹掉
  // previewWin/settingsWin/settingsCategory 等其他键（跨键互踩 bug）。
  // 0.1.89 review H2：写盘一律「新鲜读取 + 显式补丁」——快照（{...prefs}）
  // 含的是挂载期旧值，FileTable/AuditPanel 经 RMW 写入的 columns/
  // auditActionFilter 会被这里整对象回写覆盖（用户列宽静默回滚）。
  Object.assign(prefs, {
    sort: sort.value,
    leftSideTab: leftSideTab.value,
    rightSideTab: rightSideTab.value,
    leftSideCollapsed: leftSideCollapsed.value,
    rightSideCollapsed: rightSideCollapsed.value,
  });
  saveUiPrefs({
    ...loadUiPrefs(),
    sort: sort.value,
    leftSideTab: leftSideTab.value,
    rightSideTab: rightSideTab.value,
    leftSideCollapsed: leftSideCollapsed.value,
    rightSideCollapsed: rightSideCollapsed.value,
  });
}, { deep: true });

// issue #90：侧栏宽度只在拖拽松手/双击重置时落盘（拖拽中每次 pointermove
// 写盘太浪费）。写盘沿用「新鲜读取 + 显式补丁」，避免覆盖并发写入的其他键。
function persistSidebarWidth() {
  sidebarWidth.value = clampSidebarWidth(sidebarWidth.value);
  saveUiPrefs({ ...loadUiPrefs(), sidebarWidth: sidebarWidth.value });
}

// tree tab 可见时目录树跟随本栏目录（issue #66）：目录变化沿路径链自动展开
// 定位；切到 tree tab / 从收起展开时同样立即定位。收起或非 tree tab 不跟随。
watch([path, leftSideTab, leftSideCollapsed], () => {
  if (leftSideTab.value === "tree" && !leftSideCollapsed.value) void followTreePath("left", path.value);
});
watch([rightPath, rightSideTab, rightSideCollapsed], () => {
  if (rightSideTab.value === "tree" && !rightSideCollapsed.value) void followTreePath("right", rightPath.value);
});

// 双栏切换：开启时左栏默认本地（quickPaths 到位后若仍在根目录则落到主目录，
// 对标 FileZilla/tiny-rdm 本地栏起点），右栏 quickPaths 随开启重取；关闭时
// 左栏回到当前连接根目录。
async function enterLocalPaneIfAtRoot() {
  const home = leftQuickPaths.value.find((item) => item.key === "home");
  if (home && path.value === "/") await loadDirectory(home.path).catch(() => undefined);
}

watch(dualPane, async (on) => {
  // 双栏开关改变左栏生效连接（单栏恒为宿主当前连接；双栏按左栏选择路由，
  // 「同连接」除外）：生效连接变化时整树重建（同 onLeftConnectionChange），
  // 否则 tree tab 继续展示上一数据源的缓存子树（远端桶/本地目录）。
  if (leftConnectionId.value) {
    treeGenerations.left += 1;
    leftTree.value = createTreeRoot("/", "/");
  }
  if (on) {
    // 两栏独立首载，远端不等待本地 quick paths 探测；右栏默认 tree
    // 不会触发 rightSideTab watcher（值没有发生变化），所以这里显式跟随定位。
    void loadRightDirectory().catch(() => undefined);
    if (rightSideTab.value === "tree") void followTreePath("right", paneDirPath("right"));
    await loadDirectory("/").catch(() => undefined);
    await loadQuickPaths("left");
    await enterLocalPaneIfAtRoot();
    void loadQuickPaths("right");
  } else {
    // 收起双栏时清掉右栏残留选择/焦点，避免工具栏与跨栏动作引用幽灵选中集。
    rightSelection.value = [];
    rightActivePath.value = "";
    await loadDirectory("/").catch(() => undefined);
    void loadQuickPaths("left");
  }
  // 整树重建后统一走跟随定位（与 onLeftConnectionChange/updateHostContext 同法）。
  if (leftSideTab.value === "tree") void followTreePath("left", paneDirPath("left"));
});
watch(targetConnectionId, () => {
  if (dualPane.value) void loadQuickPaths("right");
});

let noticeTimer = 0;
let errorTimer = 0;
let pollTimer = 0;
let pollingDisabled = false;
let unsubscribeEvent: (() => void) | undefined;
let unsubscribeBinary: (() => void) | undefined;
// X-P2/P3/P4 收敛：宿主环境订阅聚合句柄（shared/frontend/hostThemeRuntime）。
let unsubscribeEnvironment: (() => void) | undefined;
let unsubscribeInit: (() => void) | undefined;
let unsubscribeFileDrag: (() => void) | undefined;
let unsubscribeFileDrop: (() => void) | undefined;

/** 立即清掉当前横幅：行内报错出现时不让旧的成功提示同屏误导。 */
function hideNotice() {
  window.clearTimeout(noticeTimer);
  notice.value = "";
}

function showNotice(message: I18nInput) {
  notice.value = message;
  window.clearTimeout(noticeTimer);
  noticeTimer = window.setTimeout(() => (notice.value = ""), 4000);
}

/** 将文本写入宿主剪贴板；宿主桥缺失和写入失败都不能冒充复制成功。
 * failureNotice：复制子步骤失败但操作本体已生效时的兜底文案（如 serve URL、
 * 挂载网关地址——它们只存在于剪贴板里，失败提示必须把内容保留下来）。 */
async function writeClipboardText(text: string, successNotice: I18nInput, failureNotice?: I18nInput): Promise<boolean> {
  try {
    const clipboard = window.dbxPlugin?.clipboard;
    if (!clipboard) throw new Error(t("featureMissing"));
    await clipboard.writeText(text);
    showNotice(successNotice);
    return true;
  } catch (cause) {
    showNotice(failureNotice ?? t("operationFailed", { error: errorMessage(cause) }));
    return false;
  }
}

function showError(cause: unknown, side: PaneSide | "global" = "global", options: { persist?: boolean } = {}) {
  errorSide.value = side;
  notice.value = "";
  window.clearTimeout(noticeTimer);
  window.clearTimeout(errorTimer);
  // 组件 emit 的 key + 参数错误（CustomConfigEditor）：整条横幅存 I18nText 惰性求值。
  if (cause && typeof cause === "object" && "key" in (cause as Record<string, unknown>)) {
    error.value = { kind: "i18n", text: cause as I18nText };
  } else {
    const message = errorMessage(cause);
    if (isMethodMissing(cause)) {
      const method = cause instanceof Error && "method" in cause ? String((cause as { method?: string }).method) : "";
      error.value = { kind: "i18n", text: { key: "featureMissing", values: { method } }, detail: message };
    } else {
      // P2-1：已知错误类别映射七语文案；未知错误原文透传（横幅 title 保留原文）。
      // friendlyRaw 在渲染时重跑 friendlyError，横幅存活期间切 locale 内层同步跟随。
      error.value = { kind: "failure", detail: message, friendlyRaw: message };
    }
  }
  // 审计快赢#1：错误横幅 3s 自动消失来不及读完，延长到 8s；role=alert 保证
  // 屏幕阅读器即时播报（横幅条件渲染，插入即触发播报）。
  // persist：boot 恢复自愈窗口耗尽的落点（#144 同源）——恢复页凭据不可用时
  // 横幅不自动消失（8s 自动消失后用户面对空列表毫无信号），保留重试/关闭
  // 出口等宿主恢复；用户操作（点重试/关闭或后续成功加载清横幅）才移除。
  if (options.persist) return;
  errorTimer = window.setTimeout(() => (error.value = ""), 8000);
}

/** 错误横幅上的重试（④ UI 三态：错误可恢复）。P2-4：按出错栏位重放——
 * 左/右栏失败只重载该栏，全局错误（操作类）两栏都重载。
 * issue #68：重放命中「连接未注册」类失败时，先请宿主补连
 * （host.reopenConnection）再按原栏位原路径重试一次——sidecar 注册表为空时
 * 裸重发必然再败，手动重试必须接上同一条自愈链路。 */
async function retryAfterError() {
  error.value = "";
  const side = errorSide.value;
  const replay = async () => {
    if (side === "right") await loadRightDirectory();
    else if (side === "left") await loadDirectory();
    else {
      await loadDirectory();
      if (dualPane.value) await loadRightDirectory();
    }
  };
  try {
    await replay();
    return;
  } catch (cause) {
    // 其余错误维持原状（横幅已由 load 弹出）。
    if (!isConnectionNotReadyMessage(errorMessage(cause))) return;
  }
  const id = side === "global" ? connectionId.value : (sideConnectionId(side) ?? connectionId.value);
  if (!(await requestHostConnectionReopen(id))) return;
  try {
    await replay();
  } catch {
    /* banner already shows the error */
  }
}

/** 断连 pill 的归因：最后一次传输层失败发生在哪个连接上。双栏异连接时
 *  pill 是全局状态（任一栏 list 失败都置位），点击重连必须修真实坏掉的
 *  那条——只 reopen 主连接会修好没坏的一栏，坏着的一栏原地不动。 */
const pillFailedConnectionId = ref<string>();

/** 断连 pill 点击重连（FileToolbar）：与错误横幅重试同一条自愈链路——先请
 *  宿主补连（可能弹凭据框），随后重载双栏（无论补连成败：旧宿主缺 reopen
 *  方法时返回 false，直接重载由 load 弹出真实错误）。 */
async function reconnectFromToolbar() {
  const target = pillFailedConnectionId.value ?? connectionId.value;
  // 点击即翻「连接中」：pill 按钮此刻消失（disconnected 分支才渲染），
  // 自带 in-flight 反馈并拦掉重复点击；链路终点由 fetchListing 复位。
  connState.value = "connecting";
  try {
    if (await requestHostConnectionReopen(target)) error.value = "";
    pillFailedConnectionId.value = undefined;
    await loadDirectory().catch(() => undefined);
    if (dualPane.value) await loadRightDirectory().catch(() => undefined);
  } finally {
    // load 的 catch 被吞（.catch(() => undefined)）时没有别人复位 pill；
    // fetchListing 走到过则这里读到的已不是 connecting，不覆盖其结论。
    if (connState.value === "connecting") connState.value = "disconnected";
  }
}

// ---- host bridge ---------------------------------------------------------

async function waitForHostApi(timeoutMs = 8000) {
  const deadline = Date.now() + timeoutMs;
  while (!window.dbxPlugin && Date.now() < deadline) await new Promise((resolve) => setTimeout(resolve, 50));
  if (!window.dbxPlugin) throw new Error(t("hostApiUnavailable"));
  return window.dbxPlugin;
}

// 响应式外观：宿主令牌/规范色板解析结果，供 CodeMirror 编辑器等
// 组件消费（与 ssh sftp 编辑器同方案，ssh/lib/appearance 对齐）。
const appearance = ref(resolveAppearance());

// 颜色变量 → 宿主令牌名探测/回退循环收敛到 shared 单点（X-P4，kafka 策略为准）。
function applyAppearance(root: HTMLElement, next: DbxPluginAppearanceInput | null) {
  const resolved = resolveAppearance(next);
  appearance.value = resolved;
  applyAppearanceColorVars(root, resolved.colors);
  if (next?.colorScheme) root.dataset.theme = next.colorScheme;
  // 弹层背景按 DBX --popover 规范值（与 ldap/kafka/ssh 一致），Host API 1.0
  // 无 --color-popover 令牌时兜底；真实宿主由主题令牌桥直接下发。
  root.style.setProperty("--popover", DBX_POPOVER[resolved.colorScheme]);
}

function handleEvent(event: DbxPluginEvent) {
  // env（locale/theme）由 shared/frontend/hostThemeRuntime 的订阅分发；
  // 此处只做窄化排除，后端事件走下方 method 分派。
  if (event.type === "env") return;
  if (event.method === "files/remote-edit/state") {
    // 打开方式（远程编辑）会话状态：opened/synced 顶部提示，error 错误条；
    // modified = ask 回传策略的保存待决议（排队弹三档确认）。
    const state = event.params as { remotePath?: string; state?: string; error?: string; key?: string };
    const name = state.remotePath ? baseName(state.remotePath) : "";
    if (state.state === "opened") showNotice(t("remoteEditOpened", { name }));
    else if (state.state === "synced") showNotice(t("remoteEditSynced", { name }));
    else if (state.state === "modified") {
      const key = state.key ?? "";
      if (key && !watchModifiedQueue.value.some((row) => row.key === key)) {
        watchModifiedQueue.value = [...watchModifiedQueue.value, { key, name }];
      }
    } else if (state.state === "error") showError(new Error(t("remoteEditFailed", { error: state.error ?? "" })));
    return;
  }
  if (event.method === "files/list/chunk") {
    // 流式目录列表分块（files/listStream P1）：按 requestId 路由到对应栏的
    // 在途会话；认领不到的帧（ack 未登记——真实宿主桥里事件可能先于 RPC
    // 应答写入）进预缓冲，ack 登记后原序重放；迟到/重复帧由会话拒绝。
    const chunk = event.params as unknown as ListStreamChunk;
    const session = leftStream && leftStream.requestId === chunk.requestId ? leftStream
      : rightStream && rightStream.requestId === chunk.requestId ? rightStream
      : null;
    if (session) session.handleChunk(chunk);
    else pendingChunks.push(chunk);
    return;
  }
  if (event.method === "files/schedule/changed") {
    // 任务快照整体替换（sidecar 是唯一权威）；运行历史低频补拉。
    const payload = event.params as { tasks?: ScheduleTask[] };
    scheduleTasks.value = payload.tasks ?? [];
    void schedulesApi
      .history(undefined, 200)
      .then((res) => {
        scheduleRuns.value = res.runs ?? [];
      })
      .catch(() => undefined);
    return;
  }
  if (event.method === "files/schedule/run") {
    const payload = event.params as { run?: ScheduleRun };
    if (payload.run) {
      upsertScheduleRun(payload.run);
      surfaceScheduleRunOutcome(payload.run);
    }
    return;
  }
  if (event.method === "files/chmod/warning") {
    // issue #97：上传/建目录已成功，只是权限继承失败——给出可操作提示，
    // 不把传输标成失败。
    const params = event.params as { message?: string } | undefined;
    showError({
      key: "chmodWarning",
      // issue #97 FTP 段：后端的引擎/服务器 gap 标记经 friendlyError 映射成
      // 七语文案；未知失败原文透传。
      values: { error: friendlyError(params?.message ?? "", t) },
    });
    return;
  }
  if (event.method === "files/transfer/progress") {
    const progress = event.params as Parameters<typeof tracker.onProgress>[0];
    const job = tracker.onProgress(progress);
    // 失败事件必须给出全局错误条；部分宿主只返回 failed 状态而不带 error，
    // 仍给出可操作的兜底提示，避免移动失败时只在传输面板里静默结束。
    if (progress.state === "failed") showError(progress.error ? new Error(progress.error) : { key: "transferFailed" });
    // P-FILES ①b：transport=job 的 copy/move/rename 在终态后自动刷新目录。
    if (job && awaitingRefresh.has(job.jobId) && !isActive(job.state)) settleAwaitedRefresh(job);
  }
}

/** 终态结算（进度事件与 5s 轮询两条路径共用）：目录补拉 + 树同步 + 审计刷新。
 * 事件丢失（sidecar/宿主重启窗口）时由轮询兜底结算——否则 awaitingRefresh
 * 既不补拉目录也永不清理（L2 悬挂）。 */
function settleAwaitedRefresh(job: TransferJob): void {
  awaitingRefresh.delete(job.jobId);
  // 失败/取消时不要用一次成功的目录刷新把错误条清掉；只有真正完成
  // 的 copy/move/rename 才需要同步两侧目录。
  if (job.state === "completed") {
    // 用户导航在途时让位：自动补拉会取到更新的序号令牌，把用户在途
    // 导航的响应判为过期丢弃，视图被无声拉回旧目录（0.1.89 review）。
    if (!loading.value) void loadDirectory().catch(() => undefined);
    if (dualPane.value && !rightLoading.value) void loadRightDirectory().catch(() => undefined);
    // 传输/改名可能落在任一侧目录：两侧树都同步（不可见侧零网络标 stale）。
    syncTreeAfterMutation("left");
    syncTreeAfterMutation("right");
  }
  refreshAuditPanel();
}

// -- MCP UI intent 通道（M2，shared/frontend/uiIntent 公共层） -----------------
// sidecar 的 files_ui_focus / files_ui_search / files_ui_select 生成 intentId
// 后经 `files/ui/intent` 事件下发（files/backend/src/mcp.rs 为行为权威）；
// 本节落 UI（面板切换 / 填 path 触发既有导航 / 按 path 定位高亮）并回报
// `files/ui/state/report`；关键动作后另发无 intentId 的快照型 report。

const INTENT_CELL_WIDTH = 120;

/** 当前工作台面板（快照/摘要用）：设置弹窗 > dock 页签 > 主区 browse。 */
function currentIntentPanel(): string {
  if (settingsOpen.value) return "settings";
  return dockOpen.value ? dockTab.value : "browse";
}

/** 每 cell 截 120 字符（与 sidecar digest 的 cellWidth 默认一致）；非字符串原样。 */
function truncateIntentCell(value: unknown): unknown {
  if (typeof value !== "string") return value;
  return [...value].length > INTENT_CELL_WIDTH ? `${[...value].slice(0, INTENT_CELL_WIDTH).join("")}…` : value;
}

/** summary 行（前 5 行）：path 是定位字段不截断，其余 cell 截 120。 */
function intentRowOf(entry: FileEntry) {
  return { path: entry.path, name: truncateIntentCell(entry.name), kind: entry.kind, size: entry.size, modifiedAt: truncateIntentCell(entry.modifiedAt) };
}

/** intent 摘要：count + 前 5 行（形状对齐 files/docs/MCP.zh-CN.md report 段）。 */
function summarizeListing(): UiIntentSummary {
  const rows = sortedEntries.value.slice(0, 5).map(intentRowOf);
  return { panel: currentIntentPanel(), count: entries.value.length, rows, ...(rows[0] ? { anchor: rows[0].path } : {}) };
}

/** 快照型 report：当前面板、path、结果计数、选中项 path（设计 §1「UI 快照」，
 * `files_ui_state` 不带 intentId 时返回）。回报失败由公共层静默收敛。
 * anchor 出口反解为裸 path（selection 元素是 kind+path 身份 key，issue #82）。 */
function reportPaneSnapshot(side: PaneSide) {
  const left = side === "left";
  const sel = left ? selection.value : rightSelection.value;
  uiIntent.reportSnapshot({
    panel: currentIntentPanel(),
    path: left ? path.value : rightPath.value,
    count: (left ? entries.value : rightEntries.value).length,
    ...(sel.length ? { anchor: pathFromEntryKey(sel[0]) } : {}),
  });
}

const uiIntentHandlers = {
  focus: async (params: Record<string, unknown>): Promise<UiIntentOutcome> => {
    const panel = String(params.panel ?? "");
    if (panel === "browse") {
      // 主区常驻：收起 dock 并关掉遮挡弹层，让浏览面可见（ldap 同语义）。
      dockOpen.value = false;
      previewPath.value = null;
      uiIntent.reportSnapshot({ panel: "browse", path: path.value, count: entries.value.length });
      return { status: "applied", summary: { panel } };
    }
    if (panel === "transfers" || panel === "audit" || panel === "stats") {
      dockOpen.value = true;
      dockTab.value = panel;
      if (panel === "audit") auditRef.value?.refresh();
      uiIntent.reportSnapshot({ panel });
      return { status: "applied", summary: { panel } };
    }
    if (panel === "settings") {
      // 设置已是独立弹窗：关掉 dock 让位，弹窗按 intent 面板打开。
      dockOpen.value = false;
      openSettings("downloads");
      uiIntent.reportSnapshot({ panel });
      return { status: "applied", summary: { panel } };
    }
    return { status: "rejected", reason: t("intent.unknownPanel") };
  },
  search: async (params: Record<string, unknown>): Promise<UiIntentOutcome> => {
    const target = String(params.path ?? "").trim();
    if (!target) return { status: "rejected", reason: "path is required" };
    if (loading.value) return { status: "rejected", reason: "directory listing is busy" };
    // 复用既有导航管线（loadDirectory → files/list）：PathField 随 path 变化
    // 同步展示，结果留在 UI，用户可继续操作/返回——条件可视可撤销。
    markActiveSide("left");
    try {
      await loadDirectory(target);
    } catch (cause) {
      return { status: "rejected", reason: errorMessage(cause) };
    }
    showNotice(t("intent.applied"));
    return { status: "applied", summary: summarizeListing() };
  },
  select: async (params: Record<string, unknown>): Promise<UiIntentOutcome> => {
    const target = String(params.path ?? "").trim();
    if (!target) return { status: "rejected", reason: "path is required" };
    const leftRow = sortedEntries.value.find((entry) => entry.path === target);
    const rightRow = dualPane.value ? rightSorted.value.find((entry) => entry.path === target) : undefined;
    const row = leftRow ?? rightRow;
    if (!row) return { status: "rejected", reason: t("intent.selectMissing") };
    // FileTable 按 selection/activePath 高亮命中行；快照上报由 setPaneSelection 承接。
    const side: PaneSide = leftRow ? "left" : "right";
    // issue #82：selection 元素是条目身份 key（kind+path）。
    setPaneSelection(side, [entryKey(row)]);
    setPaneActivePath(side, target);
    return { status: "applied", summary: { count: 1, anchor: target, rows: [intentRowOf(row)] } };
  },
};

const uiIntent = useUiIntent("files", uiIntentHandlers);

interface DownloadChunk {
  offset: number;
  data: Uint8Array;
}

interface FrameWaiter {
  offset: number;
  resolve: (chunk: DownloadChunk) => void;
  reject: (cause: Error) => void;
  timer: number;
}

const frameQueue = new Map<string, DownloadChunk[]>();
const frameQueueBytes = new Map<string, number>();
const frameWaiters = new Map<string, FrameWaiter[]>();
/** 单通道排队帧的字节上限：sidecar 泵快于消费方（逐帧 IPC/落盘）时，
 * 无上限的积压会把 webview 内存顶到接近文件体积。超限即判该通道溢出、
 * 立刻以错误掐断下载（fail-fast），不静默吞帧制造必然的超时。 */
const FRAME_QUEUE_MAX_BYTES = 64 * 1024 * 1024;
/** 上传在途未确认字节窗口（与下载帧队列上限同量级，M-7）：sendBinary
 * 即发即忘，超限即暂停泵，以 sidecar 权威进度为信用（见上传泵内注释）。 */
const UPLOAD_INFLIGHT_WINDOW_BYTES = 64 * 1024 * 1024;
const UPLOAD_BACKPRESSURE_POLL_MS = 100;
/** 上传背压等待的有界 deadline（B2）：桥断死时 sidecar 进度事件永不推进，
 * 信用窗口不会自行打开——无界等待让泵在「进度冻结但任务常驻 running」里
 * 无限空转。15min 依据：窗口 64 MiB 须在最慢可接受远端链路下排空（约
 * 100 KiB/s 写入下限 ≈ 11 min），取 15min 留余量，仍早于 upload/finish 的
 * 30min 超时，死桥任务先落终态；deadline 每分片重置，健康慢链路的窗口
 * 排空远快于此。超时抛错走既有失败路径：catch 置 failed + files/transfer/
 * cancel（与手动取消同语义）；错误文案含 "timed out"，friendlyError 映射为
 * errNetwork 七语文案、isTransportFailure 把 pill 归为断连。 */
const UPLOAD_BACKPRESSURE_DEADLINE_MS = 15 * 60 * 1000;
const frameOverflow = new Set<string>();
/** 已释放（取消/完成）的下载通道：sidecar 在处理 cancel 前仍在推的帧
 * 直接丢弃——无 waiter 的迟到帧会逐帧重建 queue 且永远无人消费。
 * 墓碑带时间戳并在每次释放时清扫（L1）：通道名每次下载唯一，旧墓碑
 * 不会有新帧命中，60s 后留着只是缓慢增长。 */
const releasedChannels = new Map<string, number>();
const RELEASED_CHANNEL_TOMBSTONE_MS = 60_000;

function sweepReleasedChannels(now: number): void {
  for (const [channel, releasedAt] of releasedChannels) {
    if (now - releasedAt > RELEASED_CHANNEL_TOMBSTONE_MS) releasedChannels.delete(channel);
  }
}

function handleBinary(event: DbxPluginBinaryEvent) {
  if (!event.channel.startsWith("files/download/")) return;
  if (releasedChannels.has(event.channel)) return;
  // 溢出通道的迟到帧不再重新播种队列：溢出即判死，等下载循环的 finally
  // 走 releaseFrames；继续入队只会让字节计数器从零重新膨胀一轮。
  if (frameOverflow.has(event.channel)) return;
  const data = bridgeBinaryBytes(event, window.dbxPlugin.decodeBase64);
  if (data.byteLength < 8) return;
  const offset = Number(new DataView(data.buffer, data.byteOffset, 8).getBigUint64(0, false));
  const chunk: DownloadChunk = { offset, data: data.slice(8) };
  const waiters = frameWaiters.get(event.channel);
  if (waiters?.length) {
    const waiter = waiters.shift()!;
    waiter.resolve(chunk);
    return;
  }
  const queue = frameQueue.get(event.channel) ?? [];
  queue.push(chunk);
  const queuedBytes = (frameQueueBytes.get(event.channel) ?? 0) + chunk.data.byteLength;
  if (queuedBytes > FRAME_QUEUE_MAX_BYTES) {
    frameQueue.delete(event.channel);
    frameQueueBytes.delete(event.channel);
    frameOverflow.add(event.channel);
    const pending = frameWaiters.get(event.channel);
    if (pending) {
      for (const waiter of pending) waiter.reject(new Error("download frame queue overflow"));
      frameWaiters.delete(event.channel);
    }
    return;
  }
  frameQueue.set(event.channel, queue);
  frameQueueBytes.set(event.channel, queuedBytes);
}

function waitForFrame(channel: string, offset: number, timeoutMs = 30_000): Promise<DownloadChunk> {
  if (frameOverflow.has(channel)) {
    return Promise.reject(new Error("download frame queue overflow"));
  }
  const queued = frameQueue.get(channel);
  if (queued?.length) {
    const index = queued.findIndex((chunk) => chunk.offset === offset);
    if (index >= 0) {
      const chunk = queued.splice(index, 1)[0];
      if (queued.length) frameQueueBytes.set(channel, Math.max(0, (frameQueueBytes.get(channel) ?? 0) - chunk.data.byteLength));
      else {
        frameQueue.delete(channel);
        frameQueueBytes.delete(channel);
      }
      return Promise.resolve(chunk);
    }
  }
  return new Promise((resolve, reject) => {
    const waiter: FrameWaiter = {
      offset,
      resolve: (chunk) => {
        window.clearTimeout(waiter.timer);
        resolve(chunk);
      },
      reject: (cause) => {
        window.clearTimeout(waiter.timer);
        reject(cause);
      },
      timer: 0,
    };
    waiter.timer = window.setTimeout(() => {
      const pending = frameWaiters.get(channel) ?? [];
      const position = pending.findIndex((entry) => entry.offset === offset);
      if (position >= 0) pending.splice(position, 1);
      reject(new Error(`download frame timeout at offset ${offset}`));
    }, timeoutMs);
    const waiters = frameWaiters.get(channel) ?? [];
    waiters.push(waiter);
    frameWaiters.set(channel, waiters);
  });
}

function releaseFrames(channel: string) {
  sweepReleasedChannels(Date.now());
  releasedChannels.set(channel, Date.now());
  frameQueue.delete(channel);
  frameQueueBytes.delete(channel);
  frameOverflow.delete(channel);
  const waiters = frameWaiters.get(channel);
  if (waiters) {
    for (const waiter of waiters) waiter.reject(new Error("download channel released"));
    frameWaiters.delete(channel);
  }
}

// ---- directory -----------------------------------------------------------

async function fetchListing(target: string, explicitConnectionId?: string, options?: { pill?: boolean }): Promise<{ entries: FileEntry[]; truncated: boolean }> {
  const version = hostContextVersion;
  const params: Record<string, unknown> = { path: target };
  if (explicitConnectionId) params.connectionId = explicitConnectionId;
  // 连接状态 pill：任一非本地栏的 files/list 都反映存储连接健康度（本地
  // __local__ 恒可用，不代表连接）；主连接 id 在部分宿主/mock 的 context
  // 里缺失，无法按 id 精确归因，按"非本地"判定。树懒加载/跨栏冲突预检/
  // 上传预检等后台用途传 pill:false——它们复用取数但不该把 pill 反复闪成
  // 「连接中」，主列表浏览（streamListing 回落路径）维持默认反馈。
  const trackPill = options?.pill !== false;
  const hitsHost = trackPill && explicitConnectionId !== LOCAL_CONNECTION_ID;
  if (hitsHost) connState.value = "connecting";
  try {
    // truncated（issue #49）：rclone rc 无服务端分页，后端对非递归浏览在
    // 排序后封顶截断并显式标记；mock/旧宿主缺省视为未截断。
    const result = await call<{ entries: FileEntry[]; displayCharset?: string; truncated?: boolean }>("files/list", params);
    if (hitsHost && version === hostContextVersion) {
      connState.value = "connected";
      pillFailedConnectionId.value = undefined;
    }
    // FTP 显示解码（issue #32）：仅附加 displayName 供渲染；name/path 保持
    // 原始转义形式，所有操作语义不变。
    const charset = result.displayCharset ?? "";
    if (charset) displayCharsetByConnection.set(explicitConnectionId ?? connectionId.value, charset);
    return {
      entries: normalizeEntries(result.entries ?? []).map((entry) => withDisplayName(entry, charset)),
      truncated: result.truncated ?? false,
    };
  } catch (cause) {
    // P2-3：pill 与单次业务失败解耦——仅网络/传输层失败置「已断开」；业务错误
    // （NotFound、权限、参数类）说明 sidecar 应答了连接，置「已连接」而非断开，
    // 也避免失败期间停留在「连接中」抖动。
    if (hitsHost && version === hostContextVersion) {
      const failed = isTransportFailure(errorMessage(cause));
      connState.value = failed ? "disconnected" : "connected";
      // 归因到实际失败的连接，供断连 pill 的重连精确定位。
      if (failed) pillFailedConnectionId.value = explicitConnectionId ?? connectionId.value;
    }
    throw cause;
  }
}

// ---- 流式目录列表（files/listStream P1 前端）--------------------------------
// 主列表浏览（loadDirectory/loadRightDirectory）从一次性 files/list 切换为
// listStream 会话：ack 登记 requestId，chunk 事件分批累加（到达顺序渲染），
// done 帧一次性交付；ack 失败（旧 sidecar 方法缺失 / listing busy: / disabled
// 等任何错误）无缝回落 files/list（现行为），UI 无感。树展开（expandTreeNode）、
// findTargetConflicts 等内部调用仍走 fetchListing（files/list，需要完整结果）。

// 每栏当前在途的流式会话句柄（handleEvent 按 requestId 路由事件帧；下一次
// 导航经 abandonStream 弃置并 best-effort 取消）。
let leftStream: ListStreamBrowse | null = null;
let rightStream: ListStreamBrowse | null = null;

// ack 前到达帧的预缓冲：真实宿主桥里 chunk 事件可能先于 RPC 应答写入（快
// 路径 done 帧尤甚），先缓冲再在 ack 登记后原序重放，否则会话永久悬挂。
const pendingChunks = createChunkHoldback();

/** 结束该栏在途流式会话：best-effort files/listCancel（不 await）+ 丢弃后续帧。 */
function abandonStream(side: PaneSide) {
  const session = side === "left" ? leftStream : rightStream;
  if (!session || session.finished) return;
  const requestId = session.abandon();
  cancelStreamRequest(requestId);
  if (requestId) pendingChunks.drop(requestId);
}

/** best-effort 取消（协议契约：files/listCancel 不 await，失败静默收敛）。 */
function cancelStreamRequest(requestId: string | null) {
  if (!requestId) return;
  void call("files/listCancel", { requestId }).catch(() => undefined);
}

interface StreamBrowseHooks {
  /** 每个有效 chunk 落地后的到达顺序累加数组（App 直接渲染进该栏 entries）。 */
  onChunk: (entries: FileEntry[]) => void;
}

/**
 * 主列表流式浏览：files/listStream 会话；ack 失败无缝回落 files/list。
 * resolve 于 done 帧 / 失败帧 / 会话被弃置（stale:true，调用方按导航 token 丢弃）。
 */
/** ack 等待上限：真实桥 ack 丢失时放弃会话回落 files/list，避免结果永久悬挂。 */
const STREAM_ACK_TIMEOUT_MS = 10_000;

async function streamListing(side: PaneSide, target: string, explicitConnectionId: string | undefined, hooks: StreamBrowseHooks): Promise<ListStreamResult> {
  const version = hostContextVersion;
  const params: Record<string, unknown> = { path: target };
  if (explicitConnectionId) params.connectionId = explicitConnectionId;
  // 连接状态 pill 与 fetchListing 同语义：非本地栏的应答反映存储连接健康度。
  const hitsHost = explicitConnectionId !== LOCAL_CONNECTION_ID;
  const session = createListStreamBrowse({
    // chunk 装饰与 fetchListing 完全一致：normalize（dir→directory）+ FTP
    // 显示解码（issue #32，charset 取自 ack；name/path 保持原始形式）。
    decorate: (list, charset) => normalizeEntries(list).map((entry) => withDisplayName(entry, charset)),
    onAck: (ack) => {
      if (hitsHost && version === hostContextVersion) connState.value = "connected";
      const charset = ack.displayCharset ?? "";
      if (charset) displayCharsetByConnection.set(explicitConnectionId ?? connectionId.value, charset);
    },
    onChunk: (partial) => hooks.onChunk(partial),
  });
  if (side === "left") leftStream = session;
  else rightStream = session;
  let ack: ListStreamAck;
  try {
    ack = await new Promise<ListStreamAck>((resolve, reject) => {
      const timer = window.setTimeout(() => reject(new Error("files/listStream ack timeout")), STREAM_ACK_TIMEOUT_MS);
      call<ListStreamAck>("files/listStream", params).then(
        (value) => { window.clearTimeout(timer); resolve(value); },
        (cause) => { window.clearTimeout(timer); reject(cause); },
      );
    });
  } catch {
    // ack 失败（任何错误/超时）：无缝回落 files/list（现行为），UI 无感。
    // 会话尚未登记 requestId，无可取消对象，直接弃置以结束等待。
    session.abandon();
    const fallback = await fetchListing(target, explicitConnectionId);
    return { entries: fallback.entries, failed: false, truncated: fallback.truncated };
  }
  if (session.register(ack)) {
    // 重放 ack 前到达的暂存帧（原序；handleChunk 的 seq 单调检查兜住乱序）。
    for (const frame of pendingChunks.drain(ack.requestId)) session.handleChunk(frame);
  } else {
    // ack 晚于新导航（token 已失效）：best-effort 取消，结果由 token 检查丢弃。
    cancelStreamRequest(ack.requestId);
  }
  return await session.result;
}

async function loadDirectory(target?: string) {
  const next = target ?? path.value;
  const token = leftNav.next();
  // 上一次流式会话仍在途中：best-effort listCancel 并结束其等待（晚到结果
  // 会被下方 token 检查丢弃，不覆盖新导航）。
  abandonStream("left");
  loading.value = true;
  listingFailed.value = false;
  // 流式标志一并复位：上一次导航流式中段置 true 后，本次若走回落且失败，
  // catch 路径不经过成功赋值，旧标志会让新目录按到达顺序渲染（m1）。
  leftStreaming.value = false;
  try {
    const { entries: list, failed, errorMessage: streamError, partialCount, truncated, stale } = await streamListing("left", next, sideConnectionId("left"), {
      onChunk: (partial) => {
        // 流式渲染：首个 chunk 到达即让骨架屏让位（footer 条目数随 chunk 实时
        // 增长），streaming 期间 sortedEntries 按到达顺序展示。
        if (!leftNav.isCurrent(token)) return;
        leftStreaming.value = true;
        loading.value = false;
        entries.value = partial;
      },
    });
    // 晚到的过期会话：面包屑/列表/选中态保持最新导航的结果。
    if (!leftNav.isCurrent(token)) return;
    leftStreaming.value = false;
    if (stale) {
      // token 仍当前却收到弃置结算 = 看守断链清理（新导航弃置时 token 已过期，
      // 走上方早退）：帧通道已死，已到条目不足以呈现为完整目录——落失败横幅
      // 并交还控制权；loading 由 finally 复位，onRecover 的重拉不再被让位挡住。
      listingFailed.value = true;
      entries.value = list;
      entriesTruncated.value = false;
      path.value = next;
      selection.value = [];
      activePath.value = "";
      showError({ key: "listingInterrupted" }, "left");
      return;
    }
    if (failed) {
      // 失败帧：保留已到条目（可能为空）+ listingFailed 错误横幅路径；
      // 文案经 ListStreamPartialError 体现「已加载 N 项后失败」。
      entries.value = list;
      entriesTruncated.value = false;
      path.value = next;
      selection.value = [];
      activePath.value = "";
      throw new ListStreamPartialError(streamError ?? "listing failed", partialCount ?? list.length);
    }
    entries.value = list;
    entriesTruncated.value = truncated ?? false;
    path.value = next;
    selection.value = [];
    activePath.value = "";
    error.value = "";
    // 大目录提示（第 3 轮）：listStream 的 done 帧条目数达阈值时仍提示
    // （回落 files/list 时既有 truncated 提示优先于大目录提示，语义不变）。
    if (entriesTruncated.value) showNotice(t("directoryTruncated", { count: list.length }));
    else if (isLargeDirectory(entries.value.length)) showNotice(t("largeDirectory", { count: entries.value.length }));
    // 导航完成后的快照型 report（含 intent search 触发的导航）。
    reportPaneSnapshot("left");
  } catch (cause) {
    // 过期请求的失败同样不打扰新目录（横幅不闪旧导航的错误）。
    if (!leftNav.isCurrent(token)) return;
    listingFailed.value = true;
    entriesTruncated.value = false;
    selection.value = [];
    activePath.value = "";
    if (cause instanceof ListStreamPartialError) {
      showError({ key: "partialListFailed", values: { count: cause.count } }, "left");
    } else {
      showError(cause, "left");
    }
    throw cause;
  } finally {
    // loading 由最新一次请求收尾（过期请求不抢着关，避免闪烁）。
    if (leftNav.isCurrent(token)) loading.value = false;
  }
}

async function loadRightDirectory(target?: string) {
  const next = target ?? rightPath.value;
  const token = rightNav.next();
  abandonStream("right");
  rightLoading.value = true;
  rightListingFailed.value = false;
  // 与左栏一致（m1）：catch 路径不经过流式标志的成功赋值，需在导航起点复位。
  rightStreaming.value = false;
  try {
    const { entries: list, failed, errorMessage: streamError, partialCount, truncated, stale } = await streamListing("right", next, targetConnectionId.value || undefined, {
      onChunk: (partial) => {
        if (!rightNav.isCurrent(token)) return;
        rightStreaming.value = true;
        rightLoading.value = false;
        rightEntries.value = partial;
      },
    });
    if (!rightNav.isCurrent(token)) return;
    rightStreaming.value = false;
    if (stale) {
      // 与左栏同语义：看守断链弃置（token 仍当前）落失败横幅，loading 由
      // finally 复位，onRecover 的重拉不再被「在途导航让位」挡住。
      rightListingFailed.value = true;
      rightEntries.value = list;
      rightEntriesTruncated.value = false;
      rightPath.value = next;
      rightSelection.value = [];
      rightActivePath.value = "";
      showError({ key: "listingInterrupted" }, "right");
      return;
    }
    if (failed) {
      rightEntries.value = list;
      rightEntriesTruncated.value = false;
      rightPath.value = next;
      rightSelection.value = [];
      rightActivePath.value = "";
      throw new ListStreamPartialError(streamError ?? "listing failed", partialCount ?? list.length);
    }
    rightEntries.value = list;
    rightEntriesTruncated.value = truncated ?? false;
    rightPath.value = next;
    rightSelection.value = [];
    rightActivePath.value = "";
    if (rightEntriesTruncated.value) showNotice(t("directoryTruncated", { count: list.length }));
    else if (isLargeDirectory(rightEntries.value.length)) showNotice(t("largeDirectory", { count: rightEntries.value.length }));
    reportPaneSnapshot("right");
  } catch (cause) {
    if (!rightNav.isCurrent(token)) return;
    rightListingFailed.value = true;
    rightEntriesTruncated.value = false;
    rightSelection.value = [];
    rightActivePath.value = "";
    if (cause instanceof ListStreamPartialError) {
      showError({ key: "partialListFailed", values: { count: cause.count } }, "right");
    } else {
      showError(cause, "right");
    }
    throw cause;
  } finally {
    if (rightNav.isCurrent(token)) rightLoading.value = false;
  }
}

async function refreshDirectory() {
  try {
    await loadDirectory();
    // 大目录时 loadDirectory 已给出 largeDirectory 提示，避免被 refreshed 覆盖。
    if (!isLargeDirectory(entries.value.length)) showNotice(t("refreshed"));
  } catch {
    /* banner already shows the error */
  }
}

async function refreshRightDirectory() {
  try {
    await loadRightDirectory();
    if (!isLargeDirectory(rightEntries.value.length)) showNotice(t("refreshed"));
  } catch {
    /* banner already shows the error */
  }
}

function openPreview(target: string, side: PaneSide = "left") {
  // 文件概览弹窗：固化为来源栏连接快照；不再切右栏 Tab/强制开双栏，
  // 弹窗期间两侧栏保持各自连接面可继续导航。
  previewPath.value = target;
  previewConnectionId.value = sideConnectionId(side) ?? connectionId.value;
  previewSide.value = side;
  previewMinimized.value = false;
}

// 审计#7：预览弹窗 dialog 化——Esc/遮罩/关闭钮此前会静默丢弃 CodeMirror
// 未保存草稿。关闭统一走 closePreview：脏草稿（editing 且内容已改）先弹
// 丢弃确认，确认后才真正关闭；干净态维持原直关行为。
const previewRef = ref<InstanceType<typeof PreviewPane>>();
const previewDiscardOpen = ref(false);
const previewOverlayEl = ref<HTMLElement>();
const previewTitle = computed(() => (previewPath.value ? baseName(previewPath.value) : ""));

// 对标 rclone-dashboard media-preview-overlay：浮窗可拖拽缩放（右下角握把，
// 尺寸记忆进 prefs），可最小化成右下角悬浮 pill（面板保持挂载，编辑草稿不丢）。
const previewMinimized = ref(false);
const previewWin = ref<PreviewWin | undefined>(prefs.previewWin);
const previewPanelStyle = computed(() => {
  if (!previewWin.value) return undefined;
  return {
    "--preview-w": `${previewWin.value.width}px`,
    "--preview-h": `${previewWin.value.height}px`,
  };
});
let previewGripActive = false;

function clampPreviewSize(width: number, height: number): PreviewWin {
  const maxWidth = Math.max(PREVIEW_MIN.width, window.innerWidth - 40);
  const maxHeight = Math.max(PREVIEW_MIN.height, window.innerHeight - 40);
  return {
    width: Math.min(maxWidth, Math.max(PREVIEW_MIN.width, Math.round(width))),
    height: Math.min(maxHeight, Math.max(PREVIEW_MIN.height, Math.round(height))),
  };
}

function onPreviewGripPointerdown(event: PointerEvent) {
  const start = { x: event.clientX, y: event.clientY, width: previewWin.value?.width ?? 0, height: previewWin.value?.height ?? 0 };
  const overlay = previewOverlayEl.value;
  const panel = overlay?.querySelector<HTMLElement>(".wb-preview");
  if (!panel) return;
  if (!previewWin.value) {
    const rect = panel.getBoundingClientRect();
    start.width = rect.width;
    start.height = rect.height;
  }
  previewGripActive = true;
  (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
  const onMove = (move: PointerEvent) => {
    if (!previewGripActive) return;
    previewWin.value = clampPreviewSize(start.width + (move.clientX - start.x) * 2, start.height + (move.clientY - start.y) * 2);
  };
  const onUp = () => {
    previewGripActive = false;
    window.removeEventListener("pointermove", onMove);
    window.removeEventListener("pointerup", onUp);
    window.removeEventListener("pointercancel", onCancel);
    if (previewWin.value) {
      prefs.previewWin = previewWin.value;
      saveUiPrefs({ ...loadUiPrefs(), previewWin: previewWin.value });
    }
  };
  // 同 settings grip：pointercancel 收尾（0.1.81 扫描）。
  const onCancel = () => onUp();
  window.addEventListener("pointermove", onMove);
  window.addEventListener("pointerup", onUp);
  window.addEventListener("pointercancel", onCancel);
}

function minimizePreview() {
  previewMinimized.value = true;
  void nextTick(() => document.querySelector<HTMLElement>(".wb-preview-pill")?.focus());
}

function restorePreview() {
  previewMinimized.value = false;
  void nextTick(() => previewOverlayEl.value?.focus());
}

function closePreview() {
  if (previewRef.value?.isDirty) {
    previewDiscardOpen.value = true;
    return;
  }
  const side = previewSide.value;
  previewPath.value = null;
  previewMinimized.value = false;
  // 关闭后把焦点确定性归还所属栏列表容器：PreviewPane 卸载时的 returnFocusTo
  // 是打开瞬间捕获的 activeElement，经右键菜单等触发元素已随菜单卸载的路径打开
  // 时捕获到 body，归还落空——Esc 关闭后焦点悬空，紧随的双击存在首击被吞、
  // dblclick 判定失效的窗口。这里等 overlay 卸载完成后按来源栏 data-pane-id 找回
  // 列表容器（viewport tabindex=0，键盘 Enter/方向键链路随之恢复）。
  void nextTick(() => {
    document.querySelector<HTMLElement>(`.wb-file-scroll[data-pane-id="${side}"]`)?.focus();
  });
}

/** 删除/重命名命中预览目标时关闭预览：浮窗继续展示已不存在的路径，随后
 *  的预览内下载/保存只会以 NotFound 收场。走 closePreview 的脏草稿守卫
 *  （未保存草稿先弹丢弃确认，与 context 切换同一语义）。 */
function invalidatePreviewIfAffected(side: PaneSide, paths: string[]) {
  if (!previewPath.value || previewSide.value !== side) return;
  if (!paths.includes(previewPath.value)) return;
  closePreview();
}

/** 焦点陷阱：Tab 在预览内循环（同 ConfirmDialog 实现）；defaultPrevented
 * （CodeMirror 已消费 Tab 缩进）时由 a11y 层跳过，不与编辑器键位冲突。
 * 最小化态面板隐藏，陷阱不参与（焦点落在悬浮 pill 上）。 */
function onPreviewTabKeydown(event: KeyboardEvent) {
  if (previewMinimized.value) return;
  trapTabKey(event, previewOverlayEl.value);
}

async function openEntry(entry: FileEntry, side: PaneSide = "left") {
  if (entry.kind === "directory") {
    try {
      if (side === "left") await loadDirectory(entry.path);
      else await loadRightDirectory(entry.path);
    } catch {
      /* keep current listing */
    }
    return;
  }
  openPreview(entry.path, side);
}

function toggleSort(side: PaneSide, column: SortColumn) {
  if (side === "right") rightSort.value = toggleSortState(rightSort.value, column);
  else sort.value = toggleSortState(sort.value, column);
}

async function loadCapabilities() {
  const version = hostContextVersion;
  capabilitiesLoading.value = true;
  try {
    const result = await call<FileCapabilities>("files/capabilities");
    if (version === hostContextVersion) capabilities.value = result;
  } catch (cause) {
    if (version === hostContextVersion && !isMethodMissing(cause)) showError(cause);
  } finally {
    if (version === hostContextVersion) capabilitiesLoading.value = false;
  }
}

/**
 * A-FILES ①：探测宿主是否提供连接枚举（host.listConnections）。
 * 宿主未提供时目标栏仅支持「同连接另一路径」；跨连接能力见交接文档。
 */
async function probeConnections() {
  const version = hostContextVersion;
  try {
    const list = await window.dbxPlugin.request<Array<Record<string, unknown>>>("host.listConnections");
    if (version !== hostContextVersion) return;
    if (Array.isArray(list)) {
      targetConnections.value = list
        .map((item) => ({ id: String(item.id ?? item.connectionId ?? ""), name: String(item.name ?? item.id ?? item.connectionId ?? "") }))
        .filter(
          (item) =>
            item.id && item.id !== connectionId.value && item.id !== LOCAL_CONNECTION_ID,
        );
    }
  } catch {
    if (version === hostContextVersion) targetConnections.value = [];
  }
}

/**
 * 跨连接切换失败（目标连接未在 sidecar registry 注册，见
 * HOST_FEEDBACK F-5）时回退该栏：恢复原连接的根目录面，避免栏位滞留在
 * 不可用连接上只剩空列表；回退重载成功会清横幅，故重载后重发友好错误。
 * `expected` = 本次切换所指向的连接：回退链路含 requestHostConnectionReopen
 * （可能弹凭据框耗时数秒），期间用户可能已再次切换该栏——当前连接已不是
 * expected 时放弃回退，不覆盖用户更新的选择，也不弹已作废切换的错误。
 */
async function revertPaneConnection(side: PaneSide, previous: string, expected: string, cause: unknown) {
  const current = side === "left" ? leftConnectionId.value : targetConnectionId.value;
  if (current !== expected) return;
  if (side === "left") {
    leftConnectionId.value = previous;
    treeGenerations.left += 1;
    leftTree.value = createTreeRoot("/", "/");
    await loadDirectory("/").catch(() => undefined);
    await loadQuickPaths("left");
  } else {
    targetConnectionId.value = previous;
    treeGenerations.right += 1;
    rightTree.value = createTreeRoot("/", "/");
    await loadRightDirectory("/").catch(() => undefined);
    await loadQuickPaths("right");
  }
  showError(cause, side);
}

/**
 * 请宿主为其持有的连接跑完整 connect 流程（host.reopenConnection，
 * Host API：凭据在宿主侧、归属校验后走 ensureConnected，可能弹密码框）。
 * 成功后 sidecar registry 即注册该连接，files/* 可用。旧宿主缺方法时
 * 静默返回 false（由调用方回退兜底）；宿主 connect 失败弹横幅。
 */
async function requestHostConnectionReopen(id: string): Promise<boolean> {
  const resolved = !id || id === LOCAL_CONNECTION_ID ? connectionId.value : id;
  if (!resolved || resolved === LOCAL_CONNECTION_ID) return false;
  try {
    // 直连方法优先（Host API 沙箱桥内置 reopenConnection，内部即
    // host.reopenConnection，对标 ssh requestHostReopenConnection）；
    // 旧宿主缺该方法时回退 request 路由，仍缺则由 isHostMethodMissing 兜底。
    if (window.dbxPlugin?.reopenConnection) {
      await window.dbxPlugin.reopenConnection(resolved);
      return true;
    }
    await window.dbxPlugin?.request?.("host.reopenConnection", { connectionId: resolved });
    return true;
  } catch (cause) {
    if (!isHostMethodMissing(cause)) showError(cause);
    return false;
  }
}

/**
 * 栏连接切换公共体：新连接根目录首拉 → 失败若属「连接未注册」类，先请
 * 宿主 connect 后重试一次 → 仍失败（或宿主无法补连）回退原连接。其余
 * 失败保留新连接面（横幅由 load 弹出，原行为）。
 */
async function beginPaneConnectionSwitch(side: PaneSide, previous: string, reload: () => Promise<void>, finalize: () => Promise<void>) {
  const attempt = async () => {
    await reload();
    await finalize();
    // 首拉失败的横幅已被自愈重试化解：成功后清掉（左栏 load 自带清横幅，
    // 右栏成功路径不清，这里统一收口）。
    error.value = "";
  };
  try {
    await attempt();
    return;
  } catch (cause) {
    if (!isConnectionNotReadyMessage(errorMessage(cause))) return;
    const target = side === "left" ? leftConnectionId.value : targetConnectionId.value;
    if (!(await requestHostConnectionReopen(target))) {
      await revertPaneConnection(side, previous, target, cause);
      return;
    }
    try {
      await attempt();
    } catch (retryCause) {
      await revertPaneConnection(side, previous, target, retryCause);
    }
  }
}

/**
 * 宿主切换激活连接的 context 事件可能先于其 connection/connect 完成
 * （F-5 时序竞态）：重置栏首拉报「连接未注册」时请宿主 connect 后重试
 * 一次；其余错误不扰动（updateHostContext 原为静默吞错）。
 * `anyFailure`：不限错误类型（issue #68 的同 id 重开事件入口用——宿主主动
 * 重开了连接，失败栏位无论因何失败都应借事件重拉一次）。
 */
/** boot 恢复自愈窗口运行中（initialize 的首拉链路独占）：事件驱动的
 * recoverPaneListing 让位，避免与窗口轮询重复 reopen/reload。 */
let bootHealActive = false;

/**
 * boot 恢复自愈窗口继续的条件：连接未注册类（registry miss，宿主 connect
 * 重放晚到）与传输层失败（rcd 冷启动/被杀后的 respawn 窗口，"rc transport
 * error"/"connection closed"——E2E 实证恢复页首拉的第二种暂时态）都可能在
 * 数秒内自愈；其余（权限/不存在/认证类）重试无意义，立即放弃。
 */
function isBootRestoreTransient(message: string): boolean {
  return isConnectionNotReadyMessage(message) || isTransportFailure(message);
}

/**
 * boot 恢复（页面刷新/宿主重启后宿主恢复的工作台 tab）首拉失败的有界自愈
 * 窗口（#144 同源，对标 ssh connectRetry 的 BOOT_RESTORE 窗位）：web/docker
 * 部署下宿主对恢复 tab 的 connect 重放（凭据重推）可能晚于恢复页首个
 * files/* 数秒落地，issue #68 的一次性 reopen+重试在重放晚到时把恢复页留在
 * 空列表上。每轮请宿主补连（host.reopenConnection）后按当前路径重拉，1s
 * 固定节奏至多 12 轮；非暂时态失败（认证/权限等）或窗口耗尽即止——耗尽时
 * 落持久横幅（showError persist），保留重试出口由 retryAfterError 接续。
 */
async function healBootRestore(side: PaneSide, cause: unknown) {
  if (bootHealActive) return;
  bootHealActive = true;
  try {
    for (let attempt = 0; ; attempt++) {
      const attemptStarted = Date.now();
      const decision = decideBootRestoreRetry({ attempt });
      if (decision.kind === "fail") {
        showError(cause, side, { persist: true });
        return;
      }
      const id = sideConnectionId(side) ?? connectionId.value;
      await requestHostConnectionReopen(id);
      // 用户导航在途时让位（0.1.89 review）：自愈重拉会取到更新的序号令
      // 牌，把用户在途导航判为过期。按固定节奏空转（attempt 照常推进），
      // 窗口耗尽照常收敛，导航结束后下一轮重拉继续。
      if (side === "left" ? loading.value : rightLoading.value) {
        await new Promise((resolve) => setTimeout(resolve, decision.delayMs));
        continue;
      }
      const outcome = await (side === "left"
        ? loadDirectory(paneDirPath("left")).then(() => true as const, (reloadCause: unknown) => ({ ok: false as const, cause: reloadCause }))
        : loadRightDirectory(paneDirPath("right")).then(() => true as const, (reloadCause: unknown) => ({ ok: false as const, cause: reloadCause })));
      if (outcome === true) return;
      // 非暂时态（权限/不存在/认证类）重试无意义：维持原样退出（横幅已由
      // load 弹出，8s 自动消失），不升级为持久横幅。
      if (!isBootRestoreTransient(errorMessage(outcome.cause))) return;
      // 下一轮决策带上本轮重拉的墙钟时长：真超时/真拨号（≥8s，如存储停机
      // 时 files/list 挂满操作超时）不是启动竞态，立即落持久横幅而非把恢复
      // 页按在分钟级的骨架屏上（E2E 实证）。
      const next = decideBootRestoreRetry({ attempt: decision.attempt, attemptMs: Date.now() - attemptStarted });
      if (next.kind === "fail") {
        showError(outcome.cause, side, { persist: true });
        return;
      }
      cause = outcome.cause;
      await new Promise((resolve) => setTimeout(resolve, next.delayMs));
    }
  } finally {
    bootHealActive = false;
  }
}

async function recoverPaneListing(side: PaneSide, cause: unknown, options: { anyFailure?: boolean } = {}) {
  // boot 恢复窗口在跑时让位：窗口轮询已在重复 reopen+重拉，事件驱动的
  // 单发自愈只会重复劳动（窗口耗尽后横幅持久，事件重开仍可触发本入口）。
  if (bootHealActive) return;
  if (!options.anyFailure && !isConnectionNotReadyMessage(errorMessage(cause))) return;
  // 用户导航在途时让位（同 boot 窗口）：自愈重拉不得覆盖在途导航的序号。
  if (side === "left" ? loading.value : rightLoading.value) return;
  const id = sideConnectionId(side) ?? connectionId.value;
  if (!(await requestHostConnectionReopen(id))) return;
  // 重拉该栏**当前路径**（而非固定根目录）：issue #68 的宿主重开事件与
  // 途中导航失败的自愈都不应把用户扔回根目录。
  void (side === "left" ? loadDirectory(paneDirPath("left")) : loadRightDirectory(paneDirPath("right"))).catch(() => undefined);
}

// ---- 断网/断链自愈看守（A，对标 ssh useTerminalTransportWatch）----------------
// web（docker/dbx-web）部署下浏览器→宿主链路死掉不产生任何 files/* 应答：
// 上传泵背压、面板轮询会各自悬挂。看守以只读 files/capabilities 有界探测
// （经 call() 注入 connectionId；页面侧 8s race 是唯一可靠超时边界），断链
// 即置 pill/横幅并单发恢复；同源可达确认后复用现成自愈链路——reopen 内聚
// 在 recoverPaneListing（先 requestHostConnectionReopen 再重拉该栏当前路径），
// 这里不重复 reopen。卸载清理由 composable 自身的 onBeforeUnmount 承担。
useTransportWatch({
  // 本地 __local__ 栏无浏览器→宿主链路面；主连接在场才探测（双栏 pill 为
  // 全局态，主连接是最合理的健康度代理）。
  isActive: () => Boolean(connectionId.value) && connectionId.value !== LOCAL_CONNECTION_ID,
  // 仅健康态探测：业务失败与 boot 自愈窗口各有恢复链路，看守不抢跑。
  isHealthy: () => connState.value === "connected",
  probeTransport: () => call<FileCapabilities>("files/capabilities", {}, { timeoutMs: TRANSPORT_PROBE_TIMEOUT_MS }),
  onOutage: () => {
    // 断链即弃置两侧在途流会话：帧通道已死，继续等待只会在 loading/流式标志
    // 上悬挂，且 recoverPaneListing 的「在途导航让位」会让下方 onRecover 的
    // 恢复永远空转（用户实测：断网恢复后目录卡死刷新，只能刷新浏览器）。
    // stale 结算让 loadDirectory 落到 listingInterrupted 失败路径并复位
    // loading，恢复重拉因此不再被让位挡住。
    abandonStream("left");
    abandonStream("right");
    connState.value = "disconnected";
    // 归因到主连接：断连 pill 的重连点击据此精确补连（reconnectFromToolbar）。
    pillFailedConnectionId.value = connectionId.value;
    // showError 存 I18nText 惰性求值 + 8s 自动收敛：看守仍在跑，链路仍死会再报。
    showError({ key: "transportDisconnected" }, "global");
  },
  onRecover: () => {
    // anyFailure：看守的可达性确认已是更强的恢复前提，不限错误类型重拉；
    // 在途导航让位语义不变（recoverPaneListing 内部把门）。
    const cause = new Error("transport restored");
    void recoverPaneListing("left", cause, { anyFailure: true });
    if (dualPane.value) void recoverPaneListing("right", cause, { anyFailure: true });
  },
});

/** 左栏切换连接（双栏）：新连接回到根目录，quickPaths 随连接面刷新。 */
function onLeftConnectionChange(value: string) {
  const previous = leftConnectionId.value;
  leftConnectionId.value = value;
  markActiveSide("left");
  // 0.1.81 扫描：切换连接必须整树重建——旧连接的缓存子树（loaded=true 的
  // 节点）不会自动重拉，tree tab 会继续展示上一棵连接的目录结构。代数递增
  // 使该栏在途 listing 结果整包丢弃（与 updateHostContext 同法）。
  treeGenerations.left += 1;
  leftTree.value = createTreeRoot("/", "/");
  void beginPaneConnectionSwitch("left", previous, () => loadDirectory("/"), async () => {
    await loadQuickPaths("left");
    await enterLocalPaneIfAtRoot();
    if (leftSideTab.value === "tree") void followTreePath("left", paneDirPath("left"));
  });
}

/** 右栏切换连接（双栏）：旧连接的当前路径不带入新连接（大概率 NotFound），
 *  quickPaths/目录树随连接面刷新（与左栏 onLeftConnectionChange 同法）。 */
function onRightConnectionChange(value: string) {
  const previous = targetConnectionId.value;
  targetConnectionId.value = value;
  markActiveSide("right");
  rightPath.value = "/";
  treeGenerations.right += 1;
  rightTree.value = createTreeRoot("/", "/");
  void beginPaneConnectionSwitch("right", previous, () => loadRightDirectory("/"), async () => {
    await loadQuickPaths("right");
    if (rightSideTab.value === "tree") void followTreePath("right", paneDirPath("right"));
  });
}

// ---- dialogs ---------------------------------------------------------------

/** P2-10 重名预检：true=已存在；false=确认不存在；undefined=无法判定（放行给后端）。 */
async function pathExists(id: string, target: string): Promise<boolean | undefined> {
  try {
    await call("files/stat", { connectionId: id, path: target });
    return true;
  } catch (cause) {
    return isNotFoundMessage(errorMessage(cause)) ? false : undefined;
  }
}

/** 重名预检失败：横幅提示 + 弹层保持打开（用户可直接改名重提）。
 * 走 showError 而非直接赋值 error.value：否则没有 8s 自动消失计时器，
 * 横幅会一直挂到下一个 showError/showNotice 才被顶掉（0.1.83 视觉测试发现）。 */
function rejectDuplicate(name: string) {
  showError({ key: "nameExists", values: { name } });
}

function openConfirm(kind: ConfirmKind, options: {
  title: I18nText;
  body?: I18nText | I18nText[];
  danger?: boolean;
  hits?: DangerousHit[];
  target?: { path?: string; entry?: FileEntry; targets?: FileEntry[] };
  draft?: string;
  side?: PaneSide;
}) {
  confirmKind.value = kind;
  confirmTitle.value = options.title;
  confirmBody.value = options.body ?? { key: "" };
  confirmDanger.value = Boolean(options.danger);
  confirmHits.value = options.hits ?? [];
  confirmTarget.value = options.target ?? {};
  confirmDraft.value = options.draft ?? "";
  confirmSide.value = options.side ?? "left";
  confirmNameIssue.value = "";
  confirmForce.value = false;
  confirmForcePath.value = "";
  confirmOpen.value = true;
}

function closeConfirm() {
  confirmOpen.value = false;
  confirmBusy.value = false;
  confirmForce.value = false;
  confirmForcePath.value = "";
  pendingPaneTransfer.value = undefined;
}

/** R3-P2-4：新建/重命名提交前文件名校验（禁 `/`、禁 `.`/`..`、禁空值）。
 * 命中即行内提示且弹层保持打开，可直接改名重提。 */
function checkConfirmName(): boolean {
  const issue = validateFileName(confirmDraft.value);
  if (!issue) {
    confirmNameIssue.value = "";
    return true;
  }
  confirmNameIssue.value = issue === "empty" ? t("fileNameRequired") : t("invalidFileName");
  return false;
}

function startNewFolder(side: PaneSide = "left") {
  // namespace 连接列根：这里的新建目录其实是建桶（mkdir 语义同一入口，
  // 引擎在 namespace 根上的 mkdir 即建桶——engine/bucket_ns 冒烟钉死）。
  // 本地栏不因宿主当前连接是 namespace 连接而换桶语义。
  const bucketRoot = capabilities.value?.bucketNamespace
    && sideConnectionId(side) !== LOCAL_CONNECTION_ID
    && paneDirPath(side) === "/";
  openConfirm("newFolder", { title: { key: bucketRoot ? "newBucketTitle" : "newFolderTitle" }, draft: "", side });
}

/** 新建文件（P-FILES）：复用 files/write 写空内容（≤MAX_INLINE_WRITE_BYTES）。 */
function startNewFile(side: PaneSide = "left") {
  openConfirm("newFile", { title: { key: "newFileTitle" }, draft: "", side });
}

function startRename(entry: FileEntry, side: PaneSide) {
  markActiveSide(side);
  confirmDraft.value = entry.name;
  openConfirm("rename", { title: { key: "renameTitle" }, target: { entry }, draft: entry.name, side });
}

function startDelete(targets: FileEntry[], side: PaneSide = "left") {
  if (!targets.length) return;
  markActiveSide(side);
  const inspection = inspect("delete", { targets: targets.map((entry) => ({ path: entry.path, kind: entry.kind })) });
  const dirs = targets.filter((entry) => entry.kind === "directory");
  if (dirs.length) {
    // 目录删除即递归清空：走 purge 规则确认
    const worst = dirs.reduce<{ level: "none" | "warn" | "danger"; hits: DangerousHit[] }>(
      (acc, dir) => {
        const result = inspect("purge", { path: dir.path });
        return result.level === "danger" || acc.level === "danger" ? { level: "danger", hits: [...acc.hits, ...result.hits] } : result;
      },
      { level: "none", hits: [] },
    );
    openConfirm("delete", {
      title: { key: "deleteTitle", values: { count: targets.length } },
      body: [
        { key: "deleteBody" },
        { key: "deleteRecursiveWarn" },
        // 桶条目（namespace 根层）：删除即连桶带全部对象，语义与目录不同。
        ...(dirs.some((entry) => entry.bucket) ? [{ key: "deleteBucketWarn" }] : []),
      ],
      danger: worst.level === "danger",
      hits: worst.hits,
      target: { targets },
      side,
    });
    return;
  }
  openConfirm("delete", {
    title: { key: "deleteTitle", values: { count: targets.length } },
    body: inspection.level === "none" ? { key: "deleteBody" } : [{ key: "deleteBody" }, { key: "deleteRecursiveWarn" }],
    danger: inspection.level === "danger",
    hits: inspection.hits,
    target: { targets },
    side,
  });
}

function startDirJob(kind: "syncDir" | "copyDir" | "bisync", entry: FileEntry, side: PaneSide) {
  const defaultTarget = joinPath("/", `${baseName(entry.path) || "copy"}`);
  // 同步选项走独立顶层 SyncDialog（dry-run/过滤/备份/并发参数），连接在打开
  // 时固化——双栏下右键动作挂该栏连接，而不是活动栏。
  syncDialogKind.value = kind;
  syncDialogEntry.value = entry;
  syncDialogSide.value = side;
  syncDialogDraft.value = defaultTarget;
  syncDialogSourceConnectionId.value = sideConnectionId(side) ?? connectionId.value;
  syncDialogOpen.value = true;
  // 双向同步：先查路径对状态（决定 resync 引导）。
  if (kind === "bisync") {
    queryBisyncState(entry.path, defaultTarget);
  } else {
    syncDialogBisyncState.value = null;
  }
}

// ---- 目录同步/复制（独立顶层弹窗 SyncDialog）--------------------------------
const syncDialogOpen = ref(false);
const syncDialogKind = ref<"syncDir" | "copyDir" | "bisync">("syncDir");
const syncDialogEntry = ref<FileEntry | null>(null);
const syncDialogSide = ref<PaneSide>("right");
const syncDialogDraft = ref("");
const syncDialogSourceConnectionId = ref("");
const syncDialogBusy = ref(false);
const syncDialogBisyncState = ref<"synced" | "new" | null>(null);
/** 最近一次 bisync 状态查询对应的路径对：回包时对不上（用户已改路径）即丢弃。 */
const syncDialogBisyncPair = ref<{ sourcePath: string; targetPath: string } | null>(null);

function closeSyncDialog() {
  syncDialogOpen.value = false;
  syncDialogEntry.value = null;
}

/** 查询 bisync 路径对状态（决定 resync 引导）：查完前 state 为 null，
 * 回包仅在该路径对仍是当前弹窗路径对时生效（编辑路径后旧回包作废）。 */
function queryBisyncState(sourcePath: string, targetPath: string) {
  const id = syncDialogSourceConnectionId.value;
  syncDialogBisyncPair.value = { sourcePath, targetPath };
  syncDialogBisyncState.value = null;
  void call<{ state: "synced" | "new" }>("files/bisync/state", {
    connectionId: id,
    sourceConnectionId: id,
    targetConnectionId: id,
    sourcePath,
    targetPath,
  })
    .then((result) => {
      if (
        syncDialogOpen.value &&
        syncDialogBisyncPair.value?.sourcePath === sourcePath &&
        syncDialogBisyncPair.value?.targetPath === targetPath
      ) {
        syncDialogBisyncState.value = result.state;
      }
    })
    .catch(() => {
      if (
        syncDialogOpen.value &&
        syncDialogBisyncPair.value?.sourcePath === sourcePath &&
        syncDialogBisyncPair.value?.targetPath === targetPath
      ) {
        syncDialogBisyncState.value = "new";
      }
    });
}

/** 弹窗内路径对提交（可编辑源/目标）：bisync 需按新路径对重查状态。 */
function onSyncPairChange(pair: { sourcePath: string; targetPath: string }) {
  const last = syncDialogBisyncPair.value;
  if (
    syncDialogKind.value !== "bisync" ||
    (last && last.sourcePath === pair.sourcePath && last.targetPath === pair.targetPath)
  ) {
    return;
  }
  queryBisyncState(pair.sourcePath, pair.targetPath);
}

/** SyncDialog 确认：非空字段才下发（保持 rclone 默认）；dry-run 同样入传输
 * 面板跟踪，完成即终态、不落任何写。 */
async function onSyncDialogConfirm(options: SyncDialogOptions) {
  const entry = syncDialogEntry.value;
  const kind = syncDialogKind.value;
  if (!entry || syncDialogBusy.value) return;
  syncDialogBusy.value = true;
  const side = syncDialogSide.value;
  const id = syncDialogSourceConnectionId.value;
  // 弹窗里源/目标均可改写；空串兜底回右键目录（正常不可达：确认按钮有校验）。
  const sourcePath = options.sourcePath.trim() || entry.path;
  let jobStarted = false;
  try {
    const method = kind === "bisync" ? "files/bisync/start" : `files/${kind}`;
    const retry = transferRequest(id, method, {
      sourcePath,
      targetPath: options.targetPath,
      ...(kind === "bisync" && options.bisyncResync ? { mode: "resync", resyncMode: "newer" } : {}),
      ...(options.dryRun ? { dryRun: true } : {}),
      ...(options.include.length ? { include: options.include } : {}),
      ...(options.exclude.length ? { exclude: options.exclude } : {}),
      ...(options.backupDir ? { backupDir: options.backupDir } : {}),
      ...(options.suffix ? { suffix: options.suffix } : {}),
      // 批次6条件过滤：仅 sync/copy 下发（bisync 不带过滤器，后端对
      // check 也不注入——语义会收窄比对报告）。
      ...(kind !== "bisync" && options.metadata ? { metadata: true } : {}),
      // rclone 策略旗标：仅 true 才下发（与「非空才下发」同口径），bisync
      // 不带（后端对 check 也不注入）。
      ...(kind !== "bisync" && options.update ? { update: true } : {}),
      ...(kind !== "bisync" && options.existing ? { existing: true } : {}),
      ...(kind !== "bisync" && options.immutable ? { immutable: true } : {}),
      ...(kind !== "bisync" && options.minSize ? { minSize: options.minSize } : {}),
      ...(kind !== "bisync" && options.maxSize ? { maxSize: options.maxSize } : {}),
      ...(kind !== "bisync" && options.minAge ? { minAge: options.minAge } : {}),
      ...(kind !== "bisync" && options.maxAge ? { maxAge: options.maxAge } : {}),
      ...(options.transfers !== null ? { transfers: options.transfers } : {}),
      ...(options.checkers !== null ? { checkers: options.checkers } : {}),
      ...(options.retries !== null ? { retries: options.retries } : {}),
    });
    const result = await call<{ jobId: string }>(retry.method, retry.params);
    if (result.jobId) {
      trackSidecarJob(result.jobId, kind === "bisync" ? "bisync" : kind, `${sourcePath} ⇄ ${options.targetPath}`, retry);
    }
    jobStarted = true;
    closeSyncDialog();
    refreshAuditPanel();
    showNotice(
      kind === "bisync"
        ? t("bisyncStarted")
        : t(options.dryRun ? "syncDryRunStarted" : "jobStarted", { name: baseName(options.targetPath) }),
    );
  } catch (cause) {
    showError(cause);
  } finally {
    syncDialogBusy.value = false;
  }
  if (jobStarted) {
    await loadDirectory().catch(() => undefined);
    if (side === "right" && dualPane.value) await loadRightDirectory().catch(() => undefined);
  }
}

/** P-FILES ①b：copy/move 动作（native 同步返回 / 降级 jobId 由后端决定）。 */
function startCopyMove(kind: "copy" | "move", entry: FileEntry, side: PaneSide) {
  const parent = parentPath(entry.path);
  const draft = kind === "copy"
    ? joinPath(parent, `${entry.name}-copy`)
    : joinPath("/", entry.name);
  openConfirm(kind, {
    title: { key: kind === "copy" ? "copyTitle" : "moveTitle" },
    body: { key: kind === "copy" ? "copyBody" : "moveBody" },
    target: { entry },
    draft,
    side,
  });
}

/** A-FILES ③：压缩包解压骨架——等后端 files/extract（交接），方法未注册时给出 featureMissing 提示。 */
function startExtract(entry: FileEntry, side: PaneSide) {
  openConfirm("extract", {
    title: { key: "extractTitle", values: { name: entry.name } },
    body: { key: "extractBody" },
    target: { entry },
    draft: parentPath(entry.path) || "/",
    side,
  });
}

/** 压缩（P-FILES）：单选/多选共用；目标默认源目录下 <名称>.tar.gz。 */
function startCompress(targets: FileEntry[], side: PaneSide) {
  if (!targets.length) return;
  const base = targets.length === 1 ? baseName(targets[0].path) || "archive" : "archive";
  openConfirm("compress", {
    title: { key: "compressTitle" },
    body: { key: "compressBody" },
    target: { targets },
    draft: joinPath(parentPath(targets[0].path), `${base}.tar.gz`),
    side,
  });
}

// ---- 批量操作（P2-7）：并发分批 + 进度落传输面板 --------------------------------
// 此前批量删除为串行逐条 RPC（1 万项 = 1 万次 await），弹层只有 busy 态、
// 无整体进度。这里以固定并发执行，并把进度写入传输面板（本地伪 job：
// filesDone/filesTotal 驱动计数与百分比，终态 completed/failed）。

const BATCH_CONCURRENCY = 8;
let batchSeq = 0;
// R3-P2-9：本地伪 job 的取消标志（jobId → flag）。取消真实中断 runBatch
// （worker 跳过剩余分批），job 置已取消态——此前对 local-batch-* 调
// files/transfer/cancel，mock/真实 sidecar 无此记录仍返回 success（假成功）。
const batchCancelFlags = new Map<string, { canceled: boolean }>();

// R5-P2-4：上传/下载泵的本地取消标志（taskId → flag）。此前取消只调
// files/transfer/cancel，前端泵无检查点——「取消」后任务继续跑完并最终置
// 已完成（假成功，文件照常落盘/流量照耗）。取消时翻转标志，泵循环在下一个
// 分片检查点终止并置 canceled 终态；等待下载帧时由 cancelTransfer 调
// releaseFrames 立即打断等待。
const pumpCancelFlags = new Map<string, { canceled: boolean }>();
/** 泵取消哨兵：upload/download 泵检查到取消标志时抛出，与真实错误区分
 * （canceled 终态不落 error 文案、不弹错误横幅、批量上传不再继续后续文件）。 */
class TransferCanceled extends Error {
  constructor() {
    super("transfer canceled");
  }
}

async function runBatch(kind: TransferKind, remotePath: string, count: number, task: (index: number) => Promise<void>): Promise<{ canceled: boolean }> {
  if (count <= 0) return { canceled: false };
  const jobId = `local-batch-${++batchSeq}`;
  registerJob({
    jobId,
    connectionId: connectionId.value,
    kind,
    remotePath,
    state: "running",
    size: count,
    transferred: 0,
    filesDone: 0,
    filesTotal: count,
    updatedAt: Date.now(),
  });
  const cancelFlag = { canceled: false };
  batchCancelFlags.set(jobId, cancelFlag);
  const result = await runBatchTasks({
    count,
    concurrency: BATCH_CONCURRENCY,
    isCanceled: () => cancelFlag.canceled,
    task,
    onProgress: (done) => {
      tracker.onProgress({ jobId, kind, state: "running", transferred: done, size: count, filesDone: done, filesTotal: count });
    },
  });
  batchCancelFlags.delete(jobId);
  if (result.canceled) {
    tracker.onProgress({ jobId, kind, state: "canceled", transferred: result.done, size: count, filesDone: result.done, filesTotal: count });
    return { canceled: true };
  }
  if (result.error) {
    tracker.onProgress({ jobId, kind, state: "failed", error: errorMessage(result.error), transferred: result.done, size: count, filesDone: result.done, filesTotal: count });
    throw result.error;
  }
  tracker.onProgress({ jobId, kind, state: "completed", transferred: count, size: count, filesDone: count, filesTotal: count });
  return { canceled: false };
}

async function onConfirm() {
  if (!confirmKind.value) return;
  const kind = confirmKind.value;
  confirmBusy.value = true;
  const side = confirmSide.value;
  const id = sideConnectionId(side) ?? connectionId.value;
  // 确认后的异步预检/批量请求共用该快照；宿主随后换连接也不改变已提交动作。
  const invokeConfirmed = <T = Record<string, unknown>>(method: string, params: Record<string, unknown>) =>
    call<T>(method, { ...params, connectionId: id });
  // transport=job 的 copy/move/rename/syncDir/copyDir：job 已登记、终态后
  // 由事件驱动刷新（handleEvent），跳过立即刷新。
  let jobStarted = false;
  // 批量删除的部分失败：延迟到 switch 外目录收尾完成后再上抛（见 delete case）。
  let deleteBatchError: unknown = null;
  try {
    switch (kind) {
      case "newFolder": {
        const name = confirmDraft.value.trim();
        // R3-P2-4：文件名校验（禁 /、禁 . / ..、禁空值），行内提示不关弹层。
        if (!checkConfirmName()) return;
        const fullPath = joinPath(paneDirPath(side), name);
        // P2-10：提交前重名预检，命中即提示且弹层保持打开。
        if ((await pathExists(id, fullPath)) === true) return rejectDuplicate(name);
        await invokeConfirmed("files/mkdir", { path: fullPath });
        showNotice(t("folderCreated"));
        break;
      }
      case "newFile": {
        const name = confirmDraft.value.trim();
        if (!checkConfirmName()) return;
        const fullPath = joinPath(paneDirPath(side), name);
        if ((await pathExists(id, fullPath)) === true) return rejectDuplicate(name);
        await invokeConfirmed("files/write", { path: fullPath, dataBase64: "" });
        showNotice(t("fileCreated"));
        break;
      }
      case "rename": {
        const entry = confirmTarget.value.entry;
        const name = confirmDraft.value.trim();
        if (!entry) return;
        if (!checkConfirmName()) return;
        if (!name || name === entry.name) return;
        const newPath = joinPath(parentPath(entry.path), name);
        if ((await pathExists(id, newPath)) === true) return rejectDuplicate(name);
        const retry = transferRequest(id, "files/rename", {
          path: entry.path,
          newPath,
          // issue #82：对象存储同名文件+目录共存时后端 stat 恒命中文件对象，
          // 列表真实 kind 随请求仲裁目录 rename 的分流。
          sourceKind: entry.kind === "directory" ? "dir" : "file",
        });
        const result = await call<{ transport?: string; jobId?: string | null }>(retry.method, retry.params);
        if (result.transport === "job" && result.jobId) {
          // 目录 rename 降级（P-FILES ②）：等终态再刷新。
          trackSidecarJob(result.jobId, "rename", `${entry.path} → ${newPath}`, retry);
          jobStarted = true;
        }
        showNotice(t("renamed"));
        // 预览失效：被重命名的旧路径还开着预览时关掉（浮窗按 path 取数，
        // 改名后旧路径已不存在）。
        invalidatePreviewIfAffected(side, [entry.path]);
        break;
      }
      case "copy":
      case "move": {
        const entry = confirmTarget.value.entry;
        const targetPath = confirmDraft.value.trim();
        if (!entry || !targetPath) return;
        if (targetPath.replace(/\/+$/, "") === entry.path.replace(/\/+$/, "")) {
          error.value = { kind: "failure", detail: "", inner: { key: "destMustDiffer" } };
          return;
        }
        // R3-P2-5：目标冲突预检——同名即静默覆盖（数据丢失风险），命中后转入
        // 覆盖确认（弹层保持打开、危险态、按钮变「覆盖」），确认后才执行。
        // 草稿在确认后又被改动则重新预检。
        if (!confirmForce.value || confirmForcePath.value !== targetPath) {
          if ((await pathExists(id, targetPath)) === true) {
            confirmForce.value = true;
            confirmForcePath.value = targetPath;
            confirmDanger.value = true;
            confirmBody.value = { key: "overwriteAsk", values: { path: targetPath } };
            return;
          }
        }
        const retry = transferRequest(id, `files/${kind}`, {
          sourcePath: entry.path,
          targetPath,
        });
        const result = await call<{ success: boolean; error?: string; transport?: string; jobId?: string | null }>(retry.method, retry.params);
        if (result.success === false) throw new Error(result.error || t("transferFailed"));
        if (result.transport === "job" && result.jobId) {
          trackSidecarJob(result.jobId, kind, `${entry.path} → ${targetPath}`, retry);
          jobStarted = true;
        }
        showNotice(t("jobStarted", { name: baseName(targetPath) }));
        break;
      }
      // R3-P2-5：跨栏 copy/move 的覆盖确认终站——确认后原样执行挂起的整批传输。
      case "overwrite": {
        const pending = pendingPaneTransfer.value;
        pendingPaneTransfer.value = undefined;
        if (!pending) return;
        await executePaneTransfer(pending.from, pending.move, pending.list, pending.destPath);
        break;
      }
      case "delete": {
        const targets = confirmTarget.value.targets ?? [];
        // R5-P2-2：确认后立即关弹层——进度已实时落传输面板，busy 弹层的全屏
        // 遮罩此前会挡住面板取消钮，长批次期间用户只能干等（取消藏在弹层后）。
        // 弹层关闭后本函数继续执行批次；目录刷新等批次结束后由 switch 外统一收尾。
        closeConfirm();
        // P2-7：批量删除并发分批执行，进度实时落传输面板（单项目为 1 批同语义）。
        // R3-P2-9：取消真实中断剩余分批；已取消时不再补「已删除」通知。
        // 部分失败不吞成功：runBatchTasks 遇错仍跑完全部目标，错误先记录、
        // 不在此 break——switch 外的审计/目录收尾照常执行（已删条目立即从
        // 列表消失），收尾后再统一上抛进错误横幅。否则列表停在删除前状态，
        // 用户会误读为「删除未生效」。
        try {
          const batch = await runBatch("delete", paneDirPath(side), targets.length, async (index) => {
            const target = targets[index];
            if (target.kind === "directory") await invokeConfirmed("files/purge", { path: target.path });
            else await invokeConfirmed("files/delete", { path: target.path });
          });
          if (!batch.canceled) showNotice(t("deleted"));
        } catch (cause) {
          deleteBatchError = cause;
        }
        // 预览失效：被删条目还开着预览时关掉（含目录 purge 递归目标）。
        invalidatePreviewIfAffected(side, targets.map((target) => target.path));
        break;
      }
      case "purge": {
        const target = confirmTarget.value.path;
        if (!target) return;
        await invokeConfirmed("files/purge", { path: target });
        showNotice(t("deleted"));
        invalidatePreviewIfAffected(side, [target]);
        break;
      }
      case "check": {
        const entry = confirmTarget.value.entry;
        const targetPath = confirmDraft.value.trim();
        if (!entry || !targetPath) return;
        const retry = transferRequest(id, "files/check", {
          sourcePath: entry.path,
          targetPath,
          oneWay: false,
        });
        const result = await call<{ jobId: string }>(retry.method, retry.params);
        if (result.jobId) {
          trackSidecarJob(result.jobId, "check", `${entry.path} ⨯ ${targetPath}`, retry);
        }
        jobStarted = true;
        showNotice(t("checkStarted"));
        break;
      }
      case "cleanup": {
        await invokeConfirmed("files/cleanup", {});
        showNotice(t("cleanupDone"));
        break;
      }
      case "indexDir": {
        const entry = confirmTarget.value.entry;
        if (!entry) return;
        const indexName = confirmDraft.value.trim() || "index.html";
        await invokeConfirmed<{ success: boolean; index: string }>("files/index", {
          path: entry.path,
          indexName,
        });
        showNotice({ key: "indexDirDone", values: { path: entry.path } });
        break;
      }
      case "copyurl": {
        const entry = confirmTarget.value.entry;
        const url = confirmDraft.value.trim();
        if (!entry || !url) return;
        const result = await invokeConfirmed<{ filename: string }>("files/copyurl", {
          dirPath: entry.path,
          url,
        });
        showNotice(t("copyurlDone", { name: result.filename }));
        break;
      }
      case "extract": {
        const entry = confirmTarget.value.entry;
        const targetPath = confirmDraft.value.trim();
        if (!entry || !targetPath) return;
        // files/extract 为后端交接方法：未实现时走 featureMissing 提示，
        // 实现后（transport=job）复用 copy/move 的 job 进度语义。
        const result = await invokeConfirmed<{ success?: boolean; transport?: string; jobId?: string | null }>("files/extract", {
          path: entry.path,
          targetPath,
        });
        if (result.transport === "job" && result.jobId) {
          trackSidecarJob(result.jobId, "copy", `${entry.path} → ${targetPath}`);
          jobStarted = true;
        }
        showNotice(t("jobStarted", { name: baseName(targetPath) }));
        break;
      }
      case "compress": {
        const targets = confirmTarget.value.targets ?? [];
        const targetPath = confirmDraft.value.trim();
        if (!targets.length || !targetPath) return;
        const result = await invokeConfirmed<{ success: boolean; transport?: string; jobId?: string | null }>("files/compress", {
          paths: targets.map((entry) => entry.path),
          targetPath,
        });
        if (result.transport === "job" && result.jobId) {
          trackSidecarJob(result.jobId, "compress", targetPath);
          jobStarted = true;
          showNotice(t("jobStarted", { name: baseName(targetPath) }));
        } else {
          showNotice(t("compressDone"));
        }
        break;
      }
    }
    closeConfirm();
    refreshAuditPanel();
    if (!jobStarted) {
      await loadDirectory().catch(() => undefined);
      if (side === "right" && dualPane.value) await loadRightDirectory().catch(() => undefined);
    }
    syncTreeAfterMutation(side);
    if (deleteBatchError) throw deleteBatchError;
  } catch (cause) {
    showError(cause);
    closeConfirm();
  } finally {
    confirmBusy.value = false;
  }
}

// ---- cross-pane transfers（A-FILES ①）-----------------------------------------

/** 按选择集解析条目。`paths` 元素是条目身份 key（kind+path，issue #82）——
 *  对象存储同名文件+前缀目录共存时裸 path 无法区分双实体，以 key 精确命中。 */
function pickSideEntries(side: PaneSide, paths: string[]): FileEntry[] {
  const pool = side === "left" ? sortedEntries.value : rightSorted.value;
  return pool.filter((entry) => paths.includes(entryKey(entry)));
}

/**
 * 跨栏 copy/move：同一连接直接传路径；跨连接（目标栏选择了其它连接）时
 * 契约字段 targetConnectionId / sourceConnectionId 由方向决定。
 * R3-P2-1：copy 与 move 的写都发生在目标栏，同受 canWrite 门禁。
 * R3-P2-5：目标冲突预检——命中同名即挂起整批，弹覆盖确认后原样执行。
 */
/** 跨栏传输防重入：预检（目标目录 list）是慢 await，期间四个桥接按钮无
 * busy 态，双击/连点会并发跑两个串行执行循环——同选集复制出双份文件，
 * move 第二轮逐项 NotFound 混进同一横幅。 */
const paneTransferBusy = ref(false);

async function transferBetween(from: PaneSide, move: boolean, dragged?: FileEntry[]) {
  if (!canWrite.value || paneTransferBusy.value) return;
  const to: PaneSide = from === "left" ? "right" : "left";
  const version = hostContextVersion;
  const sourceId = sideConnectionId(from) ?? connectionId.value;
  const targetId = sideConnectionId(to) ?? connectionId.value;
  const paths = dragged ? dragged.map((entry) => entry.path) : from === "left" ? selection.value : rightSelection.value;
  const list = dragged ?? pickSideEntries(from, paths);
  if (!list.length) return;
  paneTransferBusy.value = true;
  try {
    const destPath = to === "left" ? path.value : rightPath.value;
    // 目标冲突预检（R3-P2-5）：一次 list 目标目录取同名集合（避免逐条 stat），
    // 命中即整批挂起等覆盖确认；目标不可列（不存在/失败）交后端兜底。
    const conflicts = await findTargetConflicts(to, destPath, list);
    if (version !== hostContextVersion || sourceId !== (sideConnectionId(from) ?? connectionId.value) || targetId !== (sideConnectionId(to) ?? connectionId.value)) return;
    if (conflicts.length) {
      pendingPaneTransfer.value = { from, move, list, destPath };
      openConfirm("overwrite", {
        title: move ? { key: "moveTitle" } : { key: "copyTitle" },
        body: { key: "overwriteBatch", values: { count: conflicts.length } },
        danger: true,
        side: from,
      });
      return;
    }
    await executePaneTransfer(from, move, list, destPath);
  } finally {
    paneTransferBusy.value = false;
  }
}

/** R3-P2-5：目标目录一次性拉取，返回与传入列表同名的冲突条目。 */
async function findTargetConflicts(to: PaneSide, destPath: string, list: FileEntry[]): Promise<FileEntry[]> {
  try {
    const existing = await fetchListing(destPath, sideConnectionId(to), { pill: false });
    const names = new Set(existing.entries.map((entry) => entry.name));
    return list.filter((item) => names.has(item.name));
  } catch {
    return [];
  }
}

/** 跨栏传输执行体（R3-P2-5 拆出）：overwrite 确认与无冲突路径共用。 */
async function executePaneTransfer(from: PaneSide, move: boolean, list: FileEntry[], destPath: string) {
  const to: PaneSide = from === "left" ? "right" : "left";
  // 在提交前固定两端连接，后续切栏/宿主换连接不能重定向重试。
  const sourceConnectionId = sideConnectionId(from) ?? connectionId.value;
  const targetConnection = sideConnectionId(to) ?? connectionId.value;
  const requestConnectionId = connectionId.value;
  let okCount = 0;
  try {
    for (const item of list) {
      const params: Record<string, unknown> = {
        connectionId: requestConnectionId,
        sourceConnectionId,
        targetConnectionId: targetConnection,
        sourcePath: item.path,
        targetPath: joinPath(destPath, item.name),
      };
      const method = `files/${move ? "move" : "copy"}`;
      const result = await call<{ success?: boolean; error?: string; transport?: string; jobId?: string | null }>(method, params);
      if (result.success === false) throw new Error(result.error || t("transferFailed"));
      if (result.transport === "job" && result.jobId) {
        trackSidecarJob(result.jobId, move ? "move" : "copy", `${item.path} → ${String(params.targetPath)}`, { method, params });
      }
      okCount += 1;
    }
    showNotice(t("paneTransferred", { count: list.length }));
    if (to === "left") await loadDirectory().catch(() => undefined);
    else await loadRightDirectory().catch(() => undefined);
    // R5-P2-1：move 的源栏也必须刷新——此前只有「右→左移动」被覆盖，左→右
    // 移动后源栏（左）没有任何刷新路径，已移走条目残留、可重复误操作。
    if (move) {
      if (from === "left") await loadDirectory().catch(() => undefined);
      else await loadRightDirectory().catch(() => undefined);
    }
    syncTreeAfterMutation(to);
    if (move) syncTreeAfterMutation(from);
  } catch (cause) {
    // 0.1.81 扫描：中途失败时已生效的前 okCount 项不能静默——先用既有
    // 成功文案报出实际生效数，错误横幅随后点名失败项。
    if (okCount > 0) showNotice(t("paneTransferred", { count: okCount }));
    showError(cause);
  }
}

// ---- drag & drop（A-FILES ①）---------------------------------------------------

// 拖放动作选择（rclone-ui parity）：跨栏内部拖放不再立即复制，先弹
// 「复制（保留原件）/ 移动（传输后删除原件）」选择；确认后才走
// transferBetween（既有冲突预检/覆盖确认原样复用）。OS 文件拖入不受影响。
const dropActionOpen = ref(false);
const dropActionPending = ref<{ from: PaneSide; list: FileEntry[]; destPath: string }>();

function onDropActionChoose(action: "copy" | "move") {
  const pending = dropActionPending.value;
  dropActionOpen.value = false;
  dropActionPending.value = undefined;
  if (!pending) return;
  void transferBetween(pending.from, action === "move", pending.list);
}

// 文件详情面板（files/info，issue #98 只读先行）：右键 → 「详情」。后端
// 不支持的扩展面（ETag/metadata/POSIX）由 DetailDialog 优雅降级；请求失败
// （含 404）统一走 showError。
const detailOpen = ref(false);
const detailEntry = ref<FileEntry | null>(null);
const detailInfo = ref<DetailInfo | null>(null);
const detailConnectionId = ref<string>();
const detailSaveState = ref<DetailSaveState>("idle");
// issue #100：metadata 编辑入口只在后端声明能力、连接可写且目标是文件时
// 出现。capabilities 是「当前宿主连接」的单一快照（loadCapabilities 无
// connectionId），双栏另一侧可能是别的协议——非当前连接的详情保守隐藏，
// 避免把 S3 能力错配给本地/WebDAV 条目（后端仍会二次门控）。
const canEditDetailMetadata = computed(
  () =>
    Boolean(capabilities.value?.metadataWrite) &&
    detailConnectionId.value === connectionId.value &&
    !capabilitiesLoading.value &&
    !connection.value.readOnly &&
    !capabilities.value?.readOnly &&
    detailEntry.value?.kind === "file",
);

async function openEntryInfo(entry: FileEntry, side: PaneSide) {
  const id = sideConnectionId(side) ?? connectionId.value;
  try {
    const result = await call<{ entry: FileEntry; detail: DetailInfo }>("files/info", {
      connectionId: id,
      path: entry.path,
    });
    detailConnectionId.value = id;
    detailSaveState.value = "idle";
    detailEntry.value = normalizeEntry(result.entry);
    detailInfo.value = result.detail ?? null;
    detailOpen.value = true;
  } catch (cause) {
    showError(cause);
  }
}

/** issue #100：提交 metadata 编辑后重拉 files/info（不改列表缓存）——对话框
 * 展示的后端真值随之刷新；失败交给 showError，对话框保持编辑态可重试。 */
async function saveEntryMetadata(metadata: Record<string, string>) {
  const id = detailConnectionId.value;
  const entry = detailEntry.value;
  if (!id || !entry) return;
  detailSaveState.value = "saving";
  try {
    await call("files/setMetadata", { connectionId: id, path: entry.path, metadata });
    const result = await call<{ entry: FileEntry; detail: DetailInfo }>("files/info", {
      connectionId: id,
      path: entry.path,
    });
    detailEntry.value = normalizeEntry(result.entry);
    detailInfo.value = result.detail ?? null;
    detailSaveState.value = "saved";
    showNotice({ key: "metadataSaved" });
  } catch (cause) {
    detailSaveState.value = "error";
    showError(cause);
  }
}

function onDropActionCancel() {
  dropActionOpen.value = false;
  dropActionPending.value = undefined;
}

/**
 * 审计#16：OS 拖入的文件列表（DataTransfer.files）。优先走 items 映射——
 * 目录条目 getAsFile() 返回 null，天然剔除（目录暂不支持递归上传）；items
 * 无文件条目时（个别环境/测试桩）回退 files 列表。文件名取 file.name、
 * size 取 file.size，内容经既有上传泵（file.slice → binary 帧）分片上传。
 */
function osDroppedFiles(event: DragEvent): File[] {
  const transfer = event.dataTransfer;
  if (!transfer) return [];
  const items = transfer.items;
  let sawFileItem = false;
  const files: File[] = [];
  for (let index = 0; index < (items?.length ?? 0); index += 1) {
    const item = items?.[index];
    if (item?.kind !== "file") continue;
    sawFileItem = true;
    const file = item.getAsFile();
    if (file) files.push(file);
  }
  if (sawFileItem) return files;
  return Array.from(transfer.files ?? []);
}

function onDropTo(side: PaneSide, event: DragEvent) {
  dragOverSide.value = null;
  // R5-P2-5：拖放目标即用户当前关注侧，记账活动栏（此前拖拽是 activeSide
  // 唯一漏网入口——拖放后点工具栏「新建文件夹」会落错栏）。
  markActiveSide(side);
  const raw = event.dataTransfer?.getData("application/x-dbx-files");
  if (raw) {
    let payload: { paneId?: string; paths?: string[] };
    try {
      payload = JSON.parse(raw);
    } catch {
      return;
    }
    const from = payload.paneId === "left" ? "left" : payload.paneId === "right" ? "right" : null;
    if (!from || from === side || !payload.paths?.length) return;
    // 拖放动作选择（rclone-ui parity）：先弹「复制/移动」选择再执行。只读态
    // 与旧行为一致静默忽略（transferBetween 的 canWrite 门禁前置到这里）。
    const list = pickSideEntries(from, payload.paths);
    if (!list.length || !canWrite.value) return;
    dropActionPending.value = { from, list, destPath: side === "left" ? path.value : rightPath.value };
    dropActionOpen.value = true;
    return;
  }
  // 审计#16：OS 文件拖入此前被静默忽略。上传恒落目标侧（双栏右栏；单栏为
  // 当前连接当前目录，同 P1-5「上传=传向远端」语义），复用既有 onUpload
  // 上传泵逐文件上传；双栏时拖到源侧（左栏）给出「请拖到目标侧」提示。
  const files = osDroppedFiles(event);
  if (!files.length) return;
  if (dualPane.value && side !== "right") {
    showNotice(t("dropToTargetPane"));
    return;
  }
  if (!canWrite.value) {
    showNotice(t("readOnly"));
    return;
  }
  void onUpload(files);
}

// ---- paste upload + 宿主级拖拽（对标 ssh 插件）---------------------------------

/** 宿主 fileTransfer 拖拽态（桌面端原生文件拖入 webview）：驱动全局放置提示。 */
const hostDragActive = ref(false);

/**
 * 剪贴板粘贴上传（Finder/Explorer「复制文件 → Ctrl/Cmd+V」，对标 ssh sftp 面板）。
 * 仅当剪贴板携带文件时拦截事件；文本/截图之外的纯文本粘贴完全放行，不影响
 * 路径、搜索、重命名等输入框。目标目录与工具栏上传一致（双栏=右栏，单栏=当前目录）。
 */
function onWorkspacePaste(event: ClipboardEvent) {
  const files = filesFromClipboard(event.clipboardData);
  if (!files.length) return;
  event.preventDefault();
  event.stopPropagation();
  if (!canWrite.value) {
    showNotice(t("readOnly"));
    return;
  }
  void onUpload(files);
}

/**
 * 宿主桥 onDrop（句柄对象，非 File）：与 OS 拖入同门禁，经 fileTransfer.read 走
 * 上传泵。宿主遍历目录后的条目带 relativePath（`/` 分隔、含文件名，首段 =
 * 拖入文件夹名，与 webkitRelativePath 同构）——拆段后与工具栏文件夹上传共用
 * 建树 + 分组冲突预检 + 统一上传泵；无相对路径的顶层文件落目标根。旧宿主
 * 两字段都不带，退化为平面上传，行为不变。
 */
function onHostFileDrop(files: Array<{ handleId: string; name: string; size: number; contentType: string; relativePath?: string }>, drop?: { truncated?: boolean }) {
  hostDragActive.value = false;
  if (!canWrite.value) {
    showNotice(t("readOnly"));
    return;
  }
  const fileTransfer = window.dbxPlugin.fileTransfer;
  if (!fileTransfer) return;
  // 宿主目录展开撞上限（如单文件夹 2000 文件）只交付前缀：明确提示而不是静默
  // 丢文件；完整上传指引工具栏「上传文件夹」选择器（浏览器枚举，无此限）。
  if (drop?.truncated) showNotice(t("hostDropTruncated"));
  void (async () => {
    // 0.1.81 扫描：预检与落点必须是同一 target——此前第二次 uploadTarget()
    // 重新取当前目录，冲突询问期间切换目录会把文件落进与预检不同的目录。
    const target = uploadTarget();
    // relativePath 拆段：末段 = 文件名，其余 = remoteDir（与 onUploadFolder 的
    // webkitRelativePath 拆法一致）。建树必须先于预检——planUpload 按 remoteDir
    // 分组列子目录清单，目录未建时列目录失败会静默跳过撞名检查。
    const items: Array<UploadQueueItem & { handleId: string }> = [];
    const dirs = new Set<string>();
    for (const file of files) {
      let name = file.name;
      let remoteDir = "";
      if (typeof file.relativePath === "string" && file.relativePath) {
        const segments = file.relativePath.split("/").filter(Boolean);
        const popped = segments.pop();
        if (!popped) continue;
        name = popped;
        remoteDir = segments.join("/");
      }
      if (remoteDir) dirs.add(remoteDir);
      items.push({ ...hostFileItem(fileTransfer, file), name, remoteDir: remoteDir || undefined });
    }
    await ensureRemoteDirs([...dirs].sort(dirDepthOrder), target);
    const planned = await planUpload(items, target);
    if (planned) await uploadHostFiles(planned, target);
    // 完成提示（afterUpload 的 Uploaded N）会覆盖横幅；丢文件警示比成功计数
    // 重要，管线正常结束后重弹，确保截断场景最后停在警示上。
    if (drop?.truncated) showNotice(t("hostDropTruncated"));
  })().catch(showError);
}

// ---- 传输同名冲突策略（对标 ssh 插件 downloadConflictPolicy 三档）--------------
// 一份设置同时管两个方向：上传在进入上传泵前预检（一次 list 目标目录），
// ask 档弹「覆盖/自动重命名/取消」；下载落盘把 overwrite 透传 sidecar，
// ask 档经 files/local/exists 探测后再询问；rename 是双方默认行为。

const conflictPolicy = ref<ConflictPolicy>(loadConflictPolicy());

const fileConflictOpen = ref(false);
const fileConflictMessage = ref("");
/** 并发冲突询问队列：上传与下载管线独立，可能同时触发撞名询问；
 * 0.1.81 扫描发现单 resolver 槽位被第二次询问覆盖后，第一批 promise 永久
 * 悬挂（上传/下载各挂死一个批次且目录不再刷新）。FIFO 排队逐个询问。 */
type FileConflictAsk = {
  resolve: (mode: "overwrite" | "rename" | undefined) => void;
  names: readonly string[];
};
const fileConflictQueue: FileConflictAsk[] = [];

/** 三键冲突询问：resolve 值 undefined = 用户取消（整批/整次放弃）。 */
function askFileConflict(names: readonly string[]): Promise<"overwrite" | "rename" | undefined> {
  return new Promise((resolve) => {
    fileConflictQueue.push({ resolve, names });
    syncFileConflictDialog();
  });
}

/** 弹窗状态跟随队首：队列非空才显示，文案描述当前询问的一批。 */
function syncFileConflictDialog() {
  const head = fileConflictQueue[0];
  fileConflictOpen.value = Boolean(head);
  if (head) {
    fileConflictMessage.value = t("conflictAskBody", { count: head.names.length, names: head.names.slice(0, 5).join(", ") });
  }
}

function settleFileConflictHead(mode: "overwrite" | "rename" | undefined) {
  fileConflictQueue.shift()?.resolve(mode);
  syncFileConflictDialog();
}

function onFileConflictChoose(mode: "overwrite" | "rename") {
  settleFileConflictHead(mode);
}

function onFileConflictCancel() {
  settleFileConflictHead(undefined);
}

/** 设置页保存链路（SettingsPanel transfer 页签统一「保存更改」触发）。 */
function onConflictPolicySave(policy: ConflictPolicy) {
  conflictPolicy.value = policy;
  persistConflictPolicy(policy);
  showNotice(t("conflictPolicySaved"));
}

/** 目标目录 + 队列项相对目录段 + 文件名 → 远端落点（文件夹上传的结构还原：
 * remoteDir 为 POSIX 相对路径，逐段 join 规避手写斜杠拼接）。 */
function uploadRemotePath(base: string, item: Pick<UploadQueueItem, "name" | "remoteDir">): string {
  let path = base;
  for (const segment of (item.remoteDir ?? "").split("/")) {
    if (segment) path = joinPath(path, segment);
  }
  return joinPath(path, item.name);
}

/** 上传预检：目标目录已有同名时按策略放行/改名/询问。列表失败时
 * overwrite/rename 档照旧放行（后端执行时兜底）；ask 档 fail-closed ——
 * 「撞名必须问过用户」的语义下，预检失败静默放行等于跳过询问直接覆盖，
 * 此时取消整批并提示（undefined = 取消）。文件夹上传按 remoteDir 分组，
 * 各子目录各自对目标清单查撞名。 */
async function planUpload<T extends UploadQueueItem>(items: readonly T[], target: UploadTarget): Promise<readonly T[] | undefined> {
  if (!items.length || conflictPolicy.value === "overwrite") return items;
  const groups = groupByRemoteDir(items);
  const existing = new Map<string, Set<string>>();
  try {
    await Promise.all(
      [...groups.keys()].map(async (dir) => {
        const listing = await fetchListing(dir ? uploadRemotePath(target.path, { name: "", remoteDir: dir }) : target.path, target.connectionId ?? connectionId.value, { pill: false });
        existing.set(dir, new Set(listing.entries.map((entry) => entry.name)));
      }),
    );
  } catch {
    if (conflictPolicy.value === "ask") {
      showError(t("uploadPrecheckFailed"));
      return undefined;
    }
    return items;
  }
  const conflicts = items.filter((item) => existing.get(item.remoteDir ?? "")?.has(item.name));
  if (!conflicts.length) return items;
  let mode: "rename" | "overwrite";
  if (conflictPolicy.value === "rename") {
    mode = "rename";
  } else {
    // 文件夹上传的撞名带相对目录前缀，弹窗里能区分是哪个子目录下的文件。
    const chosen = await askFileConflict(conflicts.map((item) => (item.remoteDir ? `${item.remoteDir}/${item.name}` : item.name)));
    if (!chosen) return undefined;
    mode = chosen;
  }
  // 改名在各目录组内独立进行（不跨目录让位）。
  return [...groups.entries()].flatMap(([dir, group]) => resolveUploadNames(group, existing.get(dir) ?? new Set(), mode));
}

// ---- transfers ---------------------------------------------------------------

const CHUNK_SIZE = 256 * 1024;

function registerJob(job: TransferJob) {
  tracker.register(job);
}

function writeU64(bytes: Uint8Array, value: number) {
  new DataView(bytes.buffer).setBigUint64(0, BigInt(value), false);
}

/** 上传目标（P1-5）：上传=传向远端。双栏固定右栏（远端目标面），单栏为当前连接当前目录。 */
function uploadTarget(): UploadTarget {
  const target = resolveUploadTarget({
    dualPane: dualPane.value,
    leftPath: path.value,
    rightPath: rightPath.value,
    leftConnectionId: sideConnectionId("left"),
    rightConnectionId: sideConnectionId("right"),
  });
  return { ...target, connectionId: target.connectionId ?? connectionId.value };
}

async function uploadSource(item: UploadQueueItem, target: UploadTarget) {
  // P1-5 上传方向语义：上传=传向远端（对标 FileZilla/tiny-rdm）。双栏时固定
  // 落到目标栏（右栏连接面恒为远端，不含本地 __local__）；单栏时落到当前
  // 连接的当前目录（原行为）。不再固定写左栏——双栏默认左栏是本地面板，
  // 把「上传」写进本地盘与直觉相反。
  const remotePath = uploadRemotePath(target.path, item);
  const startParams: Record<string, unknown> = { remotePath, size: item.size };
  if (target.connectionId) startParams.connectionId = target.connectionId;
  const start = await call<{ taskId: string; chunkSize?: number }>("files/upload/start", startParams);
  const taskId = start.taskId;
  const chunkSize = start.chunkSize && start.chunkSize > 0 ? start.chunkSize : CHUNK_SIZE;
  const cancelFlag = { canceled: false };
  pumpCancelFlags.set(taskId, cancelFlag);
  registerJob({
    jobId: taskId,
    taskId,
    connectionId: target.connectionId ?? connectionId.value,
    kind: "upload",
    remotePath,
    state: "running",
    size: item.size,
    transferred: 0,
    updatedAt: Date.now(),
  });
  try {
    let offset = 0;
    while (offset < item.size) {
      // R5-P2-4：泵级取消检查点——置 canceled 终态并终止循环，不再读/发后续分片。
      if (cancelFlag.canceled) {
        tracker.onProgress({ jobId: taskId, taskId, state: "canceled", transferred: offset });
        throw new TransferCanceled();
      }
      const chunk = await item.readChunk(offset, chunkSize);
      if (!chunk.byteLength) throw new Error("local file ended before its declared size");
      const payload = new Uint8Array(8 + chunk.byteLength);
      writeU64(payload, offset);
      payload.set(chunk, 8);
      await window.dbxPlugin.sendBinary(`files/upload/${taskId}`, payload);
      offset += chunk.byteLength;
      // M-7 背压窗口（0.1.89 review）：sendBinary 即发即忘（issue#6-5），
      // 没有窗口时 GB 级文件按内存速度入队，整个文件都可能缓冲进宿主桥
      // 队列（下载侧有 FRAME_QUEUE_MAX_BYTES 对称防线，上传侧此前没有）。
      // 以 sidecar 权威进度为信用：在途未确认超限即暂停读盘/入队，等进度
      // 事件或 5s 轮询推进。桥彻底断死时窗口不会自行打开——取消检查点
      // 每轮仍生效，B2 再给等待加 deadline 兜底（UPLOAD_BACKPRESSURE_
      // DEADLINE_MS，超时即走下方 catch 的既有失败路径，不再无限空转；
      // upload/finish 的 30min 超时只罩得住走到 finish 的任务）。
      const backpressureDeadline = Date.now() + UPLOAD_BACKPRESSURE_DEADLINE_MS;
      while (offset - (tracker.jobs[taskId]?.transferred ?? 0) > UPLOAD_INFLIGHT_WINDOW_BYTES) {
        if (cancelFlag.canceled) break;
        if (Date.now() >= backpressureDeadline) throw new Error("upload stalled: transfer progress timed out");
        await new Promise((resolve) => setTimeout(resolve, UPLOAD_BACKPRESSURE_POLL_MS));
      }
      // issue#6-5：上传进度以 sidecar 收到的权威字节为准（节流事件 + 5s 轮询
      // 兜底），不再上报本地已入队的 offset——宿主 sendBinary 即发即忘，本地
      // offset 按内存速度跑到 100%（视频里 265 MiB/s 的假速度），真实网络
      // 写入远未完成，进度条严重失真。
    }
    await window.dbxPlugin.invoke("files/upload/finish", { taskId }, { timeoutMs: 30 * 60 * 1000 });
    tracker.onProgress({ jobId: taskId, taskId, state: "completed", transferred: item.size });
  } catch (cause) {
    // 已取消：终态已置，不再重复报错/请 sidecar 取消（cancelTransfer 已处理）。
    if (cause instanceof TransferCanceled) return;
    tracker.onProgress({ jobId: taskId, taskId, state: "failed", error: errorMessage(cause) });
    await window.dbxPlugin.invoke("files/transfer/cancel", { taskId }).catch(() => undefined);
    throw cause;
  } finally {
    pumpCancelFlags.delete(taskId);
  }
}

/** 上传后刷新目标栏并按目标路径提示（P1-5）：双栏刷新右栏，单栏刷新左栏。 */
async function afterUpload(count: number, target: UploadTarget, hadFailure = false) {
  // 单栏刷新成功时 loadDirectory 会清理 error；保存本批次最后一个上传错误，
  // 避免权限失败在目录刷新后变成“无提示”。失败批次也不显示成功 notice。
  const uploadError = hadFailure ? error.value : "";
  if (dualPane.value) await loadRightDirectory().catch(() => undefined);
  else await loadDirectory().catch(() => undefined);
  // 文件夹上传会在目标栏当前目录建目录树，同样要同步目录树。
  syncTreeAfterMutation(dualPane.value ? "right" : "left");
  if (hadFailure && uploadError) error.value = uploadError;
  refreshAuditPanel();
  if (count && !hadFailure) showNotice(t("uploaded", { count, path: target.path }));
}

/** 本地 File → 上传队列项：名字与内容源解耦，冲突改名只动 name。 */
function localFileItem(file: File): UploadQueueItem {
  return {
    name: file.name,
    size: file.size,
    readChunk: async (offset, length) => new Uint8Array(await file.slice(offset, offset + length).arrayBuffer()),
  };
}

/** 宿主句柄 → 上传队列项（保留 handleId 供 finally 释放）。 */
function hostFileItem(fileTransfer: NonNullable<typeof window.dbxPlugin.fileTransfer>, file: { handleId: string; name: string; size: number }): UploadQueueItem & { handleId: string } {
  return {
    handleId: file.handleId,
    name: file.name,
    size: file.size,
    readChunk: async (offset, length) => {
      const result = await fileTransfer.read(file.handleId, offset, length);
      return window.dbxPlugin.decodeBase64(result.dataBase64);
    },
  };
}

/** 上传泵（冲突解析后的统一执行段）：逐文件 uploadSource。
 * issue#6-3：只统计真正成功的文件数，取消即终止整批。 */
async function uploadItems(items: readonly UploadQueueItem[], target: UploadTarget) {
  let uploaded = 0;
  let hadFailure = false;
  for (const item of items) {
    try {
      await uploadSource(item, target);
      uploaded += 1;
    } catch (cause) {
      // R5-P2-4：用户取消当前文件后不再继续上传剩余文件（也不补「已上传 N 个」）。
      if (cause instanceof TransferCanceled) return;
      hadFailure = true;
      showError(cause);
    }
  }
  await afterUpload(uploaded, target, hadFailure);
}

async function uploadLocalFiles(files: readonly File[], target: UploadTarget) {
  await uploadItems(files.map(localFileItem), target);
}

/** 文件夹上传：按层级先建远端目录树（rclone mkdir 缺目录才创建，已存在 =
 * 目录合并语义），父先于子；目标根不建（正在浏览，必然已存在）。 */
async function ensureRemoteDirs(dirs: readonly string[], target: UploadTarget) {
  for (const dir of dirs) {
    if (!dir) continue;
    await call("files/mkdir", { path: uploadRemotePath(target.path, { name: "", remoteDir: dir }), connectionId: target.connectionId }).catch((cause) => {
      // exists 类报错按合并语义放行；其余抛出终止整批并给出明确错误。
      if (!/exist|already/i.test(errorMessage(cause))) throw cause;
    });
  }
}

/** 建目录顺序：深度升序（父先于子），同深度按名稳定。 */
const dirDepthOrder = (a: string, b: string) => a.split("/").length - b.split("/").length || a.localeCompare(b);

/** 文件夹上传（webkitdirectory 原生选择器，web 与桌面宿主同路径）：按
 * webkitRelativePath 还原目录结构——首段是所选文件夹名，最终落到
 * target/<folder>/…；建树后逐文件走统一上传泵，冲突策略与平面上传一致
 * （planUpload 按 remoteDir 分组预检）。 */
async function onUploadFolder(files: readonly File[]) {
  if (!canWrite.value || !files.length) return;
  const target = uploadTarget();
  const items: UploadQueueItem[] = [];
  const dirs = new Set<string>();
  for (const file of files) {
    const relative = (file as File & { webkitRelativePath?: string }).webkitRelativePath || file.name;
    const segments = relative.split("/").filter(Boolean);
    const name = segments.pop();
    if (!name) continue;
    const remoteDir = segments.join("/");
    dirs.add(remoteDir);
    items.push({ ...localFileItem(file), name, remoteDir });
  }
  try {
    await ensureRemoteDirs([...dirs].sort(dirDepthOrder), target);
    const planned = await planUpload(items, target);
    if (planned) await uploadItems(planned, target);
  } catch (cause) {
    showError(cause);
  }
}

/** 宿主文件桥读盘失败判定（对标 ssh 仓库 PR #92，issue #83/#79：宿主句柄
 * 失效会以 "unknown plugin file handle" 之类原始英文错误直达用户）。 */
function isHostBridgeReadFailure(cause: unknown): boolean {
  if (!(cause instanceof Error)) return false;
  const code = (cause as Error & { code?: unknown }).code;
  return code === "upload-read-failed" || /file handle/i.test(cause.message);
}

/** 桥接不可用时的兜底：提示后自动打开 webview 原生文件选择器（File API，
 * 不依赖宿主句柄），上传仍可完成。 */
function fallbackToNativeUploadPicker() {
  showNotice(t("uploadBridgeFallback"));
  fileToolbarRef.value?.openNativePicker();
}

async function uploadHostFiles(items: ReadonlyArray<UploadQueueItem & { handleId: string }>, target: UploadTarget) {
  const fileTransfer = window.dbxPlugin.fileTransfer;
  if (!fileTransfer) return;
  // issue#6-3：同 uploadLocalFiles——成功计数替代「按总数报成功」。
  let uploaded = 0;
  let hadFailure = false;
  for (const item of items) {
    const handleId = item.handleId;
    try {
      await uploadSource(item, target);
      uploaded += 1;
    } catch (cause) {
      // R5-P2-4：同 uploadLocalFiles——取消即终止整个批量上传（handle 释放由
      // finally 统一处理）。
      if (cause instanceof TransferCanceled) return;
      hadFailure = true;
      // 桥接读盘失败（如 unknown plugin file handle）不再直接走死：转成带
      // 文件名的可读提示，剩余文件改由原生选择器重新挑（原 code 保留）。
      if (isHostBridgeReadFailure(cause)) {
        const code = (cause as Error & { code?: unknown }).code;
        showError(Object.assign(new Error(t("uploadBridgeReadFailed", { name: item.name })), { code, cause }));
        await afterUpload(uploaded, target, true);
        fallbackToNativeUploadPicker();
        return;
      }
      showError(cause);
    } finally {
      await fileTransfer.cancel(handleId).catch(() => undefined);
    }
  }
  await afterUpload(uploaded, target, hadFailure);
}

async function onUpload(files: File[] | null) {
  if (!canWrite.value) return;
  const target = uploadTarget();
  if (files === null) {
    const fileTransfer = window.dbxPlugin.fileTransfer;
    if (!fileTransfer) return;
    try {
      const picked = await fileTransfer.pick({ multiple: true });
      // 同名冲突预检（planUpload）在 pick 之后、进入上传泵之前执行。
      const items = await planUpload(picked.files.map((file) => hostFileItem(fileTransfer, file)), target);
      if (items) await uploadHostFiles(items, target);
    } catch (cause) {
      // pick 就失败（同一宿主桥故障）同样回退原生选择器，而非弹原始错误。
      if (isHostBridgeReadFailure(cause)) {
        fallbackToNativeUploadPicker();
        return;
      }
      showError(cause);
    }
    return;
  }
  const items = await planUpload(files.map(localFileItem), target);
  if (items) await uploadItems(items, target);
}

/** @returns true=下载完成；false=失败或用户取消（批量循环据此决定是否弹
 *  成功提示——0.1.81 扫描：此前循环无视单项目结果，全败仍弹「已下载」）。 */
async function downloadEntry(entry: FileEntry, side: PaneSide = "left", id = sideConnectionId(side) ?? connectionId.value): Promise<boolean> {
  const fileTransfer = window.dbxPlugin.fileTransfer;
  let taskId: string | undefined;
  // R5-P2-4：泵级取消标志（cancelTransfer 置位 + releaseFrames 打断帧等待）。
  const cancelFlag = { canceled: false };
  let channel: string | undefined;
  // 桌面端优先 sidecar 本机落盘：完成的下载保留经过校验的 localPath，
  // 传输面板才能提供「定位/打开」，历史重开也能恢复。本地落盘不可用
  // （web/docker）时回退宿主 fileTransfer 保存对话框，再退宿主 host.saveFile
  // 单次落盘（沙箱 iframe 内 <a download> 会被静默丢弃，禁止该兜底）。
  const local = await probeLocalCapabilities();
  const saveToLocal = !!local?.canSaveLocal;
  const hostTransfer = saveToLocal ? undefined : fileTransfer;
  // 同名冲突（下载落盘方向，对标 ssh 插件三档）：overwrite 直接透传 sidecar；
  // ask 先本地探测（files/local/exists，dir 语义与落盘一致），撞名才询问；
  // rename（默认）走 sidecar 的 `name (n).ext` 让位命名。用户取消 = 整次下载
  // 不发生（对标 ssh downloadEntry 的取消语义）。
  let downloadConflict: string | undefined;
  if (saveToLocal && conflictPolicy.value !== "rename") {
    const downloadDir = saveDirDraft.value.trim();
    if (conflictPolicy.value === "overwrite") {
      downloadConflict = "overwrite";
    } else {
      try {
        const probe = await call<{ exists: boolean }>("files/local/exists", {
          dir: downloadDir || undefined,
          name: entry.name,
        });
        if (probe.exists) {
          const chosen = await askFileConflict([entry.name]);
          if (!chosen) return false;
          if (chosen === "overwrite") downloadConflict = "overwrite";
        }
      } catch {
        // 探测失败不阻断：交由 sidecar 默认让位命名兜底。
      }
    }
  }
  try {
    const startParams: Record<string, unknown> = { remotePath: entry.path, connectionId: id };
    if (saveToLocal) {
      startParams.saveToLocal = true;
      const downloadDir = saveDirDraft.value.trim();
      if (downloadDir) startParams.downloadDir = downloadDir;
      if (downloadConflict) startParams.conflict = downloadConflict;
    }
    const info = await call<{ taskId: string; size: number; fileName?: string; chunkSize?: number }>("files/download/start", startParams);
    taskId = info.taskId;
    pumpCancelFlags.set(taskId, cancelFlag);
    channel = `files/download/${taskId}`;
    const size = info.size;
    // 0.1.81 扫描：host.saveFile 兜底路径此前收完全部字节才在 saveHostFile
    // 里检查上限——超大文件白白耗尽内存与流量后失败。start 响应已知 size，
    // 提前拒绝并撤销 sidecar 任务。
    if (!saveToLocal && !hostTransfer && size > HOST_SAVE_MAX_BYTES) {
      await call("files/transfer/cancel", { taskId }).catch(() => undefined);
      throw new Error(t("localSaveTooLarge", { size: formatBytes(size), limit: formatBytes(HOST_SAVE_MAX_BYTES) }));
    }
    registerJob({
      jobId: taskId,
      taskId,
      connectionId: id,
      kind: "download",
      remotePath: entry.path,
      state: "running",
      size,
      transferred: 0,
      updatedAt: Date.now(),
    });
    // 泵式下载：sidecar 在 start 后自行按 offset 顺序推送
    // files/download/{taskId} 帧（8 字节 BE offset + <=256KiB），前端只收帧。
    // saveToLocal 时字节由 sidecar 写盘（前端纯跟进度）；否则宿主 beginSave
    // 分块写，或无 fileTransfer 宿主退 host.saveFile 单次落盘。
    // 契约（对标 ssh）：用户取消原生保存对话框时 beginSave 返回 null——必须
    // 立刻终止整次下载并释放 sidecar 任务；否则 target=null 会滑进兜底分支，
    // 最终提示成功却没有任何文件落盘。
    const target = hostTransfer ? (await hostTransfer.beginSave({ name: info.fileName ?? entry.name, size })) ?? undefined : undefined;
    if (hostTransfer && !target) {
      cancelFlag.canceled = true;
      await call("files/transfer/cancel", { taskId }).catch(() => undefined);
      throw new TransferCanceled();
    }
    const chunks = saveToLocal ? undefined : target ? undefined : ([] as Uint8Array[]);
    let offset = 0;
    while (offset < size) {
      // R5-P2-4：泵级取消检查点——等待中的帧由 cancelTransfer 的 releaseFrames
      // 拒绝（TransferCanceled 语义走 canceled 终态），不再写后续分块。
      if (cancelFlag.canceled) throw new TransferCanceled();
      const chunk = await waitForFrame(channel, offset);
      if (!chunk.data.byteLength) throw new Error("download frame carried no data");
      if (chunks) {
        chunks.push(chunk.data);
        offset += chunk.data.byteLength;
      } else if (target) {
        const write = await hostTransfer!.write(target.handleId, chunk.offset, chunk.data);
        offset = Math.max(offset + chunk.data.byteLength, write.nextOffset);
      } else {
        // saveToLocal：字节已在 sidecar 侧写入暂存文件，这里只跟进进度。
        offset += chunk.data.byteLength;
      }
      tracker.onProgress({ jobId: taskId, taskId, state: "running", transferred: offset });
    }
    let localPath: string | undefined;
    if (target) {
      await hostTransfer!.finish(target.handleId);
    } else if (chunks) {
      await saveHostFile(chunks, info.fileName ?? entry.name);
    }
    const finishResult = await call<{ localPath?: string }>("files/download/finish", { taskId });
    localPath = finishResult?.localPath;
    releaseFrames(channel);
    tracker.onProgress({ jobId: taskId, taskId, state: "completed", transferred: size, localPath });
    if (localPath) showNotice(t("downloadedTo", { name: info.fileName ?? entry.name, path: localPath }));
    else showNotice(t("downloaded", { name: info.fileName ?? entry.name }));
    return true;
  } catch (cause) {
    // 下载泵失败同样落终态（此前漏标，job 会永远停在 running）；取消走
    // canceled 终态（无 error 文案、不弹横幅），失败仍落 failed。
    if (taskId) {
      const canceled = cause instanceof TransferCanceled || cancelFlag.canceled;
      tracker.onProgress({ jobId: taskId, taskId, state: canceled ? "canceled" : "failed", error: canceled ? undefined : errorMessage(cause) });
    }
    if (!(cause instanceof TransferCanceled || cancelFlag.canceled)) showError(cause);
    return false;
  } finally {
    if (channel) releaseFrames(channel);
    if (taskId) pumpCancelFlags.delete(taskId);
  }
}

// 宿主单次落盘上限（宿主 pluginHostBridge MAX_BRIDGE_SAVE_BYTES）：超出时明确
// 报错，绝不回退 iframe 内 <a download>——sandbox="allow-scripts" 下该动作被
// 浏览器静默丢弃（无报错、无下载事件），正是「提示下载成功但本机没有文件」
// 的根因（对标 ssh 插件 issue #93）。
const HOST_SAVE_MAX_BYTES = 512 * 1024 * 1024;

/**
 * 无 fileTransfer 宿主（旧 DBX 与 web/docker 宿主）的下载落盘路径：整包字节
 * 交宿主顶层页面（host.saveFile，Host API 1.1）保存。宿主顶层文档不受插件
 * iframe 的 sandbox 约束；桌面端同时弹原生保存对话框，用户取消返回 null
 * （按取消语义终止，不提示成功）。
 */
async function saveHostFile(chunks: Uint8Array[], fileName: string): Promise<void> {
  if (!window.dbxPlugin.saveFile) throw new Error(t("localSaveUnavailable"));
  const total = chunks.reduce((sum, chunk) => sum + chunk.byteLength, 0);
  if (total > HOST_SAVE_MAX_BYTES) {
    throw new Error(t("localSaveTooLarge", { size: formatBytes(total), limit: formatBytes(HOST_SAVE_MAX_BYTES) }));
  }
  // host.saveFile 是单次整包桥：先把分块按序合并成一块再交付。
  const merged = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    merged.set(chunk, offset);
    offset += chunk.byteLength;
  }
  const saved = await window.dbxPlugin.saveFile({ fileName, contentType: "application/octet-stream" }, merged);
  if (!saved) throw new TransferCanceled();
}

// issue #92：下载选中项的统一入口（工具栏「下载」/多选右键「下载选中项」）。
// 此前只认文件、目录被静默过滤——只选目录时只弹「没有可下载的文件」
// （issue #92 截图即该提示）。目录走既有打包下载管道（files/archiveDownload，
// 右键「打包下载」同款；后端管线对各协议等价，FTP/SFTP/S3 均可用）：
// 混选时文件逐项直下、目录打包，两类都为空才提示。
async function downloadMixedSelection(entries: FileEntry[], side: PaneSide) {
  const id = sideConnectionId(side) ?? connectionId.value;
  const files = entries.filter((entry) => entry.kind === "file");
  const dirs = entries.filter((entry) => entry.kind === "directory");
  if (!files.length && !dirs.length) {
    showNotice(t("downloadNoneSelected"));
    return;
  }
  for (const entry of files) {
    await downloadEntry(entry, side, id);
  }
  if (dirs.length) await archiveDownloadDirs(dirs, side);
}

async function downloadSelection(side: PaneSide = "left") {
  // R3-P1-2：按活动栏解析选择集（此前只读左栏，右栏选中时工具栏下载灰置）。
  const pool = side === "right" ? rightSorted.value : sortedEntries.value;
  const sel = side === "right" ? rightSelection.value : selection.value;
  // issue #82：sel 元素是条目身份 key（kind+path）——同名共存时只下载用户选中的实体。
  const picked = pool.filter((entry) => sel.includes(entryKey(entry)));
  await downloadMixedSelection(picked, side);
}

function onPreviewDownload(target: string | null) {
  if (!target) return;
  // 预览内下载必须落在打开预览的那一栏：双栏镜像目录下同名 path 在另一栏
  // 是另一个连接上的另一个文件，不能按「右栏是否含该 path」猜 side，也
  // 不能在预览栏缺失时退回另一栏（连接对不上 → 404 或下到别的文件）。
  const fromPreview = previewSide.value === "right" ? rightSorted.value : sortedEntries.value;
  const entry = fromPreview.find((item) => item.path === target);
  if (entry) void downloadEntry(entry, previewSide.value);
}

function onPreviewSaved() {
  void loadDirectory().catch(() => undefined);
  if (dualPane.value) void loadRightDirectory().catch(() => undefined);
  showNotice(t("saved"));
}

async function cancelTransfer(jobId: string) {
  // R3-P2-9：本地伪 job 取消走本地标志（真实中断 runBatch），不再调
  // files/transfer/cancel——sidecar 无该 job 记录仍返回 success（假成功）。
  const batchFlag = batchCancelFlags.get(jobId);
  // R5-P2-4：上传/下载泵取消同样本地置位（泵循环在下一个分片检查点终止并
  // 落 canceled 终态）；下载泵的等待中帧由 releaseFrames 立即打断。这类 job
  // 在 sidecar 有真实记录（start 已建），额外调 cancel 释放 sidecar 侧资源。
  const pumpFlag = pumpCancelFlags.get(jobId);
  if (batchFlag) batchFlag.canceled = true;
  if (pumpFlag) {
    pumpFlag.canceled = true;
    // 真实 sidecar 上 start 已建 job，取消以释放 sidecar 侧资源（mock 无记录
    // 返回 success，同样无害）；下载泵的等待中帧由 releaseFrames 立即打断。
    await call("files/transfer/cancel", { taskId: jobId }).catch(() => undefined);
    if (frameQueue.has(`files/download/${jobId}`) || frameWaiters.has(`files/download/${jobId}`)) {
      releaseFrames(`files/download/${jobId}`);
    }
  }
  if (!batchFlag && !pumpFlag) {
    try {
      await call("files/transfer/cancel", { taskId: jobId });
      showNotice(t("jobCanceled"));
    } catch (cause) {
      showError(cause);
    }
  } else {
    showNotice(t("jobCanceled"));
  }
  void tracker.refresh(invokeAdapter);
}

/** 清理传输历史（P-FILES ⑥）：sidecar 清持久化历史 + 内存完成态 job，本地同步清。
 * 审计中#15：清空不可恢复，接入 ConfirmDialog 二次确认（transferHistoryConfirmOpen）。 */
const transferHistoryConfirmOpen = ref(false);

// ---- 计划任务动作（files/schedule/*）----------------------------------------
async function refreshSchedules() {
  try {
    const [list, history] = await Promise.all([
      schedulesApi.list(),
      schedulesApi.history(undefined, 200),
    ]);
    scheduleTasks.value = list.tasks ?? [];
    scheduleRuns.value = history.runs ?? [];
  } catch (cause) {
    // 旧 sidecar 无 files/schedule/*：页签保持空态，不弹错误。
    if (!isMethodMissing(cause)) showError(cause);
  }
}

/** files/schedule/run 事件的运行记录合并（running 先到，终态原位覆盖）。 */
function upsertScheduleRun(run: ScheduleRun): void {
  const index = scheduleRuns.value.findIndex((entry) => entry.runId === run.runId);
  if (index >= 0) scheduleRuns.value.splice(index, 1, run);
  else scheduleRuns.value = [run, ...scheduleRuns.value];
}

// 计划任务终态可见性（0.1.89 review）：failed/skipped 只落 dock 页签等于
// 静默失败——对备份功能是最危险的形态（用户以为有备份）。与传输失败同
// 语义升全局错误条；同一任务的连续同状态失败只提醒一次（成功即清），
// 防止分钟级 cron 在断连时刷屏。
const scheduleRunNoticeSeen = new Map<string, string>();
function surfaceScheduleRunOutcome(run: ScheduleRun): void {
  if (run.status !== "failed" && run.status !== "skipped") {
    scheduleRunNoticeSeen.delete(run.taskId);
    return;
  }
  if (scheduleRunNoticeSeen.get(run.taskId) === run.status) return;
  scheduleRunNoticeSeen.set(run.taskId, run.status);
  const name = scheduleTasks.value.find((task) => task.id === run.taskId)?.name ?? run.taskId;
  showError({
    key: run.status === "failed" ? "scheduleRunFailedNotice" : "scheduleRunSkippedNotice",
    values: { name, error: run.error ?? "" },
  });
}

function openScheduleCreate(): void {
  scheduleDialogTask.value = null;
  scheduleDialogOpen.value = true;
}

function openScheduleEdit(task: ScheduleTask): void {
  scheduleDialogTask.value = task;
  scheduleDialogOpen.value = true;
}

async function onScheduleConfirm(draft: ScheduleDraft): Promise<void> {
  scheduleBusy.value = true;
  try {
    if (draft.id) {
      const existing = scheduleTasks.value.find((task) => task.id === draft.id);
      if (!existing) {
        // 任务在编辑期间已被并发删除（面板推送整体替换）：update 是全量
        // 替换，缺 createdAt/bisyncResyncDone 等运行时字段只会换来一条
        // 后端拒绝，直接提示用户任务已不存在。
        showError({ key: "scheduleTaskMissing" });
        scheduleDialogOpen.value = false;
        return;
      }
      await schedulesApi.update({ ...existing, ...draft });
    } else {
      await schedulesApi.create(draft);
    }
    showNotice(t("scheduleSavedNotice", { name: draft.name }));
    scheduleDialogOpen.value = false;
    // 推送事件(changed)为主,这里再拉一次兜底:事件丢失/旧宿主不吃影子时面板仍一致。
    void refreshSchedules();
  } catch (cause) {
    showError(cause);
  } finally {
    scheduleBusy.value = false;
  }
}

async function onScheduleDelete(task: ScheduleTask): Promise<void> {
  const name = task.name;
  scheduleDeleteTarget.value = null;
  try {
    await schedulesApi.remove(task.id);
    showNotice(t("scheduleDeletedNotice", { name }));
  } catch (cause) {
    showError(cause);
  }
}

async function onScheduleRunNow(task: ScheduleTask): Promise<void> {
  try {
    await schedulesApi.runNow(task.id);
    showNotice(t("scheduleRunStartedNotice", { name: task.name }));
    void refreshSchedules();
  } catch (cause) {
    showError(cause);
  }
}

async function onScheduleCancelRun(task: ScheduleTask): Promise<void> {
  try {
    await schedulesApi.cancel(task.id);
    showNotice(t("scheduleCancelNotice", { name: task.name }));
  } catch (cause) {
    showError(cause);
  }
}

/** 启停开关：乐观更新，失败回滚（update 是全量替换，直接回传任务对象）。 */
async function onScheduleToggle(task: ScheduleTask, enabled: boolean): Promise<void> {
  const previous = task.enabled;
  task.enabled = enabled;
  try {
    await schedulesApi.update({ ...task, enabled });
  } catch (cause) {
    // 乐观写落在面板对象上；若期间 files/schedule/changed 推送整体替换了
    // scheduleTasks，按 id 重找存活行回滚（写回死对象等于没回滚），随后
    // 再拉一次以服务端为准。
    (scheduleTasks.value.find((row) => row.id === task.id) ?? task).enabled = previous;
    void refreshSchedules();
    showError(cause);
  }
}

// dockOpen 一并依赖（0.1.89 review）：schedules 页签开着时关掉 dock 再重
// 开，dockTab 值不变、单看它的 watch 不触发，面板会展示陈旧列表——事件
// 通道丢失/旧宿主不吃影子时没有兜底，重开即重拉。另加低频兜底轮询：
// sidecar 的 schedule 事件槽只存最近一个请求方，web/docker 多页签共享
// sidecar 时本页签收不到推送会静默陈旧（60s 成本可忽略）。
let schedulesFallbackTimer: ReturnType<typeof setInterval> | null = null;
watch([dockOpen, dockTab], ([open, tab]) => {
  if (open && tab === "schedules") {
    void refreshSchedules();
    if (schedulesFallbackTimer === null) {
      schedulesFallbackTimer = setInterval(() => void refreshSchedules(), 60_000);
    }
    return;
  }
  if (schedulesFallbackTimer !== null) {
    clearInterval(schedulesFallbackTimer);
    schedulesFallbackTimer = null;
  }
});
async function clearTransferHistory() {
  try {
    await call("files/transfers/clear", {});
    tracker.clearFinished();
    showNotice(t("historyCleared"));
  } catch (cause) {
    showError(cause);
  }
}

/** 单条删除传输记录（对标 ssh 面板 + 新增）：sidecar 三面齐删，本地同步移除。 */
async function deleteTransferRecord(jobId: string) {
  try {
    await call("files/transfers/delete", { taskId: jobId });
    tracker.remove(jobId);
    transferRetryParams.delete(jobId);
    showNotice(t("recordDeleted"));
  } catch (cause) {
    showError(cause);
  }
}

// —— 下载本机落盘（对标 ssh 插件 local_downloads）———————————————

// canSaveLocal=false（web/docker / 宿主无下载目录）时回退宿主 fileTransfer
// 保存或浏览器 <a download>。结果按工作台生命周期缓存。
let localCapabilities: Promise<{ canSaveLocal: boolean; downloadsDir: string } | undefined> | undefined;
const localDownloadDir = ref("");
const canSaveLocal = ref(false);
// 宿主切到 web（canSaveLocal=false）时挂载分类/入口消失：当前分类回落到下载。
watch(canSaveLocal, (can) => {
  if (!can && settingsCategory.value === "mounts") settingsCategory.value = "downloads";
});
/** sidecar 平台标签（macos/windows/linux/other），驱动「打开方式」预设与文案。 */
const localPlatform = ref("");
function probeLocalCapabilities() {
  if (!localCapabilities) {
    localCapabilities = window.dbxPlugin
      .invoke<{ canSaveLocal: boolean; downloadsDir: string; platform?: string }>("files/local/capabilities")
      .then((result) => {
        localDownloadDir.value = result.downloadsDir || "";
        canSaveLocal.value = !!result.canSaveLocal;
        localPlatform.value = result.platform || "";
        return result;
      })
      .catch(() => {
        // 0.1.81 扫描：失败不缓存——sidecar 未就绪时启动会把已 rejection 的
        // promise 永久存进 ??= 槽位，挂载/本机落盘/打开方式整会话消失且无
        // 重试。清空槽位让下次调用重新探测。
        localCapabilities = undefined;
        return undefined;
      });
  }
  return localCapabilities;
}

// —— 平台「打开方式」预设（issue #11 延伸）——————————————————————
// files/local/detect-apps 只回报告本机真实存在的候选（WPS/Excel/LibreOffice/...
// 按平台默认安装路径探测）；方法缺失（旧 sidecar）时整组隐藏，手动输入仍可用。
interface AppPreset {
  id: string;
  name: string;
  path: string;
}
const appPresets = ref<AppPreset[]>([]);
async function probeAppPresets() {
  try {
    const result = await window.dbxPlugin.invoke<{ apps?: AppPreset[] }>("files/local/detect-apps");
    appPresets.value = Array.isArray(result.apps) ? result.apps : [];
  } catch {
    appPresets.value = [];
  }
}

/** 「保存到」偏好（localStorage），空串 = 跟随 sidecar 默认下载目录。 */
const saveDirDraft = ref(loadDownloadDir());
const saveDirError = ref("");
let saveDirValidationSerial = 0;
// ---- 深度搜索（files/search，远端递归；回车触发，当前目录即时过滤不受影响）----
const deepSearchOpen = ref(false);
const deepSearchSide = ref<PaneSide>("left");
const deepSearchBusy = ref(false);
const deepSearchResults = ref<Array<{ path: string; size: number; modifiedAt: string }>>([]);
const deepSearchTruncated = ref(false);
/** 键盘 ↑↓ 选中的结果行（-1 = 未选）；Enter 打开选中项或发起搜索。 */
const deepSearchIndex = ref(-1);

/** 回车触发：从该栏当前目录递归搜索文件名子串。 */
// 0.1.81 扫描（对抗复核 #8）：请求序号让慢的旧响应整包作废；
// deepSearchSearchedTerm 记录当前结果对应的查询词，供 Enter 判断
// 「改了词要重搜，没改词才打开旧选中项」。
let deepSearchToken = 0;
const deepSearchSearchedTerm = ref("");

async function runDeepSearch(side: PaneSide, query: string) {
  const term = query.trim();
  if (!term) return;
  const id = sideConnectionId(side) ?? connectionId.value;
  const token = ++deepSearchToken;
  deepSearchSearchedTerm.value = term;
  deepSearchOpen.value = true;
  deepSearchSide.value = side;
  deepSearchBusy.value = true;
  deepSearchResults.value = [];
  deepSearchTruncated.value = false;
  try {
    const result = await call<{ entries: Array<{ path: string; size: number; modifiedAt: string }>; truncated: boolean }>(
      "files/search",
      { connectionId: id, root: paneDirPath(side), pattern: term },
    );
    if (token !== deepSearchToken) return;
    deepSearchResults.value = result.entries ?? [];
    deepSearchTruncated.value = Boolean(result.truncated);
    deepSearchIndex.value = result.entries?.length ? 0 : -1;
  } catch (cause) {
    if (token !== deepSearchToken) return;
    deepSearchOpen.value = false;
    showError(cause);
  } finally {
    if (token === deepSearchToken) deepSearchBusy.value = false;
  }
}

/** 搜索框 ↑↓：在结果间移动选中行（循环）；Enter 打开选中项——但查询词
 *  已变化时 Enter 重跑搜索（0.1.81 扫描：旧面板开着时改词回车会跳进旧
 *  选中项的目录，吞掉新查询）。 */
function onSearchKeydown(side: PaneSide, key: string, query: string) {
  const term = query.trim();
  // 结果面板是全局单例：另一栏搜索框的按键不得操作别栏查询的结果——
  // Enter 视为该栏新查询，方向键忽略（否则 ↑↓ 会移动别栏结果的选中行，
  // Enter 会跳进别栏查询的目录）。
  if (deepSearchOpen.value && deepSearchSide.value !== side) {
    if (key === "Enter") runDeepSearch(side, query);
    return;
  }
  const count = deepSearchResults.value.length;
  if (!deepSearchOpen.value || !count || (key === "Enter" && term && term !== deepSearchSearchedTerm.value)) {
    if (key === "Enter") runDeepSearch(side, query);
    return;
  }
  if (key === "ArrowDown") deepSearchIndex.value = (deepSearchIndex.value + 1) % count;
  else if (key === "ArrowUp") deepSearchIndex.value = (deepSearchIndex.value - 1 + count) % count;
  else if (key === "Enter" && deepSearchIndex.value >= 0) {
    void openDeepSearchResult(deepSearchResults.value[deepSearchIndex.value]!);
  }
}

/** 点击结果：跳到其父目录（保留目标栏语义）。 */
async function openDeepSearchResult(entry: { path: string }) {
  const side = deepSearchSide.value;
  const parent = parentPath(entry.path) || "/";
  deepSearchOpen.value = false;
  if (side === "left") {
    await loadDirectory(parent).catch(() => undefined);
  } else {
    await loadRightDirectory(parent).catch(() => undefined);
  }
}

function closeDeepSearch() {
  deepSearchOpen.value = false;
}

// ---- 远端空间占用（files/about，sidecar 60s 缓存；左右栏各自显示）----------
// 每栏独立取数：单栏时左栏即当前连接（默认可见），双栏时两栏按各自连接显示。
const leftRemoteUsage = ref<{ used: number; total: number } | null>(null);
const rightRemoteUsage = ref<{ used: number; total: number } | null>(null);

const remoteUsageTokens: Record<PaneSide, number> = { left: 0, right: 0 };
async function loadRemoteUsage(side: PaneSide) {
  const id = sideConnectionId(side) ?? connectionId.value;
  const target = side === "left" ? leftRemoteUsage : rightRemoteUsage;
  // 0.1.81 扫描：换连接/换目录的慢 about 响应不得覆盖新一轮的用量显示。
  const token = ++remoteUsageTokens[side];
  if (!id || id === "__local__") {
    target.value = null;
    return;
  }
  try {
    const result = await call<{ used?: number; total?: number }>("files/about", { connectionId: id });
    if (token !== remoteUsageTokens[side]) return;
    target.value = result.total ? { used: result.used ?? 0, total: result.total } : null;
  } catch {
    // 后端不支持（旧 sidecar/特殊协议）时静默隐藏，不打扰用户。
    if (token !== remoteUsageTokens[side]) return;
    target.value = null;
  }
}

// 连接或栏内目录变化时刷新占用（about 有 60s 缓存，频率无虞）；挂载即拉一次。
// 右栏仅双栏模式可见，单栏时不必取数（about 按连接缓存，双栏开启首刷即到）。
watch([connectionId, dualPane, leftConnectionId, path], () => { void loadRemoteUsage("left"); }, { immediate: true });
watch([connectionId, dualPane, targetConnectionId, rightPath], () => { if (dualPane.value) void loadRemoteUsage("right"); else rightRemoteUsage.value = null; }, { immediate: true });

/** 统计页签展示活动栏连接的空间占用。 */
const activeRemoteUsage = computed(() => (activeSide.value === "right" ? rightRemoteUsage.value : leftRemoteUsage.value));

// ---- 传输带宽（files/bwlimit：sidecar prefs 持久化，每个 rcd 启动时重放）----
const bwlimitDraft = ref("");
const bwlimitError = ref("");
/** 当前生效限速（非空=顶栏徽标可见）；设置保存后即时更新。 */
const bwlimitActive = ref<string | null>(null);

/** 统一保存：把当前区块草稿交给面板暴露的 save()（内部走既有校验/持久化链路，
 * 行内错误就地展示；成功通知由各链路自己发）。 */
async function onSettingsSave() {
  if (!settingsDirty.value || settingsSaving.value) return;
  settingsSaving.value = true;
  try {
    await settingsPanelRef.value?.save();
  } finally {
    settingsSaving.value = false;
  }
}

/** 设置面板打开传输页签时拉取当前持久化限速（空 = 不限）。 */
async function loadBwlimit() {
  try {
    const result = await call<{ rate: string | null }>("files/bwlimit", {});
    bwlimitDraft.value = result.rate ?? "";
    bwlimitActive.value = result.rate ?? null;
    bwlimitError.value = "";
  } catch {
    bwlimitError.value = t("bwlimitLoadFailed");
  }
}

/** 保存限速：空 = 取消（off）。非法值由 rclone 拒绝，行内提示不关闭设置。 */
async function onBwlimitSave(rate: string) {
  const normalized = rate.trim();
  try {
    const result = await call<{ rate: string | null }>(
      "files/bwlimit",
      normalized ? { rate: normalized } : { rate: "off" },
    );
    bwlimitDraft.value = result.rate ?? "";
    bwlimitActive.value = result.rate ?? null;
    bwlimitError.value = "";
    showNotice(t("settingsSaved"));
  } catch {
    hideNotice();
    bwlimitError.value = t("bwlimitInvalid");
  }
}

async function onSaveDirChange(dir: string) {
  const normalized = dir.trim();
  const serial = ++saveDirValidationSerial;
  if (!normalized) {
    saveDirError.value = "";
    persistDownloadDir("");
    saveDirDraft.value = "";
    return;
  }
  try {
    await window.dbxPlugin.invoke("files/local/validate-directory", { path: normalized });
    if (serial !== saveDirValidationSerial) return;
    saveDirError.value = "";
    persistDownloadDir(normalized);
    saveDirDraft.value = loadDownloadDir();
    showNotice(t("settingsSaved"));
  } catch {
    if (serial !== saveDirValidationSerial) return;
    saveDirError.value = t("invalidDownloadDirectory");
  }
}

// 在文件管理器中定位本机落盘的下载（sidecar 校验过该路径确为本插件记录）。
async function revealTransferTarget(path: string) {
  try {
    await call("files/local/reveal", { path });
  } catch (cause) {
    showError(cause);
  }
}

// 在系统默认应用中打开已完成的下载；sidecar 会校验路径必须来自本插件的
// 完成历史，避免把这个按钮变成任意本机路径打开入口。
async function openTransferTarget(path: string) {
  try {
    await call("files/local/open", { path });
  } catch (cause) {
    showError(cause);
  }
}

// —— 外部打开应用偏好（issue #11）—————————————————————————————
// 设置面板改动先经 sidecar 校验（files/local/validate-open-app：存在的绝对
// 路径可执行文件）再持久化；打开时按扩展名映射或全局默认解析出 app 下发。
const openAppPrefs = ref<OpenAppPrefs>(loadOpenAppPrefs());
const openAppError = ref("");
let openAppValidationSerial = 0;
async function onOpenAppPrefsChange(prefs: OpenAppPrefs) {
  const serial = ++openAppValidationSerial;
  // 与 prefs.ts 同一清洗规则；半成品映射行（缺扩展名或缺应用）不参与校验。
  const normalized: OpenAppPrefs = {
    defaultApp: prefs.defaultApp.trim(),
    mappings: prefs.mappings
      .map((mapping) => ({
        ext: mapping.ext.trim().replace(/^\.+/, "").toLowerCase(),
        app: mapping.app.trim(),
      }))
      .filter((mapping) => mapping.ext && mapping.app),
  };
  if (!normalized.defaultApp && !normalized.mappings.length) {
    openAppError.value = "";
    openAppPrefs.value = normalized;
    persistOpenAppPrefs(normalized);
    showNotice(t("settingsSaved"));
    return;
  }
  try {
    const apps = [...new Set([normalized.defaultApp, ...normalized.mappings.map((mapping) => mapping.app)])];
    for (const app of apps) {
      await window.dbxPlugin.invoke("files/local/validate-open-app", { path: app });
    }
    if (serial !== openAppValidationSerial) return;
    openAppError.value = "";
    openAppPrefs.value = normalized;
    persistOpenAppPrefs(normalized);
    showNotice(t("settingsSaved"));
  } catch {
    if (serial !== openAppValidationSerial) return;
    openAppError.value = t("invalidExternalApp");
  }
}

// 用用户配置的外部应用打开已完成的下载：按扩展名映射或全局默认解析出 app；
// sidecar 仍按完成历史白名单二次校验。未配置时提示去设置页，不静默降级成
// 系统默认应用（那会让这个入口失去意义）。
// ---- 打开方式（远程编辑本地副本，FinalShell 式；1:1 复刻 ssh 子菜单流）----
// 右键「打开方式」子菜单 = 系统默认 + sidecar 编辑器目录可用项 + 自定义编辑
// 器 + 「自定义命令…」弹窗；选中即开（一次性，不写关联），关联/默认/回传
// 策略管理在设置「打开方式」区。目标连接在打开时固化——双栏下用右键所在栏
// 的连接，而不是活动连接。
const editorConfig = ref<EditorConfig>(loadEditorConfig());

/** 覆盖写回编辑器配置（子菜单「记住为默认」/设置面板共用入口），净化后落存储。 */
function updateEditorConfig(next: EditorConfig) {
  editorConfig.value = sanitizeEditorConfig(next);
  saveEditorConfig(editorConfig.value);
}

// sidecar 编辑器目录（files/local/editors/list，进程内缓存；子菜单展开与
// 设置打开时拉取，后者强制重探——本机安装状态可能已变化，与 ssh 同行为）。
const externalEditors = ref<KnownEditor[]>([]);
let externalEditorsLoaded = false;
async function ensureExternalEditors(options?: { silent?: boolean }): Promise<KnownEditor[]> {
  if (externalEditorsLoaded) return externalEditors.value;
  try {
    const payload = await window.dbxPlugin.invoke<{ editors: KnownEditor[] }>(
      "files/local/editors/list",
    );
    externalEditors.value = payload.editors ?? [];
    externalEditorsLoaded = true;
  } catch (cause) {
    if (!options?.silent) showError(cause);
  }
  return externalEditors.value;
}

/** 子菜单可选项：只列本机真实可用的目录条目（不可用条目留给设置关联回退）。 */
const availableExternalEditors = computed(() =>
  externalEditors.value.filter((editor) => editor.available),
);

/** 当前文件按关联/默认解析到的编辑器 id（子菜单打勾标识；system 返回空串）。 */
function mappedEditorIdFor(fileName: string): string {
  const resolved = resolveEditorForFile(fileName, editorConfig.value, externalEditors.value);
  return resolved.kind === "system" ? "" : resolved.editor.id;
}

/** 打开目标 → open RPC 参数：known 走 editorId、custom 走 customCommand、
 * system 缺省（OS 默认应用）；三条路共用 sidecar 的下载副本 + 监视回传环。 */
function openChannelParams(resolved: ResolvedEditor): Record<string, string> {
  if (resolved.kind === "known") return { editorId: resolved.editor.id };
  if (resolved.kind === "custom") return { customCommand: resolved.editor.command };
  return {};
}

/** 子菜单/关联/默认统一入口：解析编辑器 → files/remote-edit/open（ask 策略
 * 随配置下发）。open RPC 立即返回会话，拉取/启动/回传进度经
 * files/remote-edit/state 事件回报（见 handleEvent）。 */
async function openInExternalEditor(
  entry: FileEntry,
  side: PaneSide,
  override?: ResolvedEditor,
  connectionIdOverride?: string,
) {
  // 目标连接在打开时固化（双栏下用右键所在栏的连接；预览用其打开时快照）。
  const targetConnectionId = connectionIdOverride ?? sideConnectionId(side) ?? connectionId.value;
  contextMenu.value = undefined;
  try {
    await ensureExternalEditors();
    const resolved = override ?? resolveEditorForFile(entry.name, editorConfig.value, externalEditors.value);
    showNotice(t("openWithOpening"));
    await call("files/remote-edit/open", {
      connectionId: targetConnectionId,
      remotePath: entry.path,
      ...openChannelParams(resolved),
      ...(editorConfig.value.uploadPolicy === "ask" ? { uploadPolicy: "ask" } : {}),
    });
  } catch (cause) {
    showError(cause);
  }
}

function openWithSystemEntry(entry: FileEntry, side: PaneSide) {
  void openInExternalEditor(entry, side, { kind: "system" });
}

function openWithKnownEntry(entry: FileEntry, side: PaneSide, editor: KnownEditor) {
  void openInExternalEditor(entry, side, { kind: "known", editor });
}

function openWithCustomEntry(entry: FileEntry, side: PaneSide, editor: CustomEditor) {
  void openInExternalEditor(entry, side, { kind: "custom", editor });
}

/** 预览弹窗只有路径：构造最小条目，复用右键「打开方式」同一条 remote-edit 链路；
 *  连接用 openPreview 时的快照（预览期间两栏可继续导航到别的连接）。 */
function previewFileEntry(path: string): FileEntry {
  return { name: baseName(path), path, kind: "file" };
}
function openPreviewWith(editor: ResolvedEditor) {
  const path = previewPath.value;
  if (!path) return;
  void openInExternalEditor(previewFileEntry(path), previewSide.value, editor, previewConnectionId.value);
}
function beginPreviewCustomCommand() {
  const path = previewPath.value;
  if (!path) return;
  beginCustomEditorCommand(previewFileEntry(path), previewSide.value, previewConnectionId.value);
}

// 子菜单开合状态：打开时惰性拉编辑器目录（同 ssh ensureExternalEditors）。
const openWithSubOpen = ref(false);

function toggleOpenWithSub(open: boolean) {
  openWithSubOpen.value = open;
  if (open) void ensureExternalEditors();
}

// 自定义编辑器命令弹窗：命令串由 sidecar argv 化执行（不过 shell），
// 「记住为默认」写入 {pattern → customId} 关联（pattern 取文件扩展名掩码）。
const customEditorOpen = ref(false);
const customEditorEntry = ref<{ entry: FileEntry; side: PaneSide; connectionId?: string }>();
const customEditorName = ref("");
const customEditorCommand = ref("");
const customEditorRemember = ref(true);
const customEditorPattern = computed(() =>
  customEditorEntry.value ? defaultPatternFor(customEditorEntry.value.entry.name) : "*",
);
// 焦点约定（ScheduleDialog/SyncDialog 同款，0.1.89 review）：打开聚焦命令
// 输入框（HTML autofocus 对 v-if 插入的节点不可靠）；Tab 在弹层内循环；
// 关闭（确认/取消/Esc/遮罩）后归还焦点到触发元素。
const customEditorEl = ref<HTMLElement | null>(null);
const customEditorCommandEl = ref<HTMLInputElement | null>(null);
let customEditorReturnFocus: HTMLElement | null = null;
watch(customEditorOpen, async (open) => {
  if (open) {
    customEditorReturnFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    await nextTick();
    customEditorCommandEl.value?.focus();
  } else {
    customEditorReturnFocus?.focus();
    customEditorReturnFocus = null;
  }
});
function onCustomEditorKeydown(event: KeyboardEvent): void {
  if (event.key !== "Tab") return;
  trapTabKey(event, customEditorEl.value);
}

function beginCustomEditorCommand(entry: FileEntry, side: PaneSide, connectionIdOverride?: string) {
  contextMenu.value = undefined;
  customEditorEntry.value = { entry, side, connectionId: connectionIdOverride };
  customEditorName.value = "";
  customEditorCommand.value = "";
  customEditorRemember.value = true;
  customEditorOpen.value = true;
}

async function commitCustomEditor() {
  const state = customEditorEntry.value;
  const command = customEditorCommand.value.trim();
  if (!state || !command) return;
  const id = newCustomEditorId();
  const name = customEditorName.value.trim() || command.split(/\s+/)[0] || id;
  const next = sanitizeEditorConfig(editorConfig.value);
  next.customEditors = [...next.customEditors, { id, name, command }];
  if (customEditorRemember.value) {
    const pattern = defaultPatternFor(state.entry.name);
    next.associations = [
      ...next.associations.filter((assoc) => assoc.pattern.toLowerCase() !== pattern.toLowerCase()),
      { pattern, customId: id },
    ];
  }
  updateEditorConfig(next);
  customEditorOpen.value = false;
  await openInExternalEditor(
    state.entry,
    state.side,
    { kind: "custom", editor: { id, name, command } },
    state.connectionId,
  );
}

// ask 回传策略（后端 tick 挂起）：保存 modified 事件按会话排队，队头弹
// 三档决议（总是上传/上传一次/取消），与 ssh 确认队列同形；决议经
// files/remote-edit/decide 下发后出队露出下一条。
const watchModifiedQueue = ref<Array<{ key: string; name: string }>>([]);
const watchModifiedPrompt = computed(() => watchModifiedQueue.value[0] ?? null);
const watchModifiedBusy = ref(false);

async function decideWatchModified(action: "upload" | "always" | "dismiss") {
  const head = watchModifiedPrompt.value;
  if (!head || watchModifiedBusy.value) return;
  watchModifiedBusy.value = true;
  try {
    await call("files/remote-edit/decide", { key: head.key, action });
  } catch (cause) {
    showError(cause);
  } finally {
    watchModifiedBusy.value = false;
    watchModifiedQueue.value = watchModifiedQueue.value.slice(1);
  }
}

async function openTransferWithApp(path: string) {
  const app = resolveOpenApp(openAppPrefs.value, path);
  if (!app) {
    showNotice(t("openAppNotConfigured"));
    return;
  }
  try {
    await call("files/local/open", { path, app });
  } catch (cause) {
    showError(cause);
  }
}

function invokeAdapter<T>(method: string, params?: unknown) {
  return window.dbxPlugin.invoke<T>(method, params);
}

// ---- 目录打包下载（files/archiveDownload，parity-tools）----------------------
// 契约：参数 { connectionId, path }（远端目录）→ 返回 download/start 同形任务；
// 进度经既有 files/transfer/progress 事件（kind=archiveDownload）汇入传输面板，
// 终态 completed 的 localPath 让 reveal/open/open-with 按既有记录 affordance 生效。
async function archiveDownloadDirs(targets: FileEntry[], side: PaneSide) {
  if (!targets.length) return;
  const id = sideConnectionId(side) ?? connectionId.value;
  let started = 0;
  for (const target of targets) {
    try {
      const result = await call<{ taskId: string }>("files/archiveDownload", {
        connectionId: id,
        path: target.path,
      });
      if (!result.taskId) throw new Error("archiveDownload returned no taskId");
      registerJob({
        jobId: result.taskId,
        taskId: result.taskId,
        connectionId: id,
        kind: "archiveDownload",
        remotePath: target.path,
        state: "queued",
        size: 0,
        transferred: 0,
        updatedAt: Date.now(),
      });
      started += 1;
    } catch (cause) {
      // 首个失败即停（旧 sidecar 无此方法时避免整批报错刷屏）。
      showError(cause);
      return;
    }
  }
  if (started) showNotice(t("archiveDownloadStarted", { name: baseName(targets[0].path) }));
}

// ---- 批量重命名抽屉（parity-tools，对标 rclone-ui）----------------------------
// 入口：多选右键 / FileTable 多选时的底部按钮（键盘可达）。计划计算与逐行
// files/rename 在抽屉组件内完成；这里承接关闭、汇总通知与目录刷新。
const batchRenameOpen = ref(false);
const batchRenameSide = ref<PaneSide>("left");
const batchRenameEntries = ref<FileEntry[]>([]);
/** 目录内全体条目名（抽屉的「目录已存在」行级预检集）。 */
const batchRenameSiblingNames = computed(() =>
  (batchRenameSide.value === "left" ? sortedEntries.value : rightSorted.value).map((entry) => entry.name),
);

function openBatchRename(side: PaneSide) {
  markActiveSide(side);
  batchRenameSide.value = side;
  // 计划只覆盖多选集；「目录已存在」预检用当前目录完整列表（siblingNames）。
  batchRenameEntries.value = pickSideEntries(side, side === "left" ? selection.value : rightSelection.value);
  batchRenameOpen.value = true;
}

function closeBatchRename() {
  // applying 中不关（与 Esc 链同语义）：串行 rename 还在跑，关抽屉会让
  // 剩余行继续后台改名而用户以为已取消（遮罩点击同走这里兜底）。
  if (batchRenameApplying.value) return;
  batchRenameOpen.value = false;
}

/** 抽屉 applying 状态回传（Esc 兜底关闭需避开应用进行中——0.1.81 扫描：
 *  applying 时关抽屉会让剩余行继续在后台改名而用户以为已取消）。 */
const batchRenameApplying = ref(false);

async function onBatchRenameApplied(result: { ok: number; total: number; renamedPaths?: string[] }) {
  refreshAuditPanel();
  showNotice(t("batchRenameApplied", { ok: result.ok, total: result.total }));
  // 批量改名命中预览目标时关掉浮窗（旧路径已不存在）。
  if (result.renamedPaths?.length) invalidatePreviewIfAffected(batchRenameSide.value, result.renamedPaths);
  if (batchRenameSide.value === "left") await loadDirectory().catch(() => undefined);
  else if (dualPane.value) await loadRightDirectory().catch(() => undefined);
  syncTreeAfterMutation(batchRenameSide.value);
}

// ---- 快捷键速查弹层（parity-tools）：`?` 触发 / 空白区右键入口 / Esc 关闭 ----
const shortcutsOpen = ref(false);

// ---- context menu（A-FILES ④b：统一动作面）------------------------------------

function menuAction(action: MenuAction) {
  const menu = contextMenu.value;
  contextMenu.value = undefined;
  if (!menu) return;
  const { entry, side, selection: menuSelection } = menu;
  switch (action) {
    case "open":
      void openEntry(entry, side);
      break;
    case "preview":
    case "archiveContents":
      openPreview(entry.path, side);
      break;
    case "download":
      if (entry.kind === "file") void downloadEntry(entry, side);
      break;
    case "rename":
      startRename(entry, side);
      break;
    case "delete":
      startDelete([entry], side);
      break;
    case "copyPath":
      void writeClipboardText(entry.path, t("copiedPath"));
      break;
    case "copyName":
      void writeClipboardText(baseName(entry.path), t("copiedName"));
      break;
    case "hashsum":
      void runHashsum(entry, side);
      break;
    case "rmdirs":
      void runRmdirs(entry, side);
      break;
    case "bisyncDir":
      startDirJob("bisync", entry, side);
      break;
    case "indexDir":
      openConfirm("indexDir", {
        title: { key: "indexDirTitle", values: { path: baseName(entry.path) || entry.path } },
        body: { key: "indexDirBody" },
        target: { entry },
        draft: "index.html",
        side,
      });
      break;
    case "copyurl":
      openConfirm("copyurl", {
        title: { key: "copyurlTitle", values: { path: baseName(entry.path) || entry.path } },
        body: { key: "copyurlBody" },
        target: { entry },
        side,
      });
      break;
    case "checkDir":
      openConfirm("check", {
        title: { key: "checkTitle", values: { path: baseName(entry.path) || entry.path } },
        body: { key: "checkBody" },
        target: { entry },
        // 缺省与源同级的父目录（整个目录树都可作为比对目标）。
        draft: parentPath(entry.path) || "/",
        side,
      });
      break;
    case "verifySum":
      void runVerifySum(entry, side);
      break;
    case "computeSize":
      void computeEntrySize(entry, side);
      break;
    case "mountLocal":
      openMountDialog(entry.path, sideConnectionId(side) ?? connectionId.value);
      break;
    case "serveHttp":
    case "serveWebdav":
      void startServe(entry, side, action === "serveHttp" ? "http" : "webdav");
      break;
    case "copyPublicLink":
      void copyPublicLink(entry, side);
      break;
    case "copyPublicLinkExpiring":
      void copyPublicLink(entry, side, true);
      break;
    case "copyPublicLinkHeaders":
      void copyPublicLink(entry, side, true, true);
      break;
    case "bucketDomain":
      void openBucketDomain(entry, side);
      break;
    case "entryInfo":
      void openEntryInfo(entry, side);
      break;
    case "chmod":
      openChmod(entry, side);
      break;
    case "syncDir":
    case "copyDir":
      startDirJob(action, entry, side);
      break;
    case "copy":
    case "move":
      startCopyMove(action, entry, side);
      break;
    case "extract":
      startExtract(entry, side);
      break;
    case "compress":
      startCompress([entry], side);
      break;
    case "archiveDownload":
      void archiveDownloadDirs([entry], side);
      break;
    // ---- 批量（多选右键）------------------------------------------------
    case "downloadSelected":
      // issue #92：混选不再丢目录——文件直下、目录打包（同工具栏下载）。
      void downloadMixedSelection(pickSideEntries(side, menuSelection), side);
      break;
    case "copySelected":
    case "moveSelected":
      void transferBetween(side, action === "moveSelected");
      break;
    case "deleteSelected":
      startDelete(pickSideEntries(side, menuSelection), side);
      break;
    case "compressSelected":
      startCompress(pickSideEntries(side, menuSelection), side);
      break;
    case "archiveDownloadSelected":
      void archiveDownloadDirs(pickSideEntries(side, menuSelection).filter((item) => item.kind === "directory"), side);
      break;
    case "batchRenameSelected":
      openBatchRename(side);
      break;
  }
}

/** 对标 rclone-dashboard 目录体积卡：files/size 汇总后以顶部提示汇报。 */
async function computeEntrySize(entry: FileEntry, side: PaneSide) {
  showNotice(t("computingSize"));
  try {
    const result = await call<{ count: number; bytes: number }>("files/size", {
      path: entry.path,
      connectionId: sideConnectionId(side) ?? connectionId.value,
    });
    showNotice(t("sizeResult", { count: result.count, size: formatBytes(result.bytes) }));
  } catch (cause) {
    showError(cause);
  }
}

/** 生成 SUM 校验文件（files/hashsum）：写入目录旁 `<名称>.<hash>`，同级可见。 */
async function runHashsum(entry: FileEntry, side: PaneSide) {
  const id = sideConnectionId(side) ?? connectionId.value;
  try {
    const result = await call<{ path: string; files: number }>("files/hashsum", {
      connectionId: id,
      path: entry.path,
      hashType: "md5",
    });
    showNotice(t("hashsumDone", { path: result.path, files: result.files }));
  } catch (cause) {
    showError(cause);
  }
}

// SUM 校验文件（批次7）：右键 → 「校验所在目录」。哈希类型缺省由后端按
// 扩展名推断，前端不做二次猜测。
const SUM_EXTENSIONS = new Set(["md5", "sha1", "sha256", "sha512", "crc32"]);
function isSumFile(entry: FileEntry): boolean {
  if (entry.kind !== "file") return false;
  const extension = entry.path.split(".").pop()?.toLowerCase() ?? "";
  return SUM_EXTENSIONS.has(extension);
}

/** 校验 SUM 文件所在目录（files/checksum/verify）：复用 check 作业与 checkSummary 展示。 */
async function runVerifySum(entry: FileEntry, side: PaneSide) {
  const id = sideConnectionId(side) ?? connectionId.value;
  try {
    const result = await call<{ jobId: string }>("files/checksum/verify", {
      connectionId: id,
      sumPath: entry.path,
    });
    if (result.jobId) {
      trackSidecarJob(result.jobId, "check", `⨯ ${entry.path}`);
    }
    showNotice(t("verifySumStarted"));
  } catch (cause) {
    showError(cause);
  }
}

/** 清理空目录（files/rmdirs）：递归删除 path 下的空目录。 */
async function runRmdirs(entry: FileEntry, side: PaneSide) {
  const id = sideConnectionId(side) ?? connectionId.value;
  try {
    await call("files/rmdirs", { connectionId: id, path: entry.path });
    showNotice(t("rmdirsDone"));
    await loadDirectory().catch(() => undefined);
    if (side === "right" && dualPane.value) await loadRightDirectory().catch(() => undefined);
    syncTreeAfterMutation(side);
  } catch (cause) {
    showError(cause);
  }
}

/** issue #97：POSIX 权限修改对话框状态。capabilities.chmod 仅在 SFTP/FTP
 * 连接为真（FTP 走 SITE CHMOD，服务器不支持时报可操作错误）；提交走
 * files/chmod（mode 为八进制字符串，与 ssh 插件同形）。 */
const chmodOpen = ref(false);
const chmodEntry = ref<FileEntry | null>(null);
/** 多选时一次改整批（右键点中的条目须在选区内，否则只改该条）。 */
const chmodTargets = ref<FileEntry[]>([]);
const chmodSide = ref<PaneSide>("left");
const chmodMode = ref("0644");
const chmodSaving = ref(false);
const chmodError = ref("");
/** 3–4 位八进制、可带前导 0，上限 7777（与后端 parse_octal_mode 一致）。 */
const chmodModeValid = computed(() => isValidChmodMode(chmodMode.value));

function openChmod(entry: FileEntry, side: PaneSide) {
  const selected = pickSideEntries(side, contextMenu.value?.selection ?? []);
  const inSelection = selected.some((item) => item.path === entry.path && item.kind === entry.kind);
  const targets = inSelection && selected.length > 1 ? selected : [entry];
  chmodEntry.value = entry;
  chmodTargets.value = targets;
  chmodSide.value = side;
  chmodMode.value = defaultChmodMode(entry.kind === "directory" ? "directory" : "file");
  chmodError.value = "";
  chmodOpen.value = true;
}

async function applyChmod() {
  const entry = chmodEntry.value;
  const targets = chmodTargets.value.length ? chmodTargets.value : entry ? [entry] : [];
  if (!entry || !targets.length || !chmodModeValid.value || chmodSaving.value) return;
  chmodSaving.value = true;
  chmodError.value = "";
  try {
    const failures: string[] = [];
    for (const target of targets) {
      try {
        await call("files/chmod", {
          connectionId: sideConnectionId(chmodSide.value) ?? connectionId.value,
          path: target.path,
          mode: chmodMode.value.trim(),
        });
      } catch (cause) {
        failures.push(`${target.path}: ${friendlyError(errorMessage(cause), t)}`);
      }
    }
    if (failures.length) throw new Error(failures.join("\n"));
    chmodOpen.value = false;
    showNotice(targets.length > 1
      ? t("chmodSavedMany", { count: targets.length })
      : t("chmodSaved", { path: entry.path }));
    if (chmodSide.value === "right") await refreshRightDirectory();
    else await refreshDirectory();
  } catch (cause) {
    // 错误留在对话框内（用户可改值重试），同时按面板侧给出全局横幅。
    // FTP 的引擎/服务器不支持类错误经 friendlyError 映射成七语文案。
    chmodError.value = friendlyError(errorMessage(cause), t);
    showError(cause, chmodSide.value);
  } finally {
    chmodSaving.value = false;
  }
}

/** issue #113：S3 兼容协议按桶绑定公开外链域名（公开空间）。gcs 走原生
 * 后端，暂不纳入；菜单还要排除本地文件栏。 */
function supportsBucketDomain(protocol?: string) {
  return Boolean(protocol && protocol !== "gcs" && S3_FAMILY_PROTOCOL_IDS.has(protocol));
}

const bucketDomainOpen = ref(false);
const bucketDomainEntry = ref<FileEntry | null>(null);
const bucketDomainSide = ref<PaneSide>("left");
const bucketDomainBucket = ref("");
const bucketDomainValue = ref("");
const bucketDomainSaving = ref(false);
const bucketDomainError = ref("");

async function openBucketDomain(entry: FileEntry, side: PaneSide) {
  const id = sideConnectionId(side) ?? connectionId.value;
  try {
    const result = await call<{ bucket: string; domain: string }>("files/bucketDomain", {
      connectionId: id,
      path: entry.path,
    });
    bucketDomainEntry.value = entry;
    bucketDomainSide.value = side;
    bucketDomainBucket.value = result.bucket;
    bucketDomainValue.value = result.domain;
    bucketDomainError.value = "";
    bucketDomainOpen.value = true;
  } catch (cause) {
    showError(cause, side);
  }
}

async function saveBucketDomain() {
  const entry = bucketDomainEntry.value;
  if (!entry || bucketDomainSaving.value) return;
  const id = sideConnectionId(bucketDomainSide.value) ?? connectionId.value;
  bucketDomainSaving.value = true;
  bucketDomainError.value = "";
  try {
    const result = await call<{ bucket: string; domain: string }>("files/bucketDomainSet", {
      connectionId: id,
      path: entry.path,
      domain: bucketDomainValue.value.trim(),
    });
    bucketDomainOpen.value = false;
    showNotice(result.domain
      ? t("bucketDomainSaved", { bucket: result.bucket })
      : t("bucketDomainCleared", { bucket: result.bucket }));
  } catch (cause) {
    bucketDomainError.value = errorMessage(cause);
    showError(cause, bucketDomainSide.value);
  } finally {
    bucketDomainSaving.value = false;
  }
}

/** 公开链接：presign 能力门控（菜单项仅在 capabilities.presign 时出现）。
 * `askExpiry` 时弹输入框要过期时长（如 1h / 24h / 7d，空 = 后端默认），
 * 走 files/publicLink 的 expire 透传（issue #98）。 */
async function copyPublicLink(entry: FileEntry, side: PaneSide, askExpiry = false, askHeaders = false) {
  try {
    let expire_secs: number | undefined;
    if (askExpiry) {
      const raw = window.prompt(t("publicLinkExpiryPrompt"), "24h");
      if (raw === null) return; // cancelled
      const text = raw.trim();
      if (text) {
        const match = /^(\d+)([smhd])$/.exec(text);
        if (!match) {
          showError(t("publicLinkExpiryInvalid"));
          return;
        }
        const unit_secs = { s: 1, m: 60, h: 3600, d: 86400 }[match[2] as "s" | "m" | "h" | "d"];
        expire_secs = Number(match[1]) * unit_secs;
      }
    }
    // rclone v1.76 s3 `link`: signed response-header overrides. The only
    // one with real user value here is the download file name; the URL is
    // generated with it baked in, so it cannot be edited afterwards.
    const options: Record<string, string> = {};
    if (askHeaders && capabilities.value?.scheme !== "s3") {
      // rclone only signs response-header overrides on the s3 backend
      // (backend/command link); GCS/Azure presign has no equivalent.
      showError({ key: "publicLinkHeadersUnsupported" });
      return;
    }
    if (askHeaders) {
      const raw = window.prompt(t("publicLinkFilenamePrompt"), entry.name);
      if (raw === null) return; // cancelled
      const filename = raw.trim().replace(/["\\]/g, "");
      if (filename) options.contentDisposition = `attachment; filename="${filename}"`;
    }
    const result = await call<{ url: string }>("files/publicLink", {
      path: entry.path,
      connectionId: sideConnectionId(side) ?? connectionId.value,
      ...(expire_secs !== undefined ? { expireSecs: expire_secs } : {}),
      ...(Object.keys(options).length ? { options } : {}),
    });
    await writeClipboardText(result.url, t("copiedPublicLink"));
  } catch (cause) {
    showError(cause);
  }
}

/** 本机共享（对标 rclone serve）：回环 HTTP/WebDAV 暴露远端目录；URL 复制
 * 到剪贴板（与 copyPublicLink 同法），剪贴板失败不吞成功提示。 */
async function startServe(entry: FileEntry, side: PaneSide, serveType: "http" | "webdav") {
  const id = sideConnectionId(side) ?? connectionId.value;
  try {
    const result = await call<{ serveId: string; url: string; serveType: string }>("files/serve/start", {
      connectionId: id,
      path: entry.path,
      serveType,
    });
    // 复制失败不冒充成功（issue #62），但服务已启动：URL 只存在于剪贴板，
    // 失败提示必须把它保留下来，不能随剪贴板一起消失。
    await writeClipboardText(result.url, t("shareStarted", { url: result.url }), t("shareStartedNoCopy", { url: result.url }));
  } catch (cause) {
    showError(cause);
  }
}

/** 空白区右键：弹插件菜单前先关掉其它菜单（三菜单互斥）。 */
function openBlankMenu(side: PaneSide, payload: { x: number; y: number }) {
  captureMenuOrigin();
  contextMenu.value = undefined;
  sideMenu.value = undefined;
  blankMenu.value = { ...payload, side };
}

function blankMenuAction(action: "newFolder" | "newFile" | "refresh" | "cleanup" | "shortcuts") {
  const menu = blankMenu.value;
  blankMenu.value = undefined;
  if (!menu) return;
  if (action === "shortcuts") {
    shortcutsOpen.value = true;
    return;
  }
  if (action === "refresh") {
    if (menu.side === "left") void refreshDirectory();
    else void refreshRightDirectory();
    return;
  }
  if (action === "cleanup") {
    openConfirm("cleanup", {
      title: { key: "cleanupTitle" },
      body: { key: "cleanupBody" },
      danger: true,
      target: {},
      side: menu.side,
    });
    return;
  }
  if (action === "newFolder") startNewFolder(menu.side);
  else startNewFile(menu.side);
}

/** 侧栏（目录树/快捷目录）行右键：打开 / 在另一栏打开 / 复制路径、文件名。 */
function openSideMenu(side: PaneSide, payload: { path: string; name: string; x: number; y: number }) {
  captureMenuOrigin();
  contextMenu.value = undefined;
  blankMenu.value = undefined;
  sideMenu.value = { ...payload, side };
}

function sideMenuAction(action: "open" | "openOther" | "toggleFav" | "copyPath" | "copyName" | "mountLocal") {
  const menu = sideMenu.value;
  sideMenu.value = undefined;
  if (!menu) return;
  const { side, path: target, name } = menu;
  if (action === "open") {
    navigateQuickPath(side, target);
    return;
  }
  if (action === "openOther") {
    navigateQuickPath(side === "left" ? "right" : "left", target);
    return;
  }
  if (action === "toggleFav") {
    // 收藏/取消收藏该行目录（fav tab 行右键即「从收藏移除」）。
    toggleFavorite(side, target);
    return;
  }
  if (action === "mountLocal") {
    openMountDialog(target, sideConnectionId(side) ?? connectionId.value);
    return;
  }
  const value = action === "copyPath" ? target : name;
  void writeClipboardText(value, t(action === "copyPath" ? "copiedPath" : "copiedName"));
}

// ---- 本地挂载（docs/MOUNT.zh-CN.md M1）：策略由 sidecar 决定 ---------------------
// auto：rclone mount 优先；缺 FUSE 驱动时兜底 WebDAV 网关（URL 直接进剪贴板，
// 交给系统「连接服务器」完成挂载）。M1 全程只读。

interface MountResult {
  mountId: string;
  strategy: "rclone" | "webdav";
  mountPoint?: string;
  /** webdav 策略：系统 WebDAV 客户端是否已把网关挂载成功（用户位置或卷）。 */
  mounted?: boolean;
  /** 用户选的挂载点不可用时退成了 /Volumes 网络卷（macOS mount volume）。 */
  volumeFallback?: boolean;
  gatewayUrl?: string;
  fallbackReason?: string;
}

// ---- 挂载到本机（独立顶层弹窗 MountDialog）-------------------------------------
// 工具栏/右键/侧栏/设置面板共用：先选本机目录再挂载。从设置弹窗发起时先收起
// 设置弹窗，保证挂载弹窗永远可见（此前复用 ConfirmDialog 被 z-index 遮挡）。
// 目标连接在打开时固化——双栏下设置面板入口挂主连接，而不是活动栏（可能为本地）。

const mountDialogOpen = ref(false);
const mountDialogRemotePath = ref("");
const mountTargetConnectionId = ref("");

function openMountDialog(remotePath = "", connectionIdOverride?: string) {
  mountDialogRemotePath.value = remotePath;
  mountTargetConnectionId.value = connectionIdOverride ?? connectionId.value;
  // 挂载弹窗置顶展示：设置弹窗让位（遮罩叠遮罩既挡视线也挡交互）。
  settingsOpen.value = false;
  mountDialogOpen.value = true;
}

function closeMountDialog() {
  mountDialogOpen.value = false;
}

/** MountDialog 确认：位置空 = sidecar 默认；显式位置由后端
 * ensure_empty_mount_dir 校验（不存在自动建，非空报错）。 */
async function onMountDialogConfirm(mountPoint: string) {
  mountDialogOpen.value = false;
  try {
    const result = await call<MountResult>("files/mount", {
      connectionId: mountTargetConnectionId.value || connectionId.value,
      strategy: "auto",
      ...(mountDialogRemotePath.value ? { path: mountDialogRemotePath.value } : {}),
      ...(mountPoint ? { mountPoint } : {}),
    });
    await handleMountResult(result);
  } catch (cause) {
    showError(cause);
  }
}

async function handleMountResult(result: MountResult) {
  // webdav 自动挂载成功：优先挂到用户选的位置（mount_webdav），选点失败
  // 退成 /Volumes 网络卷（macOS mount volume）。两种形态都直接 reveal。
  if (result.strategy === "webdav" && result.mounted && result.mountPoint) {
    showNotice(
      result.volumeFallback
        ? t("mountVolumeFallback", { point: result.mountPoint })
        : t("mountWebdavOk", { point: result.mountPoint }),
    );
    await call("files/local/reveal", { path: result.mountPoint }).catch(() => undefined);
    if (settingsOpen.value && settingsCategory.value === "mounts") void loadMounts();
    return;
  }
  if (result.strategy === "webdav" && result.gatewayUrl) {
    // 网关 URL（内含 token 路径）是该形态唯一的挂载入口，复制失败也必须展示。
    await writeClipboardText(
      result.gatewayUrl,
      t("mountGatewayFallback", { reason: result.fallbackReason ?? "" }),
      t("mountGatewayNoCopy", { url: result.gatewayUrl, reason: result.fallbackReason ?? "" }),
    );
    return;
  }
  showNotice(t("mountRcloneOk", { point: result.mountPoint ?? "" }));
  // 「直接挂载上去」：挂完立即在文件管理器里打开挂载点（后端 reveal 只
  // 放行活跃挂载点，不是任意路径入口）；reveal 失败不影响挂载结果。
  if (result.mountPoint) await call("files/local/reveal", { path: result.mountPoint }).catch(() => undefined);
  if (settingsOpen.value && settingsCategory.value === "mounts") void loadMounts();
}

// ---- 设置弹窗「本地挂载」面板：files/mountStatus 列表 + 逐条卸载 ----------------
// 工具栏/右键挂载只在完成时给 notice；这里提供常驻视图（策略/挂载点/失效态），
// status 按当前连接过滤（call 注入 connectionId），换连接时弹窗整体关闭。

interface MountRow {
  mountId: string;
  strategy: string;
  mountPoint?: string;
  gatewayPort?: number;
  /** rclone 策略行：rcd 已不再报告该挂载点时为 false（用户侧自行卸载清理）。 */
  mounted?: boolean;
  fallbackReason?: string;
}

const mountsLoading = ref(false);
const mountsError = ref(false);
const mountsList = ref<MountRow[]>([]);
const unmountBusyId = ref("");
const refreshBusyId = ref("");
// vfs/stats 摘要（批次5）：mountId → 关键字段。diskCache 只有 VFS 缓存
// 打开时才有，字段一律容错缺失。
interface MountVfsStats {
  diskCache?: { bytesUsed?: number };
  metadataCache?: { dirs?: number; files?: number };
}
const mountStats = ref<Record<string, MountVfsStats>>({});

async function loadMounts() {
  if (mountsLoading.value) return;
  mountsLoading.value = true;
  mountsError.value = false;
  try {
    const result = await call<{ mounts: MountRow[] }>("files/mountStatus", {});
    mountsList.value = Array.isArray(result.mounts) ? result.mounts : [];
  } catch {
    mountsError.value = true;
  } finally {
    mountsLoading.value = false;
  }
  void loadMountStats();
}

/** vfs/stats 摘要（best-effort）：失败只清空摘要，不影响挂载列表本身。 */
async function loadMountStats() {
  try {
    const result = await call<{ mounts: Array<{ mountId: string; stats?: MountVfsStats }> }>("files/mount/stats", {});
    const next: Record<string, MountVfsStats> = {};
    for (const row of result.mounts ?? []) {
      if (row.stats) next[row.mountId] = row.stats;
    }
    mountStats.value = next;
  } catch {
    mountStats.value = {};
  }
}

/** rclone 行展示缓存占用 + 目录/条目数（字段缺失就跳过该段）。 */
function mountStatsText(mountId: string) {
  const stats = mountStats.value[mountId];
  if (!stats) return "";
  const parts: string[] = [];
  const bytes = stats.diskCache?.bytesUsed;
  if (typeof bytes === "number") parts.push(t("mountStats.cacheBytes", { bytes: formatBytes(bytes) }));
  const dirs = stats.metadataCache?.dirs;
  if (typeof dirs === "number") parts.push(t("mountStats.dirs", { count: dirs }));
  const files = stats.metadataCache?.files;
  if (typeof files === "number") parts.push(t("mountStats.files", { count: files }));
  return parts.join(" · ");
}

async function refreshMountCache(row: MountRow) {
  if (refreshBusyId.value) return;
  refreshBusyId.value = row.mountId;
  try {
    const result = await call<{ refreshed: number; skipped: number }>("files/mount/refresh", { mountId: row.mountId });
    if (result.refreshed > 0) {
      showNotice(t("mountRefresh.done", { refreshed: result.refreshed, skipped: result.skipped ?? 0 }));
    } else {
      showNotice(t("mountRefresh.skipped"));
    }
    await loadMounts();
  } catch (cause) {
    showError(cause);
  } finally {
    refreshBusyId.value = "";
  }
}

async function unmountMount(row: MountRow) {
  if (unmountBusyId.value) return;
  unmountBusyId.value = row.mountId;
  try {
    await call("files/unmount", { mountId: row.mountId });
    showNotice(t("mounts.unmounted"));
    await loadMounts();
  } catch (cause) {
    showError(cause);
  } finally {
    unmountBusyId.value = "";
  }
}

function mountStrategyLabel(strategy: string) {
  return strategy === "rclone" ? t("mountStrategy.rclone") : t("mountStrategy.webdav");
}

// ---- 设置弹窗「本机共享」区块（对标 rclone serve 家族）：files/serve/list
// 列表 + 逐条停止。与 loadMounts 同触发点（打开设置/切到本地挂载分类时），
// sidecar 按 connectionId 过滤（call 注入）。

interface ShareRow {
  serveId: string;
  url: string;
  serveType: string;
}

const sharesLoading = ref(false);
const sharesError = ref("");
const sharesList = ref<ShareRow[]>([]);
const shareBusyId = ref("");

async function loadShares() {
  if (sharesLoading.value) return;
  sharesLoading.value = true;
  sharesError.value = "";
  try {
    const result = await call<{ serves: ShareRow[] }>("files/serve/list", {});
    sharesList.value = Array.isArray(result.serves) ? result.serves : [];
  } catch (cause) {
    sharesError.value = errorMessage(cause);
  } finally {
    sharesLoading.value = false;
  }
}

async function stopShare(row: ShareRow) {
  if (shareBusyId.value) return;
  shareBusyId.value = row.serveId;
  try {
    await call("files/serve/stop", { serveId: row.serveId });
    showNotice(t("shareStopDone"));
    await loadShares();
  } catch (cause) {
    showError(cause);
  } finally {
    shareBusyId.value = "";
  }
}

// ---- lifecycle -----------------------------------------------------------------

/** 同 id context 事件自愈的去抖：8s 内至多一轮，防宿主 reopen 引发的
 * 后续 context 事件与自愈重拉互相触发成环。 */
let lastContextListingHealAt = 0;

/** SDK context 消费：重新绑定默认连接，只丢弃依赖该连接的栏位缓存。 */
function updateHostContext(context: Record<string, unknown>) {
  const previous = connectionId.value;
  hostContext.value = context;
  if (!initialized.value) return;
  if (previous === connectionId.value) {
    // issue #68：宿主关闭后重开**同一**连接（Docker 刷新页面再点开连接）
    // 时 context 的 connectionId 不变，下方主体整体早退——宿主 connect 已
    // 重建 sidecar 注册表，面板却没有任何通道得知，失败栏位永远停在「无法
    // 加载」卡片上（错误横幅 8s 自动消失后更是毫无信号）。失败栏位尚在报错
    // 时（listingFailed 持久于横幅存活期），借这次事件补一轮自愈，不限错误
    // 类型；健康面板不受扰动。8s 去抖防 reopen 引发的后续 context 事件成环。
    const side: PaneSide | null = listingFailed.value ? "left" : rightListingFailed.value ? "right" : null;
    if (side && Date.now() - lastContextListingHealAt >= 8000) {
      lastContextListingHealAt = Date.now();
      void recoverPaneListing(side, undefined, { anyFailure: true });
    }
    return;
  }
  hostContextVersion += 1;
  bindApi((method, params, options) => window.dbxPlugin.invoke(method, params, options), connectionId.value || null);
  capabilities.value = undefined;
  connState.value = "connecting";
  error.value = "";
  notice.value = "";
  onContextClick();
  closeConfirm();
  // 与手动关闭同一条守卫：预览里有未保存草稿时不能被 context 切换静默
  // 丢弃，交由预览丢弃确认（previewDiscardOpen）让用户显式决定。
  if (previewPath.value) {
    if (previewRef.value?.isDirty) {
      previewDiscardOpen.value = true;
    } else {
      previewPath.value = null;
      previewMinimized.value = false;
    }
  }
  // 挂载状态面板按连接过滤：换连接时关闭设置弹窗，避免展示旧连接的挂载行。
  settingsOpen.value = false;
  if (!sideConnectionId("left")) {
    leftNav.next();
    path.value = "/";
    entries.value = [];
    selection.value = [];
    activePath.value = "";
    searchQuery.value = "";
    leftQuickPaths.value = [];
    // 整树重建：递增代数，使该栏在途 listing 结果在 await 后被整包丢弃（M-2）。
    treeGenerations.left += 1;
    leftTree.value = createTreeRoot("/", "/");
    void loadDirectory("/").catch((cause) => recoverPaneListing("left", cause));
    void loadQuickPaths("left");
  }
  if (!sideConnectionId("right")) {
    rightNav.next();
    rightPath.value = "/";
    rightEntries.value = [];
    rightSelection.value = [];
    rightActivePath.value = "";
    rightSearchQuery.value = "";
    rightQuickPaths.value = [];
    // 整树重建：递增代数，使该栏在途 listing 结果在 await 后被整包丢弃（M-2）。
    treeGenerations.right += 1;
    rightTree.value = createTreeRoot("/", "/");
    if (dualPane.value) {
      void loadRightDirectory("/").catch((cause) => recoverPaneListing("right", cause));
      void loadQuickPaths("right");
    }
  }
  void loadCapabilities();
  // 整树重建后统一走跟随定位（与 refreshTree 同法）：follow 自行重拉未加载
  // 根并沿路径链展开定位，不再与 expandTreeNode 双轨并存。
  if (leftSideTab.value === "tree") void followTreePath("left", paneDirPath("left"));
  if (rightSideTab.value === "tree") void followTreePath("right", paneDirPath("right"));
  void probeConnections();
  refreshAuditPanel();
}

// P1-2 窄视口（<900px）策略：进入窄视口时默认一次性收起 dock 与双栏——
// 720px 下「双栏 + dock + 双侧栏」会把左栏主区挤到 ~134px（路径栏/搜索框
// 不可用且被 overflow:hidden 静默裁切）。收起后单栏 + 侧栏仍有 ~570px 主区。
// 只做默认收起：用户随后仍可手动重开（窄窗口下自行取舍），跨回宽视口不改
// 持久化偏好。
let viewportWasNarrow = false;
function syncViewportLayout() {
  const narrow = isNarrowViewport(window.innerWidth);
  if (narrow === viewportWasNarrow) return;
  viewportWasNarrow = narrow;
  if (!narrow) return;
  if (dockOpen.value) dockOpen.value = false;
  if (dualPane.value) dualPane.value = false;
}

async function initialize() {
  const api = await waitForHostApi();
  try {
    hostContext.value = await Promise.any([api.ready, api.request<Record<string, unknown>>("host.getContext")]);
  } catch {
    hostContext.value = api.context ?? {};
  }
  // ready 保存 init 时的快照；request 期间 context 可能已经更新。
  hostContext.value = api.context ?? hostContext.value;
  const applyHostEnvironment = () => {
    locale.value = api.locale || "zh-CN";
    if (api.appearance) applyAppearance(document.documentElement, api.appearance);
    else if (isDbxPluginTheme(api.theme)) applyAppearance(document.documentElement, themeToAppearance(api.theme));
  };
  applyHostEnvironment();
  // X-P2/P3/P4 收敛：env（locale/theme）+ context + appearance 订阅统一走
  // shared/frontend/hostThemeRuntime 单点（onEnv 保留 files 的"以 api.locale
  // 为权威源"语义；appearance 契约缺失时经 theme 通道兜底，两套不同时挂）。
  unsubscribeEnvironment = subscribeHostEnvironment<DbxPluginAppearance, DbxPluginTheme>(api, {
    onEnv: () => {
      locale.value = window.dbxPlugin.locale || "zh-CN";
    },
    onContext: updateHostContext,
    onAppearance: (appearance) => applyAppearance(document.documentElement, appearance),
    onTheme: (theme) => applyAppearance(document.documentElement, themeToAppearance(theme)),
  }, { themeChannel: onHostThemeChange });
  // host.getContext 可能先于 ready 完成；迟到的 init 仍需接住 locale/theme/context。
  unsubscribeInit = api.onInit?.((context) => {
    updateHostContext(context);
    applyHostEnvironment();
  });
  unsubscribeEvent = api.onEvent(handleEvent);
  unsubscribeBinary = api.onBinary(handleBinary);
  bindApi((method, params, options) => api.invoke(method, params, options), connectionId.value || null);
  initialized.value = true;
  const version = hostContextVersion;
  await loadCapabilities();
  if (version === hostContextVersion) {
    // issue #68：面板首开（安装/升级/容器重启/刷新后宿主尚未重建连接）首拉
    // 报「连接未注册」时不再静默吞掉。#144 同源升级：单发自愈改为有界自愈
    // 窗口（1s×12s），吸收宿主 connect 重放晚到的时序差。
    await loadDirectory("/").catch((cause) => healBootRestore("left", cause));
    if (version === hostContextVersion) {
      if (dualPane.value) await loadRightDirectory("/").catch((cause) => healBootRestore("right", cause));
      await loadQuickPaths("left");
      if (leftSideTab.value === "tree") void followTreePath("left", paneDirPath("left"));
      if (dualPane.value) {
        if (rightSideTab.value === "tree") void followTreePath("right", paneDirPath("right"));

        await enterLocalPaneIfAtRoot();
        void loadQuickPaths("right");
      }
    }
  }
  void probeConnections();
  pollTimer = window.setInterval(() => {
    if (pollingDisabled) return;
    tracker
      .refresh(invokeAdapter, connectionId.value)
      .then(() => {
        // 终态事件丢失的兜底（L2）：轮询已以 sidecar 为权威刷新 job 状态，
        // 在途等待集合里已终态的条目在此结算。
        for (const jobId of [...awaitingRefresh]) {
          const job = tracker.jobs[jobId];
          if (job && !isActive(job.state)) settleAwaitedRefresh(job);
        }
      })
      .catch((cause) => {
        if (isMethodMissing(cause)) pollingDisabled = true;
      });
  }, 5000);
}

function onContextClick() {
  contextMenu.value = undefined;
  blankMenu.value = undefined;
  sideMenu.value = undefined;
}

function onDocumentKeydown(event: KeyboardEvent) {
  // 快捷键速查：仅无输入焦点时响应 `?`（输入框/文本域/可编辑区不拦截；
  // isComposing 排除输入法组合态外泄，0.1.81 扫描）。
  if (event.key === "?" && !event.metaKey && !event.ctrlKey && !event.altKey && !event.isComposing) {
    const target = event.target as HTMLElement | null;
    const tag = target?.tagName;
    if (tag !== "INPUT" && tag !== "TEXTAREA" && !target?.isContentEditable) {
      event.preventDefault();
      shortcutsOpen.value = true;
      return;
    }
  }
  if (event.key !== "Escape") return;
  // 审计#7：脏草稿确认弹层先收（保留预览与草稿），再按一次才触发关闭确认。
  if (previewDiscardOpen.value) {
    previewDiscardOpen.value = false;
    return;
  }
  if (shortcutsOpen.value) {
    shortcutsOpen.value = false;
    return;
  }
  if (batchRenameOpen.value) {
    // applying 期间不关（见 batchRenameApplying 注释）。
    if (!batchRenameApplying.value) closeBatchRename();
    return;
  }
  // 拖放动作选择（焦点在弹层内时组件自身 Esc 已取消；这里兜底焦点在外的情况）。
  if (dropActionOpen.value) {
    onDropActionCancel();
    return;
  }
  // 同名冲突询问是阻塞上传/下载管线的模态（resolver 挂起），Esc = 取消该批。
  if (fileConflictOpen.value) {
    onFileConflictCancel();
    return;
  }
  // 同步/复制弹窗（Esc 链统一收口，组件不再自带 window 监听）：请求在途
  // 不关闭——半途关闭会让用户不知道任务是否已发起。
  if (syncDialogOpen.value) {
    if (!syncDialogBusy.value) closeSyncDialog();
    return;
  }
  // 计划任务编辑弹窗同语义：保存请求在途不关闭。
  if (scheduleDialogOpen.value) {
    if (!scheduleBusy.value) scheduleDialogOpen.value = false;
    return;
  }
  if (watchModifiedPrompt.value) {
    // Esc = 放弃本次询问（与遮罩点击同语义），不替用户做上传决定。
    void decideWatchModified("dismiss");
    return;
  }
  // 计划任务删除确认（独立 ConfirmDialog 实例）：先于通用 confirm 收。
  if (scheduleDeleteTarget.value) {
    scheduleDeleteTarget.value = null;
    return;
  }
  if (customEditorOpen.value) {
    customEditorOpen.value = false;
    return;
  }
  if (previewPath.value) {
    closePreview();
    return;
  }
  if (confirmOpen.value) {
    closeConfirm();
    return;
  }
  if (transferHistoryConfirmOpen.value) {
    transferHistoryConfirmOpen.value = false;
    return;
  }
  if (mountDialogOpen.value) {
    closeMountDialog();
    return;
  }
  if (settingsOpen.value) {
    closeSettings();
    return;
  }
  // 深度搜索面板是非模态浮层，位于各模态弹窗之下——最后收。
  if (deepSearchOpen.value) {
    closeDeepSearch();
    return;
  }
  closeMenusRestoreFocus();
}

function onToolbarNavigate(target: string) {
  markActiveSide("left");
  void loadDirectory(target).catch(() => undefined);
}

/** 右栏路径跳转（路径栏/上一级/刷新）：同时把右栏标记为活动栏（R3-P1-2）。 */
function onRightNavigate(target: string) {
  markActiveSide("right");
  void loadRightDirectory(target).catch(() => undefined);
}

watch([dockOpen, dockTab], ([, tab]) => {
  if (tab === "audit") auditRef.value?.refresh();
});
// 设置弹窗关闭即清掉偏好编辑期的行内错误（下次打开重新校验）。
watch(settingsOpen, (open) => {
  if (!open) {
    saveDirError.value = "";
    openAppError.value = "";
  }
});

onMounted(() => {
  document.addEventListener("click", onContextClick);
  // 顶栏限速徽标：启动即拉取当前持久化限速（空 = 不限，徽标隐藏）。
  void loadBwlimit();
  document.addEventListener("keydown", onDocumentKeydown);
  // 粘贴上传：document 级冒泡监听——有文件才拦截，无文件放行（不干扰输入框）。
  document.addEventListener("paste", onWorkspacePaste);
  // 宿主 fileTransfer 拖拽（桌面端原生拖入；web/dev host 无此桥时静默跳过）。
  unsubscribeFileDrag = window.dbxPlugin.fileTransfer?.onDragState((active) => (hostDragActive.value = active));
  unsubscribeFileDrop = window.dbxPlugin.fileTransfer?.onDrop(onHostFileDrop);
  window.addEventListener("resize", syncViewportLayout);
  syncViewportLayout();
  // 本机落盘能力探测（决定下载走 sidecar 落盘还是宿主/浏览器兜底）+ 平台
  // 打开方式预设探测（旧 sidecar 方法缺失时隐藏预设区）。
  void probeLocalCapabilities();
  void probeAppPresets();
  void initialize().catch((cause) => {
    loading.value = false;
    listingFailed.value = true;
    error.value = { kind: "failure", detail: errorMessage(cause), inner: errorMessage(cause) };
  });
});

onBeforeUnmount(() => {
  document.removeEventListener("click", onContextClick);
  document.removeEventListener("keydown", onDocumentKeydown);
  document.removeEventListener("paste", onWorkspacePaste);
  window.removeEventListener("resize", syncViewportLayout);
  window.clearTimeout(noticeTimer);
  window.clearTimeout(errorTimer);
  window.clearInterval(pollTimer);
  // schedules 页签兜底轮询（EmitterSlot 单槽的多页签兜底）随卸载停止。
  if (schedulesFallbackTimer !== null) {
    clearInterval(schedulesFallbackTimer);
    schedulesFallbackTimer = null;
  }
  // 在途流式列表会话：卸载时 best-effort 取消，sidecar 不再白做枚举。
  abandonStream("left");
  abandonStream("right");
  // 0.1.81 扫描：卸载时拒掉全部在途帧等待并清空队列——在途下载泵立即按
  // 失败终态收场（而非挂在 30s 帧超时上产生无人处理的 rejection），卸载后
  // sidecar 迟到的帧也不会再重建已释放的 channel 队列。
  for (const waiters of frameWaiters.values()) {
    for (const waiter of waiters) {
      waiter.reject(new Error("workbench unmounted"));
    }
  }
  frameWaiters.clear();
  frameQueue.clear();
  uiIntent.stop();
  unsubscribeEvent?.();
  unsubscribeBinary?.();
  unsubscribeEnvironment?.();
  unsubscribeInit?.();
  unsubscribeFileDrag?.();
  unsubscribeFileDrop?.();
});
</script>

<template>
  <main class="wb-workbench">
    <div v-if="error" class="wb-error-banner" role="alert">
      <span :title="errorDetail">{{ errorText }}</span>
      <!-- R3-P2-10：文本字符 ↻/✕ 换 lucide 图标（对齐 P2-14 先例）。 -->
      <button class="wb-icon-button wb-icon-neutral" v-tip="t('retry')" @click="retryAfterError"><RefreshCw /></button>
      <button class="wb-icon-button wb-icon-neutral" v-tip="t('close')" @click="error = ''"><X /></button>
    </div>
    <div v-if="notice" class="wb-notice" role="status">{{ noticeText }}</div>

    <!-- 审计#17：工具栏为单一 dock 开关（不带 tab = 切换当前页签开/关）；
         带 tab 的旧语义保留，供既有调用方/MCP intent 兼容。 -->
    <FileToolbar
      ref="fileToolbarRef"
      :can-write="canWrite"
      :busy="loading"
      :has-selection="toolbarTarget.hasSelection"
      :dock-open="dockOpen"
      :dock-tab="dockTab"
      :dual-pane="dualPane"
      :connection-name="connectionLabel"
      :connection-color="connection.color"
      :read-only="!canWrite"
      :conn-state="connState"
      :show-mount="canUseMount"
      :can-mount="canMountToolbar"
      :show-open-in-host="canOpenInHost"
      :can-open-in-host="canOpenInHostToolbar"
      :bwlimit="bwlimitActive"
      :starred="toolbarStarred"
      :view-mode="viewMode"
      :icon-size="iconSize"
      :t="t"
      @new-folder="startNewFolder(toolbarTarget.side)"
      @upload="onUpload"
      @upload-folder="onUploadFolder"
      @download="downloadSelection(toolbarTarget.side)"
      @delete="startDelete(toolbarSelectionEntries(toolbarTarget.side), toolbarTarget.side)"
      @toggle-dual-pane="dualPane = !dualPane"
      @mount="mountToolbarTarget"
      @open-in-host="openToolbarInHost"
      @open-settings="openSettings()"
      @bwlimit-click="openSettings('transfer')"
      @bwlimit-set="onBwlimitSave"
      @set-view-mode="setViewMode"
      @set-icon-size="previewIconSize"
      @commit-icon-size="commitIconSize"
      @toggle-favorite="toggleFavorite(toolbarTarget.side)"
      @reconnect="reconnectFromToolbar"
      @toggle-dock="(tab) => { const target = tab ?? dockTab; if (dockOpen && dockTab === target) dockOpen = false; else { dockOpen = true; dockTab = target; if (target === 'audit') auditRef?.refresh(); } }"
    />

    <div class="wb-content">
      <!-- 源栏（左栏）：双栏默认本地 __local__，单栏为当前连接 -->
      <section class="wb-pane wb-pane-source" @dragover.prevent @dragenter="dragOverSide = 'left'" @dragleave="dragOverSide = dragOverSide === 'left' ? null : dragOverSide" @drop.prevent="onDropTo('left', $event)">
        <!-- pane 顶条：双栏时放左栏连接选择（与右栏顶条等高对齐）；单栏时整行隐藏 -->
        <div v-if="dualPane" class="wb-pane-topbar">
          <ConnectionSelect :model-value="leftConnectionId" :options="leftConnections" :label="t('sourceConnection')" :t="t" @change="onLeftConnectionChange" />
        </div>
        <div class="wb-pane-body">
          <!-- 侧栏导航：tree（目录树，默认）/ quick（快捷目录）双 tab，可收起 -->
          <SideNavPanel
            side="left"
            :tab="leftSideTab"
            :collapsed="leftSideCollapsed"
            :width="sidebarWidth"
            :tree-root="leftTree"
            :quick-paths="leftQuickPaths"
            :favorites="leftFavorites"
            :current-path="path"
            :usage="leftRemoteUsage"
            :t="t"
            @update:tab="leftSideTab = $event"
            @update:collapsed="leftSideCollapsed = $event"
            @update:width="sidebarWidth = $event"
            @width-commit="persistSidebarWidth"
            @navigate="navigateQuickPath('left', $event)"
            @toggle-node="expandTreeNode('left', $event)"
            @refresh-tree="refreshTree('left')"
            @node-context="openSideMenu('left', $event)"
          />
          <div class="wb-pane-main">
            <div class="wb-pane-header">
              <button class="wb-icon-button wb-icon-neutral" v-tip="t('up')" :disabled="!path || path === '/'" @click="onToolbarNavigate(parentPath(path))"><ArrowUp /></button>
              <button class="wb-icon-button wb-icon-neutral" v-tip="t('refresh')" :disabled="loading" @click="markActiveSide('left'); refreshDirectory()"><RefreshCw :class="{ 'wb-spin': loading }" /></button>
              <div class="wb-path-toolbar">
                <PathField :path="path" :display-charset="paneDisplayCharset('left')" :root-label="leftRootLabel" :t="t" @navigate="onToolbarNavigate" />
                <span class="wb-search-box">
                  <Search class="wb-search-icon" aria-hidden="true" />
                  <input
                    :value="searchQuery"
                    class="wb-search-input"
                    :placeholder="t('searchPlaceholder')"
                    :aria-label="t('searchLabel')"
                    type="search"
                    spellcheck="false"
                    @input="searchQuery = ($event.target as HTMLInputElement).value"
                    @keydown.down.prevent="onSearchKeydown('left', 'ArrowDown', ($event.target as HTMLInputElement).value)"
                    @keydown.up.prevent="onSearchKeydown('left', 'ArrowUp', ($event.target as HTMLInputElement).value)"
                    @keydown.enter.prevent="onSearchKeydown('left', 'Enter', ($event.target as HTMLInputElement).value)"
                    @keydown.esc.prevent="searchQuery = ''; closeDeepSearch()"
                  />
                </span>
              </div>
            </div>
            <FileTable
              pane-id="left"
              :entries="filteredEntries"
              :selection="selection"
              :active-path="activePath"
              :sort="sort"
              :loading="loading"
              :failed="listingFailed"
              :truncated="entriesTruncated"
              :streaming="leftStreaming"
              :view-mode="viewMode"
              :icon-size="iconSize"
              :can-write="canWrite && !confirmOpen && !previewPath"
              :filtered="Boolean(searchQuery.trim())"
              :bucket-root="Boolean(capabilities?.bucketNamespace)"
              :t="t"
              @update:selection="setPaneSelection('left', $event)"
              @update:active-path="setPaneActivePath('left', $event)"
              @open="(entry) => { markActiveSide('left'); openEntry(entry, 'left'); }"
              @delete="startDelete(toolbarSelectionEntries('left'), 'left')"
              @rename="startRename($event, 'left')"
              @retry="refreshDirectory"
              @contextmenu="openContextMenu('left', $event)"
              @blank-context="openBlank('left', $event)"
              @new-folder="startNewFolder('left')"
              @sort="(column) => sortRouted('left', column)"
              @batch-rename="openBatchRename('left')"
            />
          </div>
        </div>
        <div v-if="dragOverSide === 'left' && dualPane" class="wb-drop-overlay">{{ t("dropToCopy") }}</div>
      </section>

      <!-- 双栏桥：跨栏 copy/move 按钮（A-FILES ①）。R3-P2-1：copy 与 move 的写
           都发生在目标栏，同受 canWrite 门禁（只读态「复制到目标/源栏」禁用）。 -->
      <div v-if="dualPane" class="wb-pane-bridge">
        <button class="wb-icon-button wb-icon-neutral" v-tip="t('copyToTarget')" :disabled="!selection.length || !canWrite || paneTransferBusy" @click="transferBetween('left', false)"><Copy /></button>
        <button class="wb-icon-button wb-icon-neutral" v-tip="t('moveToTarget')" :disabled="!selection.length || !canWrite || paneTransferBusy" @click="transferBetween('left', true)"><ArrowRight /></button>
        <span class="wb-toolbar-separator" />
        <button class="wb-icon-button wb-icon-neutral" v-tip="t('copyToSource')" :disabled="!rightSelection.length || !canWrite || paneTransferBusy" @click="transferBetween('right', false)"><Copy class="wb-flip-h" /></button>
        <button class="wb-icon-button wb-icon-neutral" v-tip="t('moveToSource')" :disabled="!rightSelection.length || !canWrite || paneTransferBusy" @click="transferBetween('right', true)"><ArrowLeft /></button>
      </div>

      <!-- 目标栏（右栏）：目标连接浏览（文件概览已改为弹窗，不占右栏 Tab） -->
      <section
        v-if="dualPane"
        class="wb-pane wb-pane-target"
        @dragover.prevent
        @dragenter="dragOverSide = 'right'"
        @dragleave="dragOverSide = dragOverSide === 'right' ? null : dragOverSide"
        @drop.prevent="onDropTo('right', $event)"
      >
        <!-- P2-11：无可切换连接时整个 topbar 不渲染（v-if 提到容器级），不再留 28px 空条 -->
        <div v-if="targetConnections.length" class="wb-pane-topbar">
          <ConnectionSelect :model-value="targetConnectionId" :options="rightConnections" :label="t('targetConnection')" :t="t" @change="onRightConnectionChange" />
        </div>
        <div class="wb-pane-body">
          <SideNavPanel
            side="right"
            :tab="rightSideTab"
            :collapsed="rightSideCollapsed"
            :width="sidebarWidth"
            :tree-root="rightTree"
            :quick-paths="rightQuickPaths"
            :favorites="rightFavorites"
            :current-path="rightPath"
            :usage="rightRemoteUsage"
            :t="t"
            @update:tab="rightSideTab = $event"
            @update:collapsed="rightSideCollapsed = $event"
            @update:width="sidebarWidth = $event"
            @width-commit="persistSidebarWidth"
            @navigate="navigateQuickPath('right', $event)"
            @toggle-node="expandTreeNode('right', $event)"
            @refresh-tree="refreshTree('right')"
            @node-context="openSideMenu('right', $event)"
          />
          <div class="wb-pane-main">
            <div class="wb-pane-header">
              <button class="wb-icon-button wb-icon-neutral" v-tip="t('up')" :disabled="!rightPath || rightPath === '/'" @click="onRightNavigate(parentPath(rightPath))"><ArrowUp /></button>
              <button class="wb-icon-button wb-icon-neutral" v-tip="t('refresh')" :disabled="rightLoading" @click="markActiveSide('right'); refreshRightDirectory()"><RefreshCw :class="{ 'wb-spin': rightLoading }" /></button>
              <div class="wb-path-toolbar">
                <PathField :path="rightPath" :display-charset="paneDisplayCharset('right')" :root-label="bucketRootLabel" :t="t" @navigate="onRightNavigate" />
                <span class="wb-search-box">
                  <Search class="wb-search-icon" aria-hidden="true" />
                  <input
                    :value="rightSearchQuery"
                    class="wb-search-input"
                    :placeholder="t('searchPlaceholder')"
                    :aria-label="t('searchLabel')"
                    type="search"
                    spellcheck="false"
                    @input="rightSearchQuery = ($event.target as HTMLInputElement).value"
                    @keydown.down.prevent="onSearchKeydown('right', 'ArrowDown', ($event.target as HTMLInputElement).value)"
                    @keydown.up.prevent="onSearchKeydown('right', 'ArrowUp', ($event.target as HTMLInputElement).value)"
                    @keydown.enter.prevent="onSearchKeydown('right', 'Enter', ($event.target as HTMLInputElement).value)"
                    @keydown.esc.prevent="rightSearchQuery = ''; closeDeepSearch()"
                  />
                </span>
              </div>
            </div>
            <FileTable
              pane-id="right"
              :entries="filteredRightEntries"
              :selection="rightSelection"
              :active-path="rightActivePath"
              :sort="rightSort"
              :loading="rightLoading"
              :failed="rightListingFailed"
              :truncated="rightEntriesTruncated"
              :streaming="rightStreaming"
              :view-mode="viewMode"
              :icon-size="iconSize"
              :can-write="canWrite && !confirmOpen && !previewPath"
              :filtered="Boolean(rightSearchQuery.trim())"
              :bucket-root="Boolean(capabilities?.bucketNamespace)"
              :t="t"
              @update:selection="setPaneSelection('right', $event)"
              @update:active-path="setPaneActivePath('right', $event)"
              @open="(entry) => { markActiveSide('right'); openEntry(entry, 'right'); }"
              @delete="startDelete(toolbarSelectionEntries('right'), 'right')"
              @rename="startRename($event, 'right')"
              @retry="refreshRightDirectory"
              @contextmenu="openContextMenu('right', $event)"
              @blank-context="openBlank('right', $event)"
              @sort="(column) => sortRouted('right', column)"
              @batch-rename="openBatchRename('right')"
              @new-folder="startNewFolder('right')"
            />
          </div>
        </div>
        <div v-if="dragOverSide === 'right' && dualPane" class="wb-drop-overlay">{{ t("dropToCopy") }}</div>
      </section>

      <aside v-if="dockOpen" class="wb-dock">
        <!-- 审计#12：页签补 tablist/tab 语义 + roving tabindex + ←→ 循环切换。 -->
        <div class="wb-dock-tabs" role="tablist" @contextmenu.prevent @keydown="onTablistArrowKeys">
          <button role="tab" :aria-selected="dockTab === 'transfers'" :tabindex="dockTab === 'transfers' ? 0 : -1" :class="{ 'is-active': dockTab === 'transfers' }" @click="dockTab = 'transfers'">{{ t("transferPanel") }}</button>
          <button role="tab" :aria-selected="dockTab === 'stats'" :tabindex="dockTab === 'stats' ? 0 : -1" :class="{ 'is-active': dockTab === 'stats' }" @click="dockTab = 'stats'">{{ t("statsPanel") }}</button>
          <button role="tab" :aria-selected="dockTab === 'audit'" :tabindex="dockTab === 'audit' ? 0 : -1" :class="{ 'is-active': dockTab === 'audit' }" @click="dockTab = 'audit'">{{ t("auditPanel") }}</button>
          <button role="tab" :aria-selected="dockTab === 'connection'" :tabindex="dockTab === 'connection' ? 0 : -1" :class="{ 'is-active': dockTab === 'connection' }" @click="dockTab = 'connection'">{{ t("connectionPanel") }}</button>
          <button role="tab" :aria-selected="dockTab === 'schedules'" :tabindex="dockTab === 'schedules' ? 0 : -1" :class="{ 'is-active': dockTab === 'schedules' }" @click="dockTab = 'schedules'">{{ t("schedulesPanel") }}</button>
        </div>
        <div class="wb-dock-body">
          <TransferPanel
            v-if="dockTab === 'transfers'"
            :jobs="transferJobs"
            :t="t"
            :retryable-ids="retryableTransferIds"
            @cancel="cancelTransfer"
            @clear-history="transferHistoryConfirmOpen = true"
            @retry="retryTransfer"
            @delete="deleteTransferRecord"
            @reveal="revealTransferTarget"
            @open="openTransferTarget"
            @open-app="openTransferWithApp"
          />
          <StatsPanel
            v-else-if="dockTab === 'stats'"
            :jobs="transferJobs"
            :usage="activeRemoteUsage"
            :bwlimit="bwlimitActive"
            :t="t"
          />
          <AuditPanel v-else-if="dockTab === 'audit'" ref="auditRef" :t="t" />
          <SchedulesPanel
            v-else-if="dockTab === 'schedules'"
            :tasks="scheduleTasks"
            :runs="scheduleRuns"
            :locale="locale"
            :t="t"
            @create="openScheduleCreate"
            @edit="openScheduleEdit"
            @delete="scheduleDeleteTarget = $event"
            @run-now="onScheduleRunNow"
            @cancel-run="onScheduleCancelRun"
            @toggle="onScheduleToggle"
          />
          <div v-else style="display: flex; flex-direction: column; gap: 10px">
            <div class="wb-transfer-item">
              <div class="wb-transfer-title"><strong>{{ connectionLabel }}</strong></div>
              <div class="wb-transfer-meta">
                <span>{{ connection.protocol ?? "" }}</span>
                <span v-if="connection.readOnly || capabilities?.readOnly" class="wb-readonly-badge">{{ t("readOnly") }}</span>
              </div>
            </div>
            <div class="wb-muted" style="font-size: 11px">{{ t("customConfigTitle") }}</div>
            <CustomConfigEditor :t="t" @notice="showNotice" @error="showError" />
          </div>
        </div>
      </aside>
      <!-- 宿主级拖拽提示（fileTransfer.onDragState）：pane 内拖拽已有点位 overlay
           时让位（互斥），避免两层提示叠加。 -->
      <div v-if="hostDragActive && !dragOverSide" class="wb-drop-overlay wb-host-drop-overlay">{{ t("dropToUpload") }}</div>
    </div>

    <!-- 文件概览弹窗：来自任一栏的预览/压缩包列表；遮罩点击 / Esc / 关闭按钮均可关闭。
         审计#7：dialog 语义 + aria-modal + Tab 焦点陷阱；脏草稿关闭先确认。
         对标 rclone-dashboard：面板可拖拽缩放（右下握把）、可最小化为悬浮 pill
         （is-minimized 仅隐藏面板，PreviewPane 保持挂载，草稿不丢）。 -->
    <div
      v-if="previewPath"
      ref="previewOverlayEl"
      class="wb-preview-overlay"
      :class="{ 'is-minimized': previewMinimized }"
      role="dialog"
      aria-modal="true"
      :aria-label="previewTitle"
      :style="previewPanelStyle"
      @click.self="closePreview"
      @keydown="onPreviewTabKeydown"
    >
      <PreviewPane
        ref="previewRef"
        :path="previewPath"
        :can-write="canWrite"
        :appearance="appearance"
        :connection-id="previewConnectionId"
        :allow-minimize="true"
        :t="t"
        :editors="externalEditors"
        :editor-config="editorConfig"
        :can-open-local="canSaveLocal"
        @close="closePreview"
        @saved="onPreviewSaved"
        @download="onPreviewDownload"
        @minimize="minimizePreview"
        @open-settings="openSettings('openWith')"
        @open-with="openPreviewWith"
        @custom-command="beginPreviewCustomCommand"
        @request-editors="ensureExternalEditors"
      />
      <div
        class="wb-preview-grip"
        aria-hidden="true"
        @pointerdown.prevent="onPreviewGripPointerdown"
      />
    </div>

    <!-- 最小化 pill：点击还原预览；仅预览存在时出现。 -->
    <button v-if="previewPath && previewMinimized" type="button" class="wb-preview-pill" :title="previewTitle" @click="restorePreview">
      <FileText aria-hidden="true" />
      <span>{{ previewTitle }}</span>
    </button>

    <!-- 挂载到本机：独立顶层弹窗（内嵌本机目录浏览器，直接选目录）。 -->
    <MountDialog
      v-if="mountDialogOpen"
      :t="t"
      @close="closeMountDialog"
      @confirm="onMountDialogConfirm"
    />

    <SyncDialog
      v-if="syncDialogOpen"
      :t="t"
      :kind="syncDialogKind"
      :source-path="syncDialogEntry?.path ?? ''"
      :default-target="syncDialogDraft"
      :bisync-state="syncDialogBisyncState"
      :connection-id="syncDialogSourceConnectionId"
      :busy="syncDialogBusy"
      @close="closeSyncDialog"
      @confirm="onSyncDialogConfirm"
      @pair-change="onSyncPairChange"
    />

    <!-- 自定义编辑器命令弹窗（1:1 复刻 ssh customCommand 弹窗）：命令串由
         sidecar argv 化执行（不过 shell，{file} 占位符替换本地副本路径），
         「记住为默认」写入 {pattern → customId} 关联（pattern 取扩展名掩码）。 -->
    <div v-if="customEditorOpen" class="wb-dialog-backdrop" @click.self="customEditorOpen = false">
      <div ref="customEditorEl" class="wb-dialog" role="dialog" aria-modal="true" :aria-label="t('sftpEdit.customCommandTitle')" @keydown="onCustomEditorKeydown">
        <header>{{ t("sftpEdit.customCommandTitle") }}</header>
        <div class="wb-dialog-body">
          <input
            v-model="customEditorName"
            spellcheck="false"
            :placeholder="t('sftpEdit.customEditorNamePlaceholder')"
            :aria-label="t('sftpEdit.customEditorNamePlaceholder')"
          />
          <input
            v-model="customEditorCommand"
            ref="customEditorCommandEl"
            class="wb-mono"
            spellcheck="false"
            :placeholder="t('sftpEdit.customEditorCommandPlaceholder')"
            :aria-label="t('sftpEdit.customEditorCommandPlaceholder')"
            @keydown.enter="commitCustomEditor"
          />
          <p class="wb-settings-help">{{ t("sftpEdit.customEditorCommandHint") }}</p>
          <label>
            <input v-model="customEditorRemember" type="checkbox" />
            <span>{{ t("sftpEdit.rememberAssociation", { pattern: customEditorPattern }) }}</span>
          </label>
        </div>
        <footer>
          <button type="button" class="wb-dialog-cancel" @click="customEditorOpen = false">{{ t("cancel") }}</button>
          <button type="button" class="wb-dialog-primary" :disabled="!customEditorCommand.trim()" @click="commitCustomEditor">{{ t("sftpEdit.customCommandRun") }}</button>
        </footer>
      </div>
    </div>

    <!-- 外部编辑器保存回传确认（ask 策略，1:1 复刻 ssh 确认队列）：一次保存
         只弹一次，按会话排队逐个决议；遮罩 = 本次保存不回传（dismiss）。 -->
    <div v-if="watchModifiedPrompt" class="wb-dialog-backdrop" @click.self="decideWatchModified('dismiss')">
      <div class="wb-dialog" role="alertdialog" aria-modal="true" :aria-label="t('sftpEdit.modifiedTitle')">
        <header>{{ t("sftpEdit.modifiedTitle") }}</header>
        <div class="wb-dialog-body">
          <p style="margin: 0">{{ t("sftpEdit.modifiedMessage", { name: watchModifiedPrompt.name }) }}</p>
        </div>
        <footer>
          <button type="button" class="wb-dialog-cancel" @click="decideWatchModified('always')">{{ t("sftpEdit.alwaysUpload") }}</button>
          <button type="button" class="wb-dialog-primary" @click="decideWatchModified('upload')">{{ t("sftpEdit.uploadOnce") }}</button>
        </footer>
      </div>
    </div>

    <!-- 独立设置弹窗（对标 ssh 插件 settings-modal）：左侧分类导航 + 右侧内容
         面板，Esc/遮罩/关闭钮均可关闭；Tab 焦点陷阱同预览弹窗。dock 只保留
         transfers/audit/connection，设置不再挤在 dock 页签里。 -->
    <div
      v-if="settingsOpen"
      ref="settingsOverlayEl"
      class="wb-settings-backdrop"
      role="dialog"
      aria-modal="true"
      :aria-label="t('settings')"
      @click.self="closeSettings"
      @keydown="onSettingsTabKeydown"
    >
      <div class="wb-settings-modal" :style="settingsWinStyle">
        <header>
          <strong>{{ t("settings") }}</strong>
          <button class="wb-icon-button wb-icon-neutral" v-tip="t('close')" @click="closeSettings"><X /></button>
        </header>
        <div class="wb-settings-layout">
          <nav class="wb-settings-nav" aria-label="settings categories">
            <button
              v-for="cat in settingsCategories"
              :key="cat.id"
              type="button"
              class="wb-settings-nav-item"
              :class="{ 'is-active': settingsCategory === cat.id }"
              @click="settingsCategory = cat.id"
            ><component :is="cat.icon" class="wb-settings-nav-icon" /> {{ t(cat.labelKey) }}</button>
          </nav>
          <div class="wb-settings-content">
            <!-- 单实例常驻：切换分类不卸载组件，各区块未保存草稿得以保留。 -->
            <SettingsPanel
              v-if="settingsCategory !== 'mounts'"
              ref="settingsPanelRef"
              @dirty="settingsDirty = $event"
              :section="panelSection"
              :t="t"
              :can-save-local="canSaveLocal"
              :save-dir="saveDirDraft"
              :default-save-dir="localDownloadDir"
              :download-dir-error="saveDirError"
              :open-app="openAppPrefs"
              :open-app-error="openAppError"
              :presets="appPresets"
              :editor-config="editorConfig"
              :editors="externalEditors"
              :bwlimit="bwlimitDraft"
              :bwlimit-error="bwlimitError"
              :conflict-policy="conflictPolicy"
              @save-dir="onSaveDirChange"
              @save-conflict-policy="onConflictPolicySave"
              @save-open-app="onOpenAppPrefsChange"
              @save-bwlimit="onBwlimitSave"
              @save-editor-config="updateEditorConfig"
            />
            <div v-else class="wb-settings-pane" :aria-busy="mountsLoading">
              <DesktopOnlyCard v-if="!canSaveLocal" :t="t" />
              <template v-else>
              <p class="wb-settings-help">{{ t("mounts.help") }}</p>
              <div class="wb-mounts-actions">
                <button class="wb-toolbar-button" :disabled="mountsLoading" @click="openMountDialog()"><HardDrive /> {{ t("mounts.mountNow") }}</button>
                <button class="wb-icon-button wb-icon-neutral" v-tip="t('refresh')" :disabled="mountsLoading" @click="loadMounts"><RefreshCw :class="{ 'wb-spin': mountsLoading }" /></button>
              </div>
              <p v-if="mountsError" class="wb-settings-error" role="alert">{{ t("mounts.loadFailed") }}</p>
              <p v-else-if="!mountsLoading && !mountsList.length" class="wb-settings-help">{{ t("mounts.empty") }}</p>
              <ul v-else-if="mountsList.length" class="wb-mounts-list">
                <li v-for="row in mountsList" :key="row.mountId">
                  <div class="wb-mounts-main">
                    <strong>{{ mountStrategyLabel(row.strategy) }}</strong>
                    <span class="wb-mono">{{ row.mountPoint ?? `:${row.gatewayPort ?? ""}` }}</span>
                    <span v-if="mountStatsText(row.mountId)" class="wb-mounts-stats">{{ mountStatsText(row.mountId) }}</span>
                    <span v-if="row.mounted === false" class="wb-settings-error">{{ t("mounts.stale") }}</span>
                  </div>
                  <span class="wb-mounts-badge">{{ t("mounts.readOnly") }}</span>
                  <button class="wb-icon-button wb-icon-neutral" :disabled="refreshBusyId === row.mountId" v-tip="t('mountRefresh.button')" @click="refreshMountCache(row)"><RefreshCw /></button>
                  <button class="wb-icon-button wb-icon-neutral" :disabled="unmountBusyId === row.mountId" v-tip="t('mounts.unmount')" @click="unmountMount(row)"><Eject /></button>
                </li>
              </ul>
              </template>
              <!-- 本机共享（files/serve/*）：挂载列表下方常驻区块 -->
              <div class="wb-settings-heading">
                <strong>{{ t("shareSectionTitle") }}</strong>
                <button class="wb-icon-button wb-icon-neutral" v-tip="t('refresh')" :disabled="sharesLoading" @click="loadShares"><RefreshCw :class="{ 'wb-spin': sharesLoading }" /></button>
              </div>
              <p v-if="sharesError" class="wb-settings-error" role="alert">{{ t("operationFailed", { error: sharesError }) }}</p>
              <p v-else-if="!sharesLoading && !sharesList.length" class="wb-settings-help">{{ t("shareEmpty") }}</p>
              <ul v-else-if="sharesList.length" class="wb-shares-list">
                <li v-for="row in sharesList" :key="row.serveId">
                  <div class="wb-mounts-main">
                    <strong>{{ row.serveType.toUpperCase() }}</strong>
                    <span class="wb-mono">{{ row.url }}</span>
                  </div>
                  <button class="wb-icon-button wb-icon-neutral" :disabled="shareBusyId === row.serveId" v-tip="t('shareStop')" @click="stopShare(row)"><X /></button>
                </li>
              </ul>
            </div>
          </div>
          </div>
          <!-- 统一保存：任一区块有未保存修改时点亮；成功通知由各链路自发。
               注意 footer 必须是 modal（纵向 flex）的直接子级——放在
               wb-settings-layout（横向 flex）里会被当作第三列渲染。 -->
          <footer class="wb-settings-footer">
            <span class="wb-muted">{{ settingsDirty ? t("settingsUnsavedHint") : "" }}</span>
            <button class="wb-action-button wb-settings-save" type="button" :disabled="!settingsDirty || settingsSaving" @click="onSettingsSave">{{ t("settingsSave") }}</button>
          </footer>
        <!-- 右下角拉伸柄：拖动调尺寸，松手即记忆（prefs.settingsWin）。 -->
        <div class="wb-settings-grip" aria-hidden="true" @pointerdown="onSettingsGripPointerdown"></div>
        </div>
      </div>

    <!-- 统一右键菜单（A-FILES ④b）：源栏/目标栏共用；多选时切批量动作面。
         R3-P2-8：role="menu"/menuitem 语义。 -->
    <div v-if="contextMenu" ref="menuEl" class="wb-context-menu" role="menu" :style="{ left: `${contextMenu.x}px`, top: `${contextMenu.y}px` }" @click.stop @keydown="onMenuArrowKeys">
      <template v-if="contextMenu.selection.length > 1">
        <button role="menuitem" @click="menuAction('open')"><FolderOpen /> {{ t("openDirectory") }}</button>
        <!-- 打包下载：仅当所选全部为目录（parity-tools）。 -->
        <button v-if="contextMenuAllDirs" role="menuitem" @click="menuAction('archiveDownloadSelected')"><FileArchive /> {{ t("archiveDownloadSelected", { count: contextMenu.selection.length }) }}</button>
        <button role="menuitem" @click="menuAction('downloadSelected')"><Download /> {{ t("downloadSelected") }}</button>
        <!-- R3-P2-1：只读态「复制到目标栏」与 move 同受 canWrite 门禁（写发生在目标栏）。 -->
        <button v-if="dualPane && canWrite" role="menuitem" @click="menuAction('copySelected')"><Copy /> {{ t("copyToTarget") }}</button>
        <button v-if="dualPane && canWrite" role="menuitem" @click="menuAction('moveSelected')"><FolderInput /> {{ t("moveToTarget") }}</button>
        <button v-if="canWrite" role="menuitem" @click="menuAction('compressSelected')"><FileArchive /> {{ t("compressSelected", { count: contextMenu.selection.length }) }}</button>
        <!-- 批量重命名（parity-tools）：只读态禁用，与删除项同一门禁形态。 -->
        <button role="menuitem" :disabled="!canWrite" @click="menuAction('batchRenameSelected')"><Pencil /> {{ t("batchRenameMenu") }}</button>
        <hr />
        <button role="menuitem" class="is-danger" :disabled="!canWrite" @click="menuAction('deleteSelected')"><Trash2 /> {{ t("deleteSelected") }}</button>
        <hr />
        <button role="menuitem" @click="menuAction('copyPath')"><Link2 /> {{ t("copyPath") }}</button>
      </template>
      <template v-else>
        <!-- 常用置顶：打开/预览/下载 → 编辑变换 → 分析校验 → 同步导入分享 → 维护 → 删除独立危险区 → 剪贴板。 -->
        <button v-if="contextMenu.entry.kind === 'directory'" role="menuitem" @click="menuAction('open')"><FolderOpen /> {{ t("openDirectory") }}</button>
        <button v-if="contextMenu.entry.kind === 'file' && !isArchivePath(contextMenu.entry.path)" role="menuitem" @click="menuAction('preview')"><Eye /> {{ t("preview") }}</button>
        <!-- 打开方式（1:1 复刻 ssh 子菜单流）：唯一入口——系统默认 + 编辑器
             目录可用项 + 自定义编辑器 + 「自定义命令…」；选中即开（一次性，
             不写关联），勾选标识当前关联/默认解析命中（右对齐），关联管理在
             设置「打开方式」区。web/docker 的 sidecar 不在本机，canSaveLocal
             未探测到前不渲染。 -->
        <div v-if="contextMenu.entry.kind === 'file' && canSaveLocal && !isArchivePath(contextMenu.entry.path)" class="wb-menu-sub" role="none" @mouseenter="toggleOpenWithSub(true)" @mouseleave="toggleOpenWithSub(false)">
          <!-- 点击恒为展开而非取反：hover 已把子菜单打开，取反会让紧随的点击
               立即关掉它（走查实测）；收口走鼠标移出/Esc。 -->
          <button role="menuitem" :aria-haspopup="true" :aria-expanded="openWithSubOpen" @click="toggleOpenWithSub(true)"><ExternalLink /> {{ t("openWithMenu") }}<ChevronRight class="wb-menu-sub-chevron" /></button>
          <div v-if="openWithSubOpen" class="wb-context-menu wb-context-submenu" role="menu">
            <button role="menuitem" @click="openWithSystemEntry(contextMenu.entry, contextMenu.side)">{{ t("sftpEdit.systemDefault") }}<Check v-if="!mappedEditorIdFor(contextMenu.entry.name)" class="wb-menu-check" /></button>
            <template v-if="availableExternalEditors.length">
              <hr />
              <button v-for="editor in availableExternalEditors" :key="`known-${editor.id}`" role="menuitem" :title="editor.launch.kind === 'exe' ? editor.launch.exe : editor.launch.appId" @click="openWithKnownEntry(contextMenu.entry, contextMenu.side, editor)">{{ editor.name }}<Check v-if="mappedEditorIdFor(contextMenu.entry.name) === editor.id" class="wb-menu-check" /></button>
            </template>
            <template v-if="editorConfig.customEditors.length">
              <hr />
              <button v-for="editor in editorConfig.customEditors" :key="`custom-${editor.id}`" role="menuitem" :title="editor.command" @click="openWithCustomEntry(contextMenu.entry, contextMenu.side, editor)">{{ editor.name }}<Check v-if="mappedEditorIdFor(contextMenu.entry.name) === editor.id" class="wb-menu-check" /></button>
            </template>
            <hr />
            <button role="menuitem" @click="beginCustomEditorCommand(contextMenu.entry, contextMenu.side)"><Pencil /> {{ t("sftpEdit.customCommand") }}</button>
          </div>
        </div>
        <button v-if="contextMenu.entry.kind === 'file' && isArchivePath(contextMenu.entry.path)" role="menuitem" @click="menuAction('archiveContents')"><Archive /> {{ t("archiveContents") }}</button>
        <button v-if="contextMenu.entry.kind === 'file'" role="menuitem" @click="menuAction('download')"><Download /> {{ t("download") }}</button>
        <!-- 打包下载（parity-tools）：目录条目的「压缩包下载」动作。 -->
        <button v-if="contextMenu.entry.kind === 'directory'" role="menuitem" @click="menuAction('archiveDownload')"><FileArchive /> {{ t("archiveDownloadMenu") }}</button>
        <hr />
        <button v-if="canWrite" role="menuitem" @click="menuAction('rename')"><Pencil /> {{ t("rename") }}</button>
        <button v-if="canWrite" role="menuitem" @click="menuAction('copy')"><Copy /> {{ t("transferKind.copy") }}…</button>
        <button v-if="canWrite" role="menuitem" @click="menuAction('move')"><FolderInput /> {{ t("transferKind.move") }}…</button>
        <button v-if="contextMenu.entry.kind === 'file' && isArchivePath(contextMenu.entry.path) && canWrite" role="menuitem" @click="menuAction('extract')"><FileOutput /> {{ t("extractTo") }}</button>
        <button v-if="canWrite" role="menuitem" @click="menuAction('compress')"><FileArchive /> {{ t("compress") }}</button>
        <hr />
        <button v-if="contextMenu.entry.kind === 'directory'" role="menuitem" @click="menuAction('computeSize')"><Calculator /> {{ t("computeSize") }}</button>
        <button role="menuitem" @click="menuAction('entryInfo')"><Info /> {{ t("entryInfo") }}</button>
        <button v-if="contextMenu.entry.kind === 'directory' && canWrite" role="menuitem" @click="menuAction('hashsum')"><FileCheck /> {{ t("hashsumMenu") }}</button>
        <button v-if="contextMenu.entry.kind === 'directory'" role="menuitem" @click="menuAction('checkDir')"><Scale /> {{ t("checkDirMenu") }}</button>
        <button v-if="isSumFile(contextMenu.entry)" role="menuitem" @click="menuAction('verifySum')"><ShieldCheck /> {{ t("verifySumMenu") }}</button>
        <button v-if="contextMenu.entry.kind === 'directory' && canWrite" role="menuitem" @click="menuAction('syncDir')"><ArrowRightLeft /> {{ t("transferKind.syncDir") }}…</button>
        <button v-if="contextMenu.entry.kind === 'directory' && canWrite" role="menuitem" @click="menuAction('copyDir')"><FolderSymlink /> {{ t("transferKind.copyDir") }}…</button>
        <button v-if="contextMenu.entry.kind === 'directory' && canWrite" role="menuitem" @click="menuAction('bisyncDir')"><ArrowRightLeft /> {{ t("bisyncMenu") }}…</button>
        <button v-if="contextMenu.entry.kind === 'directory' && canWrite" role="menuitem" @click="menuAction('copyurl')"><Link /> {{ t("copyurlMenu") }}</button>
        <button v-if="contextMenu.entry.kind === 'directory' && canWrite" role="menuitem" @click="menuAction('indexDir')"><FileText /> {{ t("indexDirMenu") }}</button>
        <hr />
        <button v-if="contextMenu.entry.kind === 'directory' && canWrite" role="menuitem" @click="menuAction('rmdirs')"><FolderMinus /> {{ t("rmdirsMenu") }}</button>
        <button v-if="canUseMount && contextMenu.entry.kind === 'directory'" role="menuitem" @click="menuAction('mountLocal')"><HardDrive /> {{ t("mountToLocal") }}</button>
        <button v-if="contextMenu.entry.kind === 'directory'" role="menuitem" @click="menuAction('serveHttp')"><Globe /> {{ t("shareHttpMenu") }}</button>
        <button v-if="contextMenu.entry.kind === 'directory'" role="menuitem" @click="menuAction('serveWebdav')"><Share2 /> {{ t("shareWebdavMenu") }}</button>
        <hr />
        <button role="menuitem" class="is-danger" :disabled="!canWrite" @click="menuAction('delete')"><Trash2 /> {{ t("delete") }}</button>
        <hr />
        <button role="menuitem" @click="menuAction('copyPath')"><Link2 /> {{ t("copyPath") }}</button>
        <button role="menuitem" @click="menuAction('copyName')"><FileText /> {{ t("copyName") }}</button>
        <button v-if="capabilities?.presign" role="menuitem" @click="menuAction('copyPublicLink')"><Link /> {{ t("copyPublicLink") }}</button>
        <button v-if="capabilities?.presign" role="menuitem" @click="menuAction('copyPublicLinkExpiring')"><Link /> {{ t("copyPublicLinkExpiring") }}</button>
        <button v-if="capabilities?.presign && capabilities?.scheme === 's3' && contextMenu.entry.kind === 'file'" role="menuitem" @click="menuAction('copyPublicLinkHeaders')"><Link /> {{ t("copyPublicLinkHeaders") }}</button>
        <button v-if="supportsBucketDomain(connection.protocol) && sideConnectionId(contextMenu.side) !== LOCAL_CONNECTION_ID" role="menuitem" @click="menuAction('bucketDomain')"><Link2 /> {{ t("bucketDomainMenu") }}</button>
        <button v-if="capabilities?.chmod && canWrite" role="menuitem" @click="menuAction('chmod')"><ShieldCheck /> {{ t("chmodMenu") }}</button>
      </template>
    </div>

    <!-- 空白区右键菜单（P-FILES）：拦截浏览器默认菜单，给出新建/刷新动作 -->
    <div v-if="blankMenu" ref="menuEl" class="wb-context-menu" role="menu" :style="{ left: `${blankMenu.x}px`, top: `${blankMenu.y}px` }" @click.stop @keydown="onMenuArrowKeys">
      <button :disabled="!canWrite" role="menuitem" @click="blankMenuAction('newFolder')"><FolderPlus /> {{ t("newFolder") }}</button>
      <button :disabled="!canWrite" role="menuitem" @click="blankMenuAction('newFile')"><FilePlus /> {{ t("newFileTitle") }}</button>
      <hr />
      <button role="menuitem" @click="blankMenuAction('refresh')"><RefreshCw /> {{ t("refresh") }}</button>
      <hr />
      <button role="menuitem" @click="blankMenuAction('shortcuts')"><Keyboard /> {{ t("shortcutsMenu") }}</button>
      <hr />
      <button role="menuitem" @click="blankMenuAction('cleanup')"><Trash2 /> {{ t("cleanupMenu") }}</button>
    </div>

    <!-- 侧栏右键菜单（P-FILES）：目录树/快捷目录行 → 打开 / 在另一栏打开 / 复制 -->
    <div v-if="sideMenu" ref="menuEl" class="wb-context-menu" role="menu" :style="{ left: `${sideMenu.x}px`, top: `${sideMenu.y}px` }" @click.stop @keydown="onMenuArrowKeys">
      <button role="menuitem" @click="sideMenuAction('open')"><FolderOpen /> {{ t("openDirectory") }}</button>
      <button v-if="dualPane" role="menuitem" @click="sideMenuAction('openOther')">
        <PanelRight v-if="sideMenu.side === 'left'" />
        <PanelLeft v-else />
        {{ sideMenu.side === "left" ? t("openInRight") : t("openInLeft") }}
      </button>
      <!-- 收藏切换（rclone-ui parity）：树行/快捷目录行按当前收藏态切文案；fav 行恒为移除。 -->
      <button role="menuitem" @click="sideMenuAction('toggleFav')">
        <StarOff v-if="sideMenuFavorited" />
        <Star v-else />
        {{ sideMenuFavorited ? t("favRemove") : t("favAdd") }}
      </button>
      <hr />
      <button role="menuitem" @click="sideMenuAction('copyPath')"><Link2 /> {{ t("copyPath") }}</button>
      <button role="menuitem" @click="sideMenuAction('copyName')"><FileText /> {{ t("copyName") }}</button>
      <hr />
      <button v-if="canUseMount" role="menuitem" @click="sideMenuAction('mountLocal')"><HardDrive /> {{ t("mountToLocal") }}</button>
    </div>

    <!-- 深度搜索结果（files/search）：点击行跳到该文件所在目录 -->
    <div v-if="deepSearchOpen" class="wb-deepsearch" role="dialog" :aria-label="t('deepSearchTitle')">
      <header>
        <strong>{{ t("deepSearchTitle") }}</strong>
        <button class="wb-icon-button wb-icon-neutral" v-tip="t('close')" @click="closeDeepSearch"><X /></button>
      </header>
      <p v-if="deepSearchBusy" class="wb-muted">{{ t("loading") }}</p>
      <p v-else-if="!deepSearchResults.length" class="wb-muted">{{ t("deepSearchNoResults") }}</p>
      <template v-else>
        <ul class="wb-deepsearch-list">
          <li v-for="(entry, index) in deepSearchResults" :key="entry.path">
            <button type="button" :class="{ 'is-active': deepSearchIndex === index }" @click="openDeepSearchResult(entry)">
              <span class="wb-mono">{{ entry.path }}</span>
              <span class="wb-muted">{{ formatBytes(entry.size) }}</span>
            </button>
          </li>
        </ul>
        <p v-if="deepSearchTruncated" class="wb-muted">{{ t("deepSearchTruncated") }}</p>
      </template>
    </div>

    <ConfirmDialog
      :open="confirmOpen"
      :title="confirmTitleText"
      :body="confirmBodyText"
      :danger="confirmDanger"
      :danger-list="confirmDangerList"
      :warning="confirmFormWarning"
      :confirm-label="confirmLabel"
      :cancel-label="t('cancel')"
      :busy="confirmBusy"
      :confirm-disabled="confirmInputBlocked"
      @confirm="onConfirm"
      @cancel="closeConfirm"
    >
      <!-- 路径目标类表单：输入行 + 内嵌目录选择器（copy/move/extract/compress/check）。 -->
      <PathBrowseField
        v-if="confirmFieldSpec?.browse"
        v-model="confirmDraft"
        :t="t"
        :label="confirmFieldSpec.label"
        :placeholder="confirmFieldSpec.placeholder"
        :connection-id="confirmConnectionId"
        :mode="confirmFieldSpec.mode"
        @submit="!confirmDanger && !confirmInputBlocked && onConfirm()"
      />
      <!-- 其余输入类表单（新建/重命名/URL）：单行输入，Enter 确认。 -->
      <label v-else-if="confirmFieldSpec" class="wb-confirm-field">
        <span>{{ confirmFieldSpec.label }}</span>
        <input v-model="confirmDraft" spellcheck="false" :placeholder="confirmFieldSpec.placeholder" @keydown.enter.prevent="!confirmDanger && !confirmInputBlocked && onConfirm()" />
      </label>
      <span v-if="confirmFieldSpec?.hint" class="wb-confirm-hint">{{ confirmFieldSpec.hint }}</span>
    </ConfirmDialog>

    <!-- 跨栏拖放动作选择（rclone-ui parity）：复制/移动二选一，确认后才执行
         传输（冲突预检/覆盖确认在既有 transferBetween 链路内）。 -->
    <DropActionDialog
      :open="dropActionOpen"
      :target-path="dropActionPending?.destPath ?? ''"
      :count="dropActionPending?.list.length ?? 0"
      :t="t"
      @choose="onDropActionChoose"
      @cancel="onDropActionCancel"
    />

    <!-- POSIX 权限修改（files/chmod，issue #97；SFTP/FTP 连接出现菜单项，
         FTP 需服务器支持 SITE CHMOD，否则报可操作错误）。 -->
    <ConfirmDialog
      :open="chmodOpen"
      :title="t('chmodTitle')"
      :body="chmodTargets.length > 1 ? t('chmodBodyMany', { count: chmodTargets.length }) : t('chmodBody', { path: chmodEntry?.path ?? '' })"
      :confirm-label="t('chmodApply')"
      :cancel-label="t('cancel')"
      :busy="chmodSaving"
      :confirm-disabled="!chmodModeValid"
      :warning="chmodError"
      @confirm="applyChmod"
      @cancel="chmodOpen = false"
    >
      <label class="wb-dialog-field">
        <span>{{ t("chmodModeLabel") }}</span>
        <input
          v-model="chmodMode"
          type="text"
          inputmode="numeric"
          maxlength="4"
          placeholder="0644"
          :aria-invalid="!chmodModeValid"
          @keydown.enter.prevent="applyChmod"
        />
      </label>
      <div class="wb-chmod-presets">
        <button v-for="preset in ['644', '755', '600', '700']" :key="preset" type="button" @click="chmodMode = preset">{{ preset }}</button>
      </div>
    </ConfirmDialog>

    <!-- S3 兼容协议桶级外链域名绑定（issue #113；仅公开空间，留空保存即清除）。 -->
    <ConfirmDialog
      :open="bucketDomainOpen"
      :title="t('bucketDomainTitle')"
      :body="t('bucketDomainBody', { bucket: bucketDomainBucket })"
      :confirm-label="t('bucketDomainSave')"
      :cancel-label="t('cancel')"
      :busy="bucketDomainSaving"
      :warning="bucketDomainError"
      @confirm="saveBucketDomain"
      @cancel="bucketDomainOpen = false"
    >
      <label class="wb-dialog-field">
        <span>{{ t("bucketDomainLabel") }}</span>
        <input
          v-model="bucketDomainValue"
          type="text"
          placeholder="cdn.example.com"
          :disabled="bucketDomainSaving"
          @keydown.enter.prevent="saveBucketDomain"
        />
      </label>
      <p class="wb-settings-help">{{ t("bucketDomainHint") }}</p>
    </ConfirmDialog>

    <!-- 文件详情面板（files/info #98 + metadata 编辑 #100）。 -->
    <DetailDialog
      :open="detailOpen"
      :entry="detailEntry"
      :detail="detailInfo"
      :t="t"
      :can-edit-metadata="canEditDetailMetadata"
      :save-state="detailSaveState"
      @close="detailOpen = false"
      @save="saveEntryMetadata"
    />

    <!-- 传输同名冲突三键弹窗（上传预检与下载落盘共用）：覆盖/自动重命名/取消。 -->
    <FileConflictDialog
      :open="fileConflictOpen"
      :title="t('conflictAskTitle')"
      :message="fileConflictMessage"
      :overwrite-label="t('conflictOverwrite')"
      :rename-label="t('conflictRename')"
      :cancel-label="t('cancel')"
      @choose="onFileConflictChoose"
      @cancel="onFileConflictCancel"
    />

    <!-- 审计中#15：清空传输历史二次确认（危险度低于删文件，无需 danger 态）。 -->
    <ConfirmDialog
      :open="transferHistoryConfirmOpen"
      :title="t('clearHistoryTitle')"
      :body="t('clearHistoryBody')"
      :confirm-label="t('clearHistory')"
      :cancel-label="t('cancel')"
      @confirm="transferHistoryConfirmOpen = false; clearTransferHistory()"
      @cancel="transferHistoryConfirmOpen = false"
    />

    <!-- 计划任务创建/编辑（scheduler dock 页签入口）。 -->
    <ScheduleDialog
      v-if="scheduleDialogOpen"
      :task="scheduleDialogTask"
      :connections="scheduleConnections"
      :locale="locale"
      :t="t"
      :busy="scheduleBusy"
      @close="scheduleDialogOpen = false"
      @confirm="onScheduleConfirm"
    />
    <!-- 计划任务删除二次确认（运行历史保留）。 -->
    <ConfirmDialog
      :open="Boolean(scheduleDeleteTarget)"
      :title="t('scheduleDeleteTitle')"
      :body="t('scheduleDeleteBody', { name: scheduleDeleteTarget?.name ?? '' })"
      :danger="true"
      :confirm-label="t('scheduleDelete')"
      :cancel-label="t('cancel')"
      @confirm="onScheduleDelete(scheduleDeleteTarget!)"
      @cancel="scheduleDeleteTarget = null"
    />

    <!-- 审计#7：脏草稿关闭确认——danger 态首焦点落「继续编辑」（安全项），
         Enter 不会一步丢稿。 -->
    <ConfirmDialog
      :open="previewDiscardOpen"
      :title="t('previewDiscardTitle')"
      :body="t('previewDiscardBody')"
      :danger="true"
      :confirm-label="t('discard')"
      :cancel-label="t('keepEditing')"
      @confirm="previewDiscardOpen = false; previewPath = null"
      @cancel="previewDiscardOpen = false"
    />

    <!-- 批量重命名抽屉（parity-tools）：多选右键 / 列表底部按钮入口；
         连接在打开时按发起栏固化（双栏下左栏可为本地连接）。 -->
    <BatchRenameDrawer
      v-if="batchRenameOpen"
      :entries="batchRenameEntries"
      :sibling-names="batchRenameSiblingNames"
      :connection-id="sideConnectionId(batchRenameSide) ?? connectionId"
      :t="t"
      @close="closeBatchRename"
      @update:applying="batchRenameApplying = $event"
      @applied="onBatchRenameApplied"
    />

    <!-- 快捷键速查（parity-tools）：`?` / 空白区右键入口，Esc 关闭。 -->
    <ShortcutsHelp v-if="shortcutsOpen" :t="t" @close="shortcutsOpen = false" />
  </main>
</template>
