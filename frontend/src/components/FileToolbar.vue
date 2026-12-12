<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from "vue";
import { Activity, CalendarClock, Check, CircleGauge, Columns2, Download, ExternalLink, FolderPlus, FolderUp, Gauge, HardDrive, LayoutGrid, LayoutList, ScrollText, Settings, Star, Trash2, Upload, Plug } from "@lucide/vue";
import { ICON_SIZE_MAX, ICON_SIZE_MIN, type ViewMode } from "../lib/prefs";

// 全局动作栏：路径/面包屑/过滤等栏内控件已下沉到各栏 wb-pane-header
// （双栏对称性修复），这里只承载跨栏的全局操作。
const props = defineProps<{
  canWrite: boolean;
  busy: boolean;
  hasSelection: boolean;
  dockOpen: boolean;
  dockTab: "transfers" | "audit" | "connection" | "stats" | "schedules";
  dualPane: boolean;
  /** 顶栏 identity（对标 ssh 工具栏左侧）：连接名/色条/只读徽章 + 状态 pill。 */
  connectionName: string;
  connectionColor?: string;
  readOnly: boolean;
  connState: "connecting" | "connected" | "disconnected";
  /** 挂载是桌面能力（web/docker 无本机可挂）：false 时整组入口隐藏。 */
  showMount: boolean;
  /** 挂载入口只对远端连接面可用（本地 __local__ 栏没有可挂载的远端）。 */
  canMount: boolean;
  /** 「在 DBX 中打开」能力探测（宿主 openFilesystem 存在）：false 时按钮整体
   * 隐藏——旧宿主零噪音，而不是摆一个点了没反应的死按钮。 */
  showOpenInHost: boolean;
  /** 交接目标取活动栏位置：本地 __local__ 栏无处可交接（禁用并说明原因）。 */
  canOpenInHost: boolean;
  /** 当前生效的传输限速（files/bwlimit；null/空 = 不限速）：非空时顶栏显示徽标。 */
  bwlimit?: string | null;
  /** 活动栏当前目录是否已收藏（rclone-ui parity 星标）：点亮时图标高亮。 */
  starred: boolean;
  /** issue #109：双栏共用的文件表视图与平铺图标尺寸。 */
  viewMode: ViewMode;
  iconSize: number;
  t: (key: string, values?: Record<string, string | number>) => string;
}>();

const emit = defineEmits<{
  (event: "new-folder"): void;
  /** files 为 null 表示走宿主 fileTransfer picker。 */
  (event: "upload", files: File[] | null): void;
  /** 文件夹上传（webkitdirectory 选择器，File 携带 webkitRelativePath）。 */
  (event: "upload-folder", files: File[]): void;
  (event: "download"): void;
  (event: "delete"): void;
  /** 审计#17：工具栏只保留一个 dock 开关。tab 省略即切换「当前页签」的
   * 开/关；带 tab 时语义不变（打开指定页签）——App 层兼容两种调用。 */
  (event: "toggle-dock", tab?: "transfers" | "audit" | "connection" | "stats" | "schedules"): void;
  (event: "toggle-dual-pane"): void;
  /** 本地挂载（对标 ssh 工具栏动作 icon）：挂载活动栏当前目录。 */
  (event: "mount"): void;
  /** 在 DBX 文件管理器中打开：交接活动栏当前目录（App 构造 rclone:// uri）。 */
  (event: "open-in-host"): void;
  /** 独立设置弹窗（对标 ssh 设置 icon）：设置不再挤在 dock 页签里。 */
  (event: "open-settings"): void;
  (event: "bwlimit-click"): void;
  /** 限速快捷菜单直接落值（"" = off）：App 复用设置页保存链路（含通知）。 */
  (event: "bwlimit-set", rate: string): void;
  /** 收藏切换（rclone-ui parity）：作用于活动栏当前目录，App 负责落 prefs。 */
  (event: "toggle-favorite"): void;
  /** 断连 pill 点击重连：App 走与错误横幅重试相同的 reopen + 重载链路。 */
  (event: "reconnect"): void;
  /** issue #109：视图切换与平铺图标尺寸（App 落 prefs 后回写 props）。
   *  set-icon-size = 拖动中预览；commit-icon-size = 松手，App 此时才持久化。 */
  (event: "set-view-mode", mode: ViewMode): void;
  (event: "set-icon-size", size: number): void;
  (event: "commit-icon-size", size: number): void;
}>();

function t(key: string, values?: Record<string, string | number>) {
  return props.t(key, values);
}

// 审计#17：4 个 per-dock 图标收敛为单个开关按钮——按钮即「当前 dock 页签」
// （图标与提示随 dockTab 走，is-active 表示 dock 已打开），开/关切换在
// 工具栏，页签切换只保留 dock 内 tablist 一处。settings 已拆为独立弹窗。
const DOCK_ICONS = {
  transfers: Gauge,
  audit: ScrollText,
  connection: Plug,
  stats: Activity,
  schedules: CalendarClock,
} as const;

const DOCK_TIP_KEYS: Record<keyof typeof DOCK_ICONS, string> = {
  transfers: "transfers",
  audit: "auditPanel",
  connection: "connectionPanel",
  stats: "statsPanel",
  schedules: "schedulesPanel",
};

const dockIcon = computed(() => DOCK_ICONS[props.dockTab]);
const dockTipKey = computed(() => DOCK_TIP_KEYS[props.dockTab]);

const fileInput = ref<HTMLInputElement>();

function pickFiles() {
  // 桥晚到时（waitForHostApi 尚未就绪）window.dbxPlugin 可能是 undefined：
  // 判空走本地文件选择器兜底，而不是 TypeError。
  if (window.dbxPlugin?.fileTransfer) {
    emit("upload", null);
    return;
  }
  fileInput.value?.click();
}

function onPicked(event: Event) {
  const input = event.target as HTMLInputElement;
  const files = Array.from(input.files ?? []);
  if (files.length) emit("upload", files);
  input.value = "";
}

// 文件夹上传（webkitdirectory）：File 自带 webkitRelativePath（含所选文件夹
// 名作首段），App 侧据此还原目录树。不区分宿主桥有无——文件夹选择直接走
// webview 原生对话框，web/docker 与桌面宿主同一路径。
const folderInput = ref<HTMLInputElement>();

function pickFolder() {
  folderInput.value?.click();
}

function onFolderPicked(event: Event) {
  const input = event.target as HTMLInputElement;
  const files = Array.from(input.files ?? []);
  if (files.length) emit("upload-folder", files);
  input.value = "";
}

/** 供 App 在宿主文件桥读盘失败时回退原生选择器（File API，不依赖宿主句柄）。 */
function openNativePicker() {
  fileInput.value?.click();
}

defineExpose({ openNativePicker });

// ---- 限速（rclone 令牌桶）快捷开关：常驻工具栏 icon + 下拉菜单 -------------
// 旧实现只在限速生效时显示徽标 pill（未设限速时入口不可见，用户找不到切换
// 的地方）；现在常驻 CircleGauge 按钮，菜单里可一键设预设/关闭/去设置自定义。
// 预设值为 rclone 可接受的「数字+单位」（M = MiB/s，与设置页单位语义一致）。
const BWLIMIT_PRESETS: ReadonlyArray<{ label: string; value: string }> = [
  { label: "1 MB/s", value: "1M" },
  { label: "5 MB/s", value: "5M" },
  { label: "10 MB/s", value: "10M" },
  { label: "50 MB/s", value: "50M" },
];

const bwlimitOpen = ref(false);
const bwlimitWrap = ref<HTMLElement>();

const bwlimitTip = computed(() =>
  props.bwlimit ? props.t("bwlimitBadgeTip", { rate: props.bwlimit }) : props.t("bwlimitLabel"),
);

function toggleBwlimitMenu() {
  bwlimitOpen.value = !bwlimitOpen.value;
  // 打开即把焦点移入首个菜单项（0.1.89 review）：此前焦点留在触发钮上，
  // 菜单容器的 Esc 处理永远收不到键盘事件，键盘用户没有关闭出口。
  if (bwlimitOpen.value) {
    void nextTick(() => {
      bwlimitWrap.value?.querySelector<HTMLButtonElement>("[role=menuitem]")?.focus();
    });
  }
}

function closeBwlimitMenu() {
  bwlimitOpen.value = false;
}

function applyBwlimit(rate: string) {
  closeBwlimitMenu();
  emit("bwlimit-set", rate);
}

function openBwlimitSettings() {
  closeBwlimitMenu();
  emit("bwlimit-click");
}

// ---- 视图选项（issue #109）：列表/平铺切换 + 平铺图标尺寸 --------------
// 工具栏已承载较多动作，收敛为单个图标按钮 + 下拉菜单；尺寸滑杆只在
// 平铺视图可用（列表行高固定，放大图标会破坏 28px 行的紧凑语义）。
const viewMenuOpen = ref(false);
const viewMenuWrap = ref<HTMLElement>();

function toggleViewMenu() {
  viewMenuOpen.value = !viewMenuOpen.value;
  if (viewMenuOpen.value) {
    void nextTick(() => {
      viewMenuWrap.value?.querySelector<HTMLButtonElement>("[role=menuitemradio]")?.focus();
    });
  }
}

function closeViewMenu() {
  viewMenuOpen.value = false;
}

function chooseViewMode(mode: ViewMode) {
  emit("set-view-mode", mode);
}

function readIconSize(event: Event): number | undefined {
  const value = Number((event.target as HTMLInputElement).value);
  return Number.isFinite(value) ? value : undefined;
}

// 拖动中（input）只预览，松手（change）才提交：一次拖拽几十个 input 事件，
// 不该逐个落盘。
function onIconSizeInput(event: Event) {
  const value = readIconSize(event);
  if (value !== undefined) emit("set-icon-size", value);
}

function onIconSizeChange(event: Event) {
  const value = readIconSize(event);
  if (value !== undefined) emit("commit-icon-size", value);
}

// 点击菜单外关闭（捕获阶段，避免菜单项 click 前菜单已被卸载）。
function onDocumentPointerdown(event: PointerEvent) {
  if (bwlimitOpen.value && bwlimitWrap.value && !bwlimitWrap.value.contains(event.target as Node)) {
    closeBwlimitMenu();
  }
  if (viewMenuOpen.value && viewMenuWrap.value && !viewMenuWrap.value.contains(event.target as Node)) {
    closeViewMenu();
  }
}

onMounted(() => document.addEventListener("pointerdown", onDocumentPointerdown, true));
onBeforeUnmount(() => document.removeEventListener("pointerdown", onDocumentPointerdown, true));

/** 统计 icon 与单 dock 开关在 stats 页签打开时同图标：此时隐藏独立入口，
 * 避免相邻两个 Activity 按钮造成困惑（dock 开关本身已高亮表示当前页签）。 */
const statsDockOpen = computed(() => props.dockOpen && props.dockTab === "stats");
</script>

<template>
  <header class="wb-toolbar" @contextmenu.prevent>
    <div class="wb-identity">
      <span v-if="connectionColor" class="wb-connection-color" :style="{ background: connectionColor }" />
      <strong :title="connectionName">{{ connectionName }}</strong>
      <span v-if="readOnly" class="wb-readonly-badge">{{ t("readOnly") }}</span>
      <!-- 断连态 pill 可点：网络恢复后给用户一个显式重连入口（此前唯一
           主动重连路径藏在错误横幅的 ↻ 里，pill 只能被动等待下一次失败）。 -->
      <button
        v-if="connState === 'disconnected'"
        type="button"
        class="wb-session-pill session-disconnected wb-session-reconnect"
        v-tip="t('sessionReconnectTip')"
        @click="emit('reconnect')"
      ><span class="wb-session-dot" aria-hidden="true" />{{ t("sessionStatus.disconnected") }}</button>
      <span v-else class="wb-session-pill" :class="`session-${connState}`"><span class="wb-session-dot" aria-hidden="true" />{{ t(`sessionStatus.${connState}`) }}</span>
    </div>
    <div class="wb-toolbar-actions">
      <!-- 审计中#13：文字按钮统一 v-tip（宿主 webview 不渲染原生 title）。 -->
      <button class="wb-toolbar-button" v-tip="t('newFolder')" :disabled="!canWrite || busy" @click="emit('new-folder')"><FolderPlus /> {{ t("newFolder") }}</button>
      <button class="wb-toolbar-button" v-tip="t('uploadPasteHint')" :disabled="!canWrite || busy" @click="pickFiles"><Upload /> {{ t("upload") }}</button>
      <input ref="fileInput" type="file" multiple class="hidden" @change="onPicked" />
      <button class="wb-toolbar-button" v-tip="t('uploadFolderHint')" :disabled="!canWrite || busy" @click="pickFolder"><FolderUp /> {{ t("uploadFolder") }}</button>
      <input ref="folderInput" type="file" webkitdirectory multiple class="hidden" @change="onFolderPicked" />
      <button class="wb-toolbar-button" v-tip="t('download')" :disabled="!hasSelection || busy" @click="emit('download')"><Download /> {{ t("download") }}</button>
      <button class="wb-toolbar-button" v-tip="t('deleteSelected')" :disabled="!hasSelection || !canWrite || busy" @click="emit('delete')"><Trash2 /> {{ t("deleteSelected") }}</button>
      <span class="wb-toolbar-separator" aria-hidden="true" />
      <!-- issue #109：视图选项（列表/平铺 + 平铺图标尺寸）；单按钮下拉收敛空间。 -->
      <span ref="viewMenuWrap" class="wb-view-wrap" @keydown.esc.stop="closeViewMenu">
        <button
          class="wb-icon-button wb-icon-neutral wb-view-toggle"
          v-tip="t('viewOptions')"
          :aria-expanded="viewMenuOpen"
          aria-haspopup="menu"
          @click="toggleViewMenu"
        ><LayoutGrid v-if="viewMode === 'grid'" /><LayoutList v-else /></button>
        <div v-if="viewMenuOpen" class="wb-view-menu" role="menu">
          <div class="wb-view-menu-title">{{ t("viewOptions") }}</div>
          <button role="menuitemradio" data-test="view-mode-list" :aria-checked="viewMode === 'list'" @click="chooseViewMode('list')">
            <Check v-if="viewMode === 'list'" aria-hidden="true" />
            <span v-else class="wb-col-menu-gap" aria-hidden="true" />
            {{ t("viewList") }}
          </button>
          <button role="menuitemradio" data-test="view-mode-grid" :aria-checked="viewMode === 'grid'" @click="chooseViewMode('grid')">
            <Check v-if="viewMode === 'grid'" aria-hidden="true" />
            <span v-else class="wb-col-menu-gap" aria-hidden="true" />
            {{ t("viewGrid") }}
          </button>
          <label class="wb-view-size">
            <span>{{ t("iconSize") }}</span>
            <input
              class="wb-view-size-input"
              type="range"
              :min="ICON_SIZE_MIN"
              :max="ICON_SIZE_MAX"
              :value="iconSize"
              :disabled="viewMode !== 'grid'"
              :aria-label="t('iconSize')"
              @input="onIconSizeInput"
              @change="onIconSizeChange"
            />
          </label>
        </div>
      </span>
      <button class="wb-icon-button wb-icon-neutral" v-tip="t('dualPane')" :class="{ 'is-active': dualPane }" @click="emit('toggle-dual-pane')"><Columns2 /></button>
      <!-- 收藏星标（rclone-ui parity）：收藏/取消收藏活动栏当前目录；is-active=已收藏。 -->
      <button
        class="wb-icon-button wb-icon-neutral wb-fav-toggle"
        v-tip="t(starred ? 'favRemove' : 'favAdd')"
        :class="{ 'is-active': starred }"
        :aria-pressed="starred"
        @click="emit('toggle-favorite')"
      ><Star /></button>
      <!-- 限速（rclone 令牌桶）常驻开关：is-active=限速中，按钮随限速值内联显示
           当前速率；点击弹快捷菜单（预设/关闭/自定义），替代旧「仅生效时可见」的徽标。 -->
      <!-- Esc 绑在 wrap（覆盖触发钮+菜单）兜底：焦点移入失败时键盘仍有出口。 -->
      <span ref="bwlimitWrap" class="wb-bwlimit-wrap" @keydown.esc.stop="closeBwlimitMenu">
        <button
          class="wb-icon-button wb-bwlimit-toggle"
          v-tip="bwlimitTip"
          :class="{ 'is-active': Boolean(bwlimit) }"
          :aria-expanded="bwlimitOpen"
          aria-haspopup="menu"
          @click="toggleBwlimitMenu"
        ><CircleGauge /><span v-if="bwlimit" class="wb-bwlimit-rate">{{ bwlimit }}</span></button>
        <div v-if="bwlimitOpen" class="wb-bwlimit-menu" role="menu">
          <div class="wb-bwlimit-menu-title">{{ t("bwlimitLabel") }}</div>
          <div class="wb-bwlimit-menu-current">{{ bwlimit ?? t("bwlimitUnlimited") }}</div>
          <button v-for="preset in BWLIMIT_PRESETS" :key="preset.value" role="menuitem" type="button" :class="{ 'is-current': bwlimit === preset.value }" @click="applyBwlimit(preset.value)">{{ preset.label }}</button>
          <button role="menuitem" type="button" :class="{ 'is-current': !bwlimit }" @click="applyBwlimit('')">{{ t("bwlimitUnlimited") }}</button>
          <button role="menuitem" type="button" @click="openBwlimitSettings">{{ t("bwlimitCustom") }}</button>
        </div>
      </span>
      <!-- 统计页签（对标 rclone-dashboard overview：吞吐曲线 + 任务/空间汇总）：
           stats 页签已打开时由上方 dock 开关承载，独立入口隐藏。 -->
      <button v-if="!statsDockOpen" class="wb-icon-button wb-icon-neutral wb-stats-toggle" v-tip="t('statsPanel')" :class="{ 'is-active': statsDockOpen }" :aria-pressed="statsDockOpen" @click="emit('toggle-dock', 'stats')"><Activity /></button>
      <!-- 审计#17：单一 dock 开关（高亮=已打开；图标/提示=当前页签）。 -->
      <button class="wb-icon-button wb-icon-neutral" v-tip="t(dockTipKey)" :class="{ 'is-active': dockOpen }" :aria-pressed="dockOpen" @click="emit('toggle-dock')"><component :is="dockIcon" /></button>
      <!-- 功能 icon（对标 ssh 工具栏）：挂载活动栏目录 + 打开独立设置弹窗。 -->
      <button v-if="showMount" class="wb-icon-button wb-icon-emerald" v-tip="t('mountToLocal')" :disabled="!canMount" @click="emit('mount')"><HardDrive /></button>
      <!-- 在 DBX 文件管理器中打开（filesystem-provider 交接）：tooltip 随可用性
           切换——本地窗格禁用并把原因说在 tooltip 里，而不是点了报错。 -->
      <button
        v-if="showOpenInHost"
        class="wb-icon-button wb-icon-neutral wb-open-in-host-toggle"
        v-tip="t(canOpenInHost ? 'openInHostFileManager' : 'openInHostFileManagerLocalOnly')"
        :disabled="!canOpenInHost"
        @click="emit('open-in-host')"
      ><ExternalLink /></button>
      <button class="wb-icon-button wb-icon-neutral" v-tip="t('settings')" @click="emit('open-settings')"><Settings /></button>
    </div>
  </header>
</template>
