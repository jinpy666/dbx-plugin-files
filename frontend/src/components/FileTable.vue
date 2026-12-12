<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { Check, Database, Folder, FolderOpen, FolderPlus, SearchX } from "@lucide/vue";
import { entryKey, formatBytes, formatTime, type FileEntry } from "../lib/api";
import { fileIcon, fileIconClass } from "../lib/fileIcons";
import { listNav, scrollRowIntoView, selectionRange, type ListNavState } from "../lib/listNav";
import {
  clampColumnWidth,
  COLUMN_MIN_WIDTH,
  DEFAULT_COLUMN_PREFS,
  loadUiPrefs,
  onColumnPrefsChange,
  updateColumnPrefs,
  type ColumnPrefs,
  type ViewMode,
} from "../lib/prefs";

const props = defineProps<{
  entries: FileEntry[];
  selection: string[];
  activePath: string;
  sort: { column: "name" | "size" | "modified"; direction: "asc" | "desc" };
  loading?: boolean;
  failed?: boolean;
  canWrite?: boolean;
  /** 双栏拖拽标识：写入 dataTransfer，接收端据此判断来源与目标。 */
  paneId?: string;
  /** R3-P2-6：当前处于文件名过滤态——空列表时区分「无匹配」与「空目录」。 */
  filtered?: boolean;
  /** issue #49：目录超封顶被截断——footer 条目数显示 N+ 提示并非完整清单。 */
  truncated?: boolean;
  /** 流式列表中：entries 随 chunk 到达逐帧换引用，重置滚动会把用户弹回
   *  顶部（大目录数秒内无法下滚）——streaming 期间跳过 entries watch。 */
  streaming?: boolean;
  /** issue #81：当前连接为桶命名空间形态（根目录=桶列表）——空态时解释
   *  「桶列表为空」最常见的原因（S3 兼容网关按 endpoint 区域返回桶）。 */
  bucketRoot?: boolean;
  /** issue #109：视图模式（列表/大图标平铺）与平铺图标尺寸。 */
  viewMode?: ViewMode;
  iconSize?: number;
  t: (key: string, values?: Record<string, string | number>) => string;
}>();

const emit = defineEmits<{
  (event: "update:selection", value: string[]): void;
  (event: "update:activePath", value: string): void;
  (event: "open", entry: FileEntry): void;
  (event: "delete"): void;
  (event: "rename", entry: FileEntry): void;
  (event: "retry"): void;
  (event: "contextmenu", payload: { entry: FileEntry; x: number; y: number }): void;
  /** 空白区右键（表头/列表空余处）：弹插件菜单（新建/刷新），拦截浏览器默认菜单。 */
  (event: "blank-context", payload: { x: number; y: number }): void;
  (event: "sort", column: "name" | "size" | "modified"): void;
  /** A-FILES ①：行拖拽开始，携带拖拽集（已选中项或单行）。 */
  (event: "drag-entries", payload: { paneId: string; entries: FileEntry[] }): void;
  /** parity-tools：多选时的批量重命名入口（底部按钮，键盘可达）。 */
  (event: "batch-rename"): void;
  /** 空目录引导（UX）：空态卡片内直达「新建文件夹」，App 按栏发起。 */
  (event: "new-folder"): void;
}>();

// 虚拟滚动：固定行高 + 视口窗口切片，万级条目列表也只渲染可见行。
const ROW_HEIGHT = 28;
const OVERSCAN = 8;
const SKELETON_ROWS = 12;
const scrollTop = ref(0);
const viewport = ref<HTMLElement>();
// 视口高度必须是响应式状态：clientHeight 是普通 DOM 属性，窗口变化不会让
// visibleCount 自行失效；ResizeObserver 回调里同步写这里驱动重算。
const viewportH = ref(0);
// 平铺视图按容器宽度算列数：宽度同样是响应式状态（ResizeObserver 同步写）。
const viewportW = ref(0);
let resizeObserver: ResizeObserver | undefined;

// viewport 可能随条件渲染晚于 onMounted 出现：模板 ref 变化时重新挂观察器。
watch(viewport, (el, previous) => {
  if (previous) resizeObserver?.unobserve(previous);
  if (el) {
    resizeObserver?.observe(el);
    viewportH.value = el.clientHeight;
    viewportW.value = el.clientWidth;
  }
});

function onScroll() {
  if (viewport.value) scrollTop.value = viewport.value.scrollTop;
}

// ---- 平铺视图几何（issue #109）--------------------------------------------
// tile 高度 = 图标 + TILE_CHROME_HEIGHT；宽度按图标尺寸增长但保底 72px，
// 保证双栏窄视口下仍能放下文件名。列数随容器宽度变化，虚拟化仍按行切片。
const isGrid = computed(() => props.viewMode === "grid");
const tileWidth = computed(() => Math.max(72, (props.iconSize ?? 56) + 48));
// tile 除图标外的固定占位，必须与 style.css 保持一致（改任一侧都要同步另一侧）：
// .wb-file-tile 内边距 8×2 + 间距 4×2（图标/文件名/大小三行两道间距）
// + .wb-tile-name 两行 15×2 + .wb-tile-meta 一行 14。偏小时 flex 会压扁文件名
// 和大小行（两行文件名的第二行被切掉一半），偏大则行间多出留白。
const TILE_CHROME_HEIGHT = 8 * 2 + 4 * 2 + 15 * 2 + 14;
const tileHeight = computed(() => (props.iconSize ?? 56) + TILE_CHROME_HEIGHT);
const gridColumns = computed(() => Math.max(1, Math.floor(Math.max(0, (viewportW.value || 480) - 20) / tileWidth.value)));
const gridRowCount = computed(() => Math.ceil(props.entries.length / gridColumns.value));
const totalHeight = computed(() =>
  isGrid.value
    ? Math.max(gridRowCount.value, props.loading ? 2 : 0) * tileHeight.value
    : Math.max(props.entries.length, props.loading ? SKELETON_ROWS : 0) * ROW_HEIGHT,
);
const firstIndex = computed(() => Math.max(0, Math.floor(scrollTop.value / ROW_HEIGHT) - OVERSCAN));
const visibleCount = computed(() => Math.ceil((viewportH.value || 480) / ROW_HEIGHT) + OVERSCAN * 2);
const visibleEntries = computed(() => props.entries.slice(firstIndex.value, firstIndex.value + visibleCount.value));

const GRID_OVERSCAN_ROWS = 2;
const firstGridRow = computed(() => Math.max(0, Math.floor(scrollTop.value / tileHeight.value) - 1));
const visibleGridRows = computed(() => Math.ceil((viewportH.value || 480) / tileHeight.value) + GRID_OVERSCAN_ROWS * 2);
const visibleGridStart = computed(() => firstGridRow.value * gridColumns.value);
const visibleGridEntries = computed(() =>
  props.entries.slice(visibleGridStart.value, visibleGridStart.value + visibleGridRows.value * gridColumns.value),
);

/** 平铺 tile 的绝对定位：row/col 由全局下标换算，虚拟化窗口外不渲染。 */
function tileStyle(index: number) {
  const row = Math.floor(index / gridColumns.value);
  const col = index % gridColumns.value;
  return {
    top: `${row * tileHeight.value}px`,
    left: `${col * tileWidth.value}px`,
    width: `${tileWidth.value}px`,
    height: `${tileHeight.value}px`,
  };
}

/** 平铺视图下标 → 滚动位置（按行滚动，避免只露出 tile 底部）。 */
function scrollGridIndexIntoView(index: number) {
  if (!viewport.value) return;
  const row = Math.floor(index / gridColumns.value);
  viewport.value.scrollTop = scrollRowIntoView(viewport.value, row, tileHeight.value);
}

watch(
  () => props.entries,
  () => {
    if (props.streaming) return;
    scrollTop.value = 0;
    nav.value = { index: -1, anchor: -1 };
    if (viewport.value) viewport.value.scrollTop = 0;
  },
);

// 视图切换回到顶部：列表/平铺的滚动单位不同，沿用旧 scrollTop 会落在
// 完全不相干的位置（用户切换后找不到原有条目）。
watch(
  () => props.viewMode,
  () => {
    scrollTop.value = 0;
    nav.value = { index: -1, anchor: -1 };
    if (viewport.value) viewport.value.scrollTop = 0;
  },
);

// 图标尺寸变化（拖滑杆）不回顶、不清键盘光标：行高变了，把首个可见行钉回
// 原位。拖动的每个 input 事件都会走到这里，列表若被打回顶部，大目录里根本
// 看不到正在调整的条目。
watch(
  () => props.iconSize,
  async (size, previous) => {
    if (!isGrid.value || !viewport.value) return;
    const firstRow = Math.floor(scrollTop.value / ((previous ?? 56) + TILE_CHROME_HEIGHT));
    // 等 spacer 按新行高渲染完再复位：提前写会被旧的滚动上限钳掉。
    await nextTick();
    scrollTop.value = viewport.value.scrollTop = firstRow * ((size ?? 56) + TILE_CHROME_HEIGHT);
  },
);

// 刷新从顶部显示骨架；停留在大目录底部时不留下看不到反馈的空白区。
watch(() => props.loading, (loading) => {
  if (!loading) return;
  scrollTop.value = 0;
  if (viewport.value) viewport.value.scrollTop = 0;
});

// 键盘导航（对标 tiny-rdm/FileZilla）：↑↓/Home/End 移动，Shift 连续扩选，
// Enter 打开、Space 切换勾选、Cmd/Ctrl+A 全选；焦点在列表上即生效。
const nav = ref<ListNavState>({ index: -1, anchor: -1 });

function activeIndex() {
  // issue #82：activePath 是裸 path（导航语义），键盘导航定位保持按 path 匹配；
  // 同名文件+目录双实体下首行命中即可（Enter/Space 走 entries[index] 对象）。
  return props.entries.findIndex((entry) => entry.path === props.activePath);
}

function onListKeydown(event: KeyboardEvent) {
  // 仅列表自身取焦时接管，保留复选框/输入控件的原生键盘行为。
  if (event.defaultPrevented || event.isComposing || event.target !== event.currentTarget || props.loading || props.failed || !props.entries.length) return;
  if (!event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey && (event.key === "Delete" || event.key === "F2")) {
    if (!props.canWrite || event.repeat || !props.selection.length) return;
    if (event.key === "Delete") {
      event.preventDefault();
      event.stopPropagation();
      emit("delete");
    } else if (props.selection.length === 1) {
      const entry = props.entries.find((candidate) => entryKey(candidate) === props.selection[0]);
      if (!entry) return;
      event.preventDefault();
      event.stopPropagation();
      emit("rename", entry);
    }
    return;
  }
  if ((event.metaKey || event.ctrlKey) && (event.key === "a" || event.key === "A")) {
    event.preventDefault();
    nav.value = { index: props.entries.length - 1, anchor: 0 };
    emit("update:selection", props.entries.map((entry) => entryKey(entry)));
    return;
  }
  // Shift+F10：键盘呼出列显隐菜单——表头右键没有键盘落点（非可聚焦元
  // 素），列表聚焦时此处是它的键盘等价入口（0.1.89 review）。
  if (event.shiftKey && event.key === "F10") {
    event.preventDefault();
    event.stopPropagation();
    const rect = viewport.value?.getBoundingClientRect();
    openColumnMenuAt(rect ? rect.right - 210 : 200, rect ? rect.top + 40 : 80);
    return;
  }
  // 平铺视图：←→ 线性移动、↑↓ 按列数跳行（网格语义）；Home/End 仍到首尾。
  // Shift 扩选复用线性下标区间，跨行拖动与列表的连续选择语义一致。
  if (isGrid.value) {
    const columns = gridColumns.value;
    const deltas: Record<string, number> = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -columns, ArrowDown: columns };
    const delta = deltas[event.key];
    let next: number | null = null;
    if (delta !== undefined) {
      const current = activeIndex() >= 0 ? activeIndex() : nav.value.index;
      next = current < 0 ? 0 : Math.max(0, Math.min(props.entries.length - 1, current + delta));
    } else if (event.key === "Home") {
      next = 0;
    } else if (event.key === "End") {
      next = props.entries.length - 1;
    }
    if (next !== null) {
      event.preventDefault();
      const anchor = event.shiftKey ? (nav.value.anchor >= 0 ? nav.value.anchor : next) : next;
      nav.value = { index: next, anchor };
      const [start, end] = event.shiftKey ? [Math.min(anchor, next), Math.max(anchor, next)] : [next, next];
      emit("update:selection", props.entries.slice(start, end + 1).map((entry) => entryKey(entry)));
      emit("update:activePath", props.entries[next].path);
      scrollGridIndexIntoView(next);
      return;
    }
  }
  const navKeys: Record<string, "up" | "down" | "home" | "end"> = { ArrowUp: "up", ArrowDown: "down", Home: "home", End: "end" };
  const direction = navKeys[event.key];
  if (direction) {
    event.preventDefault();
    const next = listNav({ index: activeIndex(), anchor: nav.value.anchor }, direction, props.entries.length, event.shiftKey);
    nav.value = next;
    const [start, end] = selectionRange(next);
    emit("update:selection", props.entries.slice(start, end + 1).map((entry) => entryKey(entry)));
    emit("update:activePath", props.entries[next.index].path);
    if (viewport.value) viewport.value.scrollTop = scrollRowIntoView(viewport.value, next.index, ROW_HEIGHT);
    return;
  }
  if (event.key === "Enter" || event.key === " ") {
    // Space/Enter 首按偶发无效的根因（第 2 轮扫描定位）：activePath 由父组件
    // 经 props 回写，方向键按下后的同一渲染 tick 内 props 仍是旧值 →
    // activeIndex() 为 -1，首按 Space 被丢弃（第二次才“勾选”）。改用本组件
    // 同步维护的 nav.index 作权威判定；preventDefault 提前到 index 判定前，
    // 避免 Space 在列表滚动容器上触发默认滚动。
    event.preventDefault();
    let index = activeIndex();
    if (index < 0) index = nav.value.index;
    if (index < 0 || index >= props.entries.length) return;
    const entry = props.entries[index];
    if (event.key === "Enter") emit("open", entry);
    else toggleSelection(entry, { meta: true });
  }
}

const selectedSet = computed(() => new Set(props.selection));

// #91 表头全选：复选框三态（全选/部分选中 indeterminate/全不选），语义与
// Cmd/Ctrl+A 一致——只作用于当前列表已加载条目（虚拟滚动下不做远端全量）。
const allVisibleSelected = computed(() => props.entries.length > 0 && props.entries.every((entry) => selectedSet.value.has(entryKey(entry))));
const someVisibleSelected = computed(() => !allVisibleSelected.value && props.entries.some((entry) => selectedSet.value.has(entryKey(entry))));
function onHeaderSelectAll(event: Event) {
  const checked = (event.target as HTMLInputElement).checked;
  emit("update:selection", checked ? props.entries.map((entry) => entryKey(entry)) : []);
}

function rowStyle(index: number) {
  return { top: `${index * ROW_HEIGHT}px` };
}

function toggleSelection(entry: FileEntry, modifiers: { meta?: boolean; ctrl?: boolean; shift?: boolean }) {
  const current = [...props.selection];
  if (modifiers.meta || modifiers.ctrl) {
    // issue #82：以 kind+path 复合 key 标识条目——同名文件+目录双实体各自独立勾选。
    const key = entryKey(entry);
    const index = current.indexOf(key);
    if (index >= 0) current.splice(index, 1);
    else current.push(key);
    emit("update:selection", current);
    return;
  }
  if (modifiers.shift && current.length && props.entries.length) {
    const anchorPath = current[current.length - 1];
    const anchorIndex = props.entries.findIndex((candidate) => entryKey(candidate) === anchorPath);
    const targetIndex = props.entries.indexOf(entry);
    if (anchorIndex >= 0 && targetIndex >= 0) {
      const [start, end] = anchorIndex < targetIndex ? [anchorIndex, targetIndex] : [targetIndex, anchorIndex];
      emit("update:selection", props.entries.slice(start, end + 1).map((candidate) => entryKey(candidate)));
      return;
    }
  }
  emit("update:selection", [entryKey(entry)]);
  emit("update:activePath", entry.path);
  // 鼠标单击重置键盘扩选锚点，保证随后 Shift+方向键从该行起算。
  const index = props.entries.indexOf(entry);
  nav.value = { index, anchor: index };
}

function onClickRow(entry: FileEntry, event: MouseEvent) {
  // Ctrl 与 Cmd 等价转发（Windows 无 Cmd 键，issue #91）。
  toggleSelection(entry, { meta: event.metaKey, ctrl: event.ctrlKey, shift: event.shiftKey });
}

// #91 候选增强：空白区鼠标框选（marquee）——对标 FileZilla/Finder。只在视口
// 空白（spacer/视口自身）起步，行上按下不触发（行有自己的点击/拖拽语义）；
// 按行索引换算覆盖范围（虚拟滚动下仍按全量 entries 的绝对下标）；选中统一
// emit kind+path 复合 key。Ctrl/Cmd 拖拽并入既有选中；位移小于阈值按
// 「空白处单击」处理=清空选中。
const MARQUEE_THRESHOLD = 4;
interface MarqueeState {
  startX: number;
  startY: number;
  active: boolean;
  rect: { x: number; y: number; w: number; h: number } | null;
}
const marquee = ref<MarqueeState | null>(null);

/** clientY → 覆盖到的行下标（越界钳到首/末行）。 */
function marqueeRowIndex(clientY: number): number {
  const top = viewport.value?.getBoundingClientRect().top ?? 0;
  const contentY = clientY - top + (viewport.value?.scrollTop ?? 0);
  return Math.max(0, Math.min(props.entries.length - 1, Math.floor(contentY / ROW_HEIGHT)));
}

function onMarqueeStart(event: PointerEvent) {
  if (event.button !== 0 || props.loading || props.failed || !props.entries.length) return;
  if ((event.target as HTMLElement | null)?.closest(".wb-file-row, .wb-file-tile, input, button, a")) return;
  marquee.value = { startX: event.clientX, startY: event.clientY, active: false, rect: null };
  try {
    viewport.value?.setPointerCapture?.(event.pointerId);
  } catch {
    // 无指针捕获能力的宿主降级为元素内跟踪。
  }
  document.body.classList.add("wb-marquee-active");
}

function onMarqueeMove(event: PointerEvent) {
  const state = marquee.value;
  if (!state || !viewport.value) return;
  const dx = event.clientX - state.startX;
  const dy = event.clientY - state.startY;
  if (!state.active) {
    if (Math.max(Math.abs(dx), Math.abs(dy)) < MARQUEE_THRESHOLD) return;
    state.active = true;
  }
  event.preventDefault();
  const bounds = viewport.value.getBoundingClientRect();
  state.rect = {
    x: Math.min(state.startX, event.clientX) - bounds.left,
    y: Math.min(state.startY, event.clientY) - bounds.top + viewport.value.scrollTop,
    w: Math.abs(dx),
    h: Math.abs(dy),
  };
  applyMarqueeSelection(state.startX, state.startY, event.clientX, event.clientY, event.metaKey || event.ctrlKey);
}

/** clientX/Y → 平铺视图的 (row, col, 全局下标)；越界钳到网格内。 */
function marqueeGridIndex(clientX: number, clientY: number): number {
  const bounds = viewport.value?.getBoundingClientRect();
  const contentX = clientX - (bounds?.left ?? 0);
  const contentY = clientY - (bounds?.top ?? 0) + (viewport.value?.scrollTop ?? 0);
  const columns = gridColumns.value;
  const rows = Math.max(1, gridRowCount.value);
  const col = Math.max(0, Math.min(columns - 1, Math.floor(contentX / tileWidth.value)));
  const row = Math.max(0, Math.min(rows - 1, Math.floor(contentY / tileHeight.value)));
  return Math.min(props.entries.length - 1, row * columns + col);
}

function applyMarqueeSelection(startClientX: number, startClientY: number, endClientX: number, endClientY: number, additive: boolean) {
  let range: string[];
  if (isGrid.value) {
    // 平铺视图按矩形覆盖：起止 cell 的 row/col 区间内所有真实条目。
    const bounds = viewport.value?.getBoundingClientRect();
    const columns = gridColumns.value;
    const startY = startClientY - (bounds?.top ?? 0) + (viewport.value?.scrollTop ?? 0);
    const endY = endClientY - (bounds?.top ?? 0) + (viewport.value?.scrollTop ?? 0);
    const startX = startClientX - (bounds?.left ?? 0);
    const endX = endClientX - (bounds?.left ?? 0);
    const rowA = Math.floor(startY / tileHeight.value);
    const rowB = Math.floor(endY / tileHeight.value);
    const colA = Math.floor(startX / tileWidth.value);
    const colB = Math.floor(endX / tileWidth.value);
    const [rowFrom, rowTo] = rowA <= rowB ? [rowA, rowB] : [rowB, rowA];
    const [colFrom, colTo] = colA <= colB ? [colA, colB] : [colB, colA];
    const picked: number[] = [];
    for (let row = Math.max(0, rowFrom); row <= rowTo; row += 1) {
      for (let col = Math.max(0, colFrom); col <= Math.min(columns - 1, colTo); col += 1) {
        const index = row * columns + col;
        if (index < props.entries.length) picked.push(index);
      }
    }
    range = picked.map((index) => entryKey(props.entries[index]));
    if (!additive) {
      emit("update:selection", range);
      const last = picked.at(-1);
      if (last !== undefined) emit("update:activePath", props.entries[last].path);
      return;
    }
  } else {
    const first = marqueeRowIndex(startClientY);
    const last = marqueeRowIndex(endClientY);
    const [from, to] = first <= last ? [first, last] : [last, first];
    range = props.entries.slice(from, to + 1).map((candidate) => entryKey(candidate));
    if (!additive) {
      emit("update:selection", range);
      emit("update:activePath", props.entries[to].path);
      return;
    }
  }
  // Ctrl/Cmd：范围并入既有选中（既有部分不因重叠被移除）。
  const kept = props.selection.filter((key) => !range.includes(key));
  emit("update:selection", [...kept, ...range]);
}

function endMarquee(event: PointerEvent, apply: boolean) {
  const state = marquee.value;
  if (!state) return;
  marquee.value = null;
  document.body.classList.remove("wb-marquee-active");
  try {
    viewport.value?.releasePointerCapture?.(event.pointerId);
  } catch {
    // 与 setPointerCapture 同源的降级。
  }
  if (!apply || !state.active) {
    // 未成框：空白处单击=清空选中（对标 FileZilla）。
    if (apply && props.selection.length) emit("update:selection", []);
    return;
  }
  // 键盘扩选锚点跟随释放行/tile，保证随后 Shift+方向键从该处起算。
  const index = isGrid.value ? marqueeGridIndex(event.clientX, event.clientY) : marqueeRowIndex(event.clientY);
  nav.value = { index, anchor: index };
}

function onMarqueeEnd(event: PointerEvent) {
  endMarquee(event, true);
}

function onMarqueeCancel(event: PointerEvent) {
  endMarquee(event, false);
}

function onContextRow(entry: FileEntry, event: MouseEvent) {
  if (!selectedSet.value.has(entryKey(entry))) {
    emit("update:selection", [entryKey(entry)]);
  }
  emit("update:activePath", entry.path);
  emit("contextmenu", { entry, x: event.clientX, y: event.clientY });
}

function onDragStart(entry: FileEntry, event: DragEvent) {
  const dragged = selectedSet.value.has(entryKey(entry))
    ? props.entries.filter((candidate) => selectedSet.value.has(entryKey(candidate)))
    : [entry];
  event.dataTransfer?.setData(
    "application/x-dbx-files",
    // issue #82：payload 存条目身份 key（kind+path），接收端 pickSideEntries
    // 同口径解析——同名文件+目录共存时拖拽只命中用户选中的那个实体。
    JSON.stringify({ paneId: props.paneId ?? "", paths: dragged.map((item) => entryKey(item)) }),
  );
  if (event.dataTransfer) event.dataTransfer.effectAllowed = "copyMove";
  emit("drag-entries", { paneId: props.paneId ?? "", entries: dragged });
}

// —— 列自定义（对标 WinSCP/Finder）：表头拖宽 + 列显隐菜单，全局偏好持久化 ——
// 双栏是同一组件的两个实例：任一侧变更经 onColumnPrefsChange 广播即时同步，
// 落盘走 updateColumnPrefs 的读-改-写（不覆盖并发其他键）。
type ColumnKey = "name" | "size" | "modified";

/** 列 key → ColumnPrefs 宽度字段（显式赋值，避免联合键的展开类型歧义）。 */
function withColumnWidth(current: ColumnPrefs, key: ColumnKey, width: number): ColumnPrefs {
  const next = { ...current };
  if (key === "name") next.nameWidth = width;
  else if (key === "size") next.sizeWidth = width;
  else next.modifiedWidth = width;
  return next;
}

/** 列显隐菜单条目；名称列是内容锚点，永远保留（对标 WinSCP 至少一列）。 */
const COLUMN_DEFS: { key: ColumnKey; labelKey: string; locked?: boolean }[] = [
  { key: "name", labelKey: "colName", locked: true },
  { key: "size", labelKey: "colSize" },
  { key: "modified", labelKey: "colModified" },
];

const columns = ref<ColumnPrefs>(loadUiPrefs().columns ?? { ...DEFAULT_COLUMN_PREFS });
const columnMenu = ref<{ x: number; y: number } | null>(null);
const columnMenuEl = ref<HTMLElement>();
const resizingCol = ref<ColumnKey>();

const columnWidths = computed<Record<ColumnKey, number>>(() => ({
  name: columns.value.nameWidth,
  size: columns.value.sizeWidth,
  modified: columns.value.modifiedWidth,
}));

function isColumnHidden(key: ColumnKey) {
  return columns.value.hidden.includes(key);
}

/** 表头/行单元格共用同一套宽度：显式宽 + 允许窄视口收缩，下限对齐列最小宽。
 *  名称列是内容锚点，flex-grow 吸收宽面板剩余空间（对标 WinSCP/Finder：名称
 *  撑满、大小/时间固定宽靠右），避免宽屏下表格右侧大片空白；窄视口仍按
 *  basis 收缩到最小宽，双栏行为不变。 */
function cellStyle(key: ColumnKey) {
  return {
    width: `${columnWidths.value[key]}px`,
    flex: key === "name" ? `1 1 ${columnWidths.value[key]}px` : "0 1 auto",
    minWidth: `${COLUMN_MIN_WIDTH[key]}px`,
  };
}

let unsubscribeColumns: (() => void) | undefined;

function onDocumentPointerDown(event: PointerEvent) {
  if (columnMenu.value && columnMenuEl.value && !columnMenuEl.value.contains(event.target as Node)) {
    closeColumnMenu();
  }
}

onMounted(() => {
  unsubscribeColumns = onColumnPrefsChange((next) => {
    columns.value = next;
  });
  document.addEventListener("pointerdown", onDocumentPointerDown, true);
  // 窗口/面板尺寸变化时同步响应式视口高宽，visibleCount 随之重算，
  // 列表底部不再留白到下一次 scroll；平铺列数也才会随宽度重算。
  resizeObserver = new ResizeObserver(() => {
    if (!viewport.value) return;
    viewportH.value = viewport.value.clientHeight;
    viewportW.value = viewport.value.clientWidth;
  });
  if (viewport.value) resizeObserver.observe(viewport.value);
});

onBeforeUnmount(() => {
  resizeObserver?.disconnect();
  resizeObserver = undefined;
  unsubscribeColumns?.();
  document.removeEventListener("pointerdown", onDocumentPointerDown, true);
  document.body.classList.remove("wb-col-resizing");
});

// 列显隐菜单：表头右键弹出（沿用 wb-context-menu 视觉），外部按下 / Esc 关闭。
// 键盘路径（0.1.89 review）：列表聚焦时 Shift+F10 同样可呼出；菜单打开即
// 聚焦首个可用项，Esc 关闭并把焦点归还列表——否则菜单只能鼠标可达。
function openColumnMenuAt(x: number, y: number) {
  columnMenu.value = {
    x: Math.min(x, Math.max(0, window.innerWidth - 200)),
    y: Math.min(y, Math.max(0, window.innerHeight - 140)),
  };
}

function openColumnMenu(event: MouseEvent) {
  openColumnMenuAt(event.clientX, event.clientY);
}

function closeColumnMenu() {
  columnMenu.value = null;
  viewport.value?.focus();
}

watch(columnMenu, (menu) => {
  if (!menu) return;
  void nextTick(() => {
    columnMenuEl.value?.querySelector<HTMLButtonElement>("[role=menuitemcheckbox]:not([disabled])")?.focus();
  });
});

function toggleColumn(key: ColumnKey) {
  if (key === "name") return; // 名称列不可隐藏
  const hidden = isColumnHidden(key)
    ? columns.value.hidden.filter((item) => item !== key)
    : [...columns.value.hidden, key];
  columns.value = updateColumnPrefs((current) => ({ ...current, hidden }));
}

// 列宽拖拽：pointerdown 记起点，pointermove 实时调宽（钳制最小值），
// pointerup 落盘；拖拽期间禁用页面文本选择（body.wb-col-resizing）。
interface ResizeState {
  key: ColumnKey;
  startX: number;
  startWidth: number;
  moved: boolean;
}
let resizeState: ResizeState | null = null;

function onResizeStart(key: ColumnKey, event: PointerEvent) {
  if (event.button !== 0) return;
  event.preventDefault();
  event.stopPropagation();
  const el = event.currentTarget as HTMLElement;
  try {
    // Pointer Capture 让指针移出热区后 move/up 仍送达热区；测试环境缺失时静默。
    el.setPointerCapture?.(event.pointerId);
  } catch {
    /* 无 Pointer Capture 环境下同样可用 */
  }
  resizeState = { key, startX: event.clientX, startWidth: columnWidths.value[key], moved: false };
  resizingCol.value = key;
  document.body.classList.add("wb-col-resizing");
}

function onResizeMove(event: PointerEvent) {
  if (!resizeState) return;
  const next = clampColumnWidth(resizeState.startWidth + (event.clientX - resizeState.startX), resizeState.key);
  if (next !== columnWidths.value[resizeState.key]) resizeState.moved = true;
  columns.value = withColumnWidth(columns.value, resizeState.key, next);
}

function onResizeEnd() {
  if (!resizeState) return;
  const { key, moved } = resizeState;
  resizeState = null;
  resizingCol.value = undefined;
  document.body.classList.remove("wb-col-resizing");
  if (!moved) return; // 未动过不落盘
  columns.value = updateColumnPrefs(
    (current) => withColumnWidth(current, key, columnWidths.value[key]),
  );
}
</script>

<template>
  <!-- R3-P2-8：表头 role=row/columnheader + aria-sort（排序方向对屏幕阅读器可感知）。
       表头右键弹出列显隐菜单（对标 WinSCP/Finder）；行内空白区右键仍走 blank-context。 -->
  <div class="wb-file-header" role="row" @contextmenu.prevent.stop="openColumnMenu">
    <!-- #91：表头全选复选框（与行首复选框对齐），三态 + 七语提示。 -->
    <label class="wb-col-check-spacer wb-col-check-all">
      <input
        type="checkbox"
        data-test="select-all"
        :checked="allVisibleSelected"
        :indeterminate="someVisibleSelected"
        :aria-label="t('toggleSelectAll')"
        :title="t('toggleSelectAll')"
        @change="onHeaderSelectAll"
      />
    </label>
    <span
      v-if="!isColumnHidden('name')"
      class="wb-col-name"
      role="columnheader"
      :style="cellStyle('name')"
      :aria-sort="sort.column === 'name' ? (sort.direction === 'asc' ? 'ascending' : 'descending') : undefined"
    >
      <button type="button" @click="emit('sort', 'name')">{{ t("colName") }}<span v-if="sort.column === 'name'" aria-hidden="true">{{ sort.direction === "asc" ? " ↑" : " ↓" }}</span></button>
      <span
        class="wb-col-resize"
        :class="{ 'is-resizing': resizingCol === 'name' }"
        data-test="resize-name"
        aria-hidden="true"
        @pointerdown="onResizeStart('name', $event)"
        @pointermove="onResizeMove"
        @pointerup="onResizeEnd"
        @pointercancel="onResizeEnd"
      />
    </span>
    <span
      v-if="!isColumnHidden('size')"
      class="wb-numeric"
      role="columnheader"
      :style="cellStyle('size')"
      :aria-sort="sort.column === 'size' ? (sort.direction === 'asc' ? 'ascending' : 'descending') : undefined"
    >
      <button type="button" @click="emit('sort', 'size')">{{ t("colSize") }}<span v-if="sort.column === 'size'" aria-hidden="true">{{ sort.direction === "asc" ? " ↑" : " ↓" }}</span></button>
      <span
        class="wb-col-resize"
        :class="{ 'is-resizing': resizingCol === 'size' }"
        data-test="resize-size"
        aria-hidden="true"
        @pointerdown="onResizeStart('size', $event)"
        @pointermove="onResizeMove"
        @pointerup="onResizeEnd"
        @pointercancel="onResizeEnd"
      />
    </span>
    <span
      v-if="!isColumnHidden('modified')"
      role="columnheader"
      :style="cellStyle('modified')"
      :aria-sort="sort.column === 'modified' ? (sort.direction === 'asc' ? 'ascending' : 'descending') : undefined"
    >
      <button type="button" @click="emit('sort', 'modified')">{{ t("colModified") }}<span v-if="sort.column === 'modified'" aria-hidden="true">{{ sort.direction === "asc" ? " ↑" : " ↓" }}</span></button>
      <span
        class="wb-col-resize"
        :class="{ 'is-resizing': resizingCol === 'modified' }"
        data-test="resize-modified"
        aria-hidden="true"
        @pointerdown="onResizeStart('modified', $event)"
        @pointermove="onResizeMove"
        @pointerup="onResizeEnd"
        @pointercancel="onResizeEnd"
      />
    </span>
  </div>
  <!-- R3-P2-8：滚动容器 role=listbox + aria-label，行 role=option + aria-selected。 -->
  <div ref="viewport" class="wb-file-scroll" :data-pane-id="paneId ?? ''" role="listbox" aria-multiselectable="true" :aria-label="t('fileListLabel')" :aria-busy="Boolean(loading)" tabindex="0" @scroll="onScroll" @keydown="onListKeydown" @contextmenu.prevent.stop="emit('blank-context', { x: $event.clientX, y: $event.clientY })" @pointerdown="onMarqueeStart" @pointermove="onMarqueeMove" @pointerup="onMarqueeEnd" @pointercancel="onMarqueeCancel">
    <!-- #91 候选增强：框选矩形叠层（纯视觉，pointer-events 关闭）。 -->
    <div v-if="marquee?.rect" class="wb-marquee-rect" aria-hidden="true" :style="{ left: `${marquee.rect.x}px`, top: `${marquee.rect.y}px`, width: `${marquee.rect.w}px`, height: `${marquee.rect.h}px` }" />

    <div v-if="failed && !loading" class="wb-file-empty" role="status" style="display: flex; flex-direction: column; align-items: center">
      <p>{{ t("directoryLoadFailed") }}</p>
      <button type="button" class="wb-toolbar-button" @click="emit('retry')">{{ t("retry") }}</button>
    </div>
    <div v-else class="wb-file-spacer" :style="{ height: `${totalHeight}px` }">
      <template v-if="viewMode !== 'grid'">
        <div
          v-for="(entry, localIndex) in visibleEntries"
          v-show="!loading"
          :key="entryKey(entry)"
          class="wb-file-row"
          role="option"
          :aria-selected="selectedSet.has(entryKey(entry))"
          :class="{ 'is-selected': selectedSet.has(entryKey(entry)), 'is-active': entry.path === activePath }"
          :style="rowStyle(firstIndex + localIndex)"
          draggable="true"
          @click="onClickRow(entry, $event)"
          @dblclick="emit('open', entry)"
          @contextmenu.prevent.stop="onContextRow(entry, $event)"
          @dragstart="onDragStart(entry, $event)"
        >
          <label class="wb-file-check" @click.stop>
            <input
              type="checkbox"
              :checked="selectedSet.has(entryKey(entry))"
              :aria-label="t('selectEntry', { name: entry.displayName ?? entry.name })"
              @change="toggleSelection(entry, { meta: true, shift: false })"
            />
          </label>
          <span class="wb-file-name" :style="cellStyle('name')">
            <Database v-if="entry.bucket" class="wb-icon-dir" v-tip="t('bucketEntry')" />
            <Folder v-else-if="entry.kind === 'directory'" class="wb-icon-dir" />
            <component :is="fileIcon(entry.name)" v-else aria-hidden="true" :class="fileIconClass(entry.name)" />
            <span v-tip="entry.path">{{ entry.displayName ?? entry.name }}</span>
          </span>
          <span v-if="!isColumnHidden('size')" class="wb-numeric" :style="cellStyle('size')">{{ entry.kind === "directory" ? "" : formatBytes(entry.size) }}</span>
          <span v-if="!isColumnHidden('modified')" class="wb-muted" :style="{ ...cellStyle('modified'), fontSize: '11px', whiteSpace: 'nowrap', overflow: 'hidden' }">{{ formatTime(entry.modifiedAt) }}</span>
        </div>
      </template>
      <!-- issue #109：大图标平铺视图。虚拟化按行切片，tile 绝对定位；选中/
           拖拽/右键/双击复用列表的行语义（kind+path 身份 key 不变）。 -->
      <template v-else>
        <div
          v-for="(entry, localIndex) in visibleGridEntries"
          v-show="!loading"
          :key="entryKey(entry)"
          class="wb-file-tile"
          role="option"
          :aria-selected="selectedSet.has(entryKey(entry))"
          :class="{ 'is-selected': selectedSet.has(entryKey(entry)), 'is-active': entry.path === activePath }"
          :style="tileStyle(visibleGridStart + localIndex)"
          draggable="true"
          @click="onClickRow(entry, $event)"
          @dblclick="emit('open', entry)"
          @contextmenu.prevent.stop="onContextRow(entry, $event)"
          @dragstart="onDragStart(entry, $event)"
        >
          <label class="wb-tile-check" @click.stop>
            <input
              type="checkbox"
              :checked="selectedSet.has(entryKey(entry))"
              :aria-label="t('selectEntry', { name: entry.displayName ?? entry.name })"
              @change="toggleSelection(entry, { meta: true, shift: false })"
            />
          </label>
          <span class="wb-tile-icon" :style="{ width: `${iconSize ?? 56}px`, height: `${iconSize ?? 56}px` }">
            <Database v-if="entry.bucket" class="wb-icon-dir" v-tip="t('bucketEntry')" />
            <Folder v-else-if="entry.kind === 'directory'" class="wb-icon-dir" />
            <component :is="fileIcon(entry.name)" v-else aria-hidden="true" :class="fileIconClass(entry.name)" />
          </span>
          <span class="wb-tile-name" v-tip="entry.path">{{ entry.displayName ?? entry.name }}</span>
          <span class="wb-tile-meta">{{ entry.kind === "directory" ? t("detailKindDir") : formatBytes(entry.size) }}</span>
        </div>
      </template>
      <!-- 加载骨架屏（A-FILES ④d）：与行/tile 同构的 shimmer 占位 -->
      <template v-if="loading">
        <template v-if="viewMode !== 'grid'">
          <div v-for="row in SKELETON_ROWS" :key="`skeleton-${row}`" class="wb-file-row" :style="rowStyle(row - 1)">
            <span class="wb-skeleton wb-skeleton-check" />
            <span class="wb-skeleton wb-skeleton-name" :style="{ width: `${30 + ((row * 17) % 40)}%` }" />
            <span class="wb-skeleton wb-skeleton-cell" />
            <span class="wb-skeleton wb-skeleton-cell" />
          </div>
        </template>
        <template v-else>
          <div v-for="tile in 8" :key="`grid-skeleton-${tile}`" class="wb-file-tile wb-file-tile-skeleton" :style="tileStyle(tile - 1)">
            <span class="wb-skeleton wb-skeleton-tile-icon" />
            <span class="wb-skeleton wb-skeleton-tile-name" />
          </div>
        </template>
      </template>
      <!-- R3-P2-6：区分「过滤无匹配」与「目录确认为空」两态，避免误导。
           对标 rclone-dashboard empty-state：虚线安静卡片 + 图标。 -->
      <div v-else-if="!entries.length" class="wb-file-empty" role="status">
        <component :is="filtered ? SearchX : FolderOpen" aria-hidden="true" />
        <p>{{ filtered ? t("noMatchResults") : t("emptyDirectory") }}</p>
        <!-- issue #81：namespace 连接的根（桶列表）为空时，给出可操作的
             解释——S3 兼容网关通常只返回与 endpoint 同区域的桶。仅根视图
             提示，子目录的空目录不误导。 -->
        <p v-if="bucketRoot && activePath === '/' && !filtered" class="wb-empty-hint">
          {{ t("bucketListEmptyHint") }}
        </p>
        <!-- 空目录引导：新用户面对空目录（尤其是新建的远端桶）不知道下一步，
             上传入口在顶部工具栏而视线焦点在列表中央。过滤无匹配态与只读连接
             不显示；上传按 P1-5 固定右栏目标，不放这里以免误导。 -->
        <button v-if="!filtered && canWrite" type="button" class="wb-toolbar-button wb-empty-cta" @click="emit('new-folder')">
          <FolderPlus /> {{ t("newFolder") }}
        </button>
      </div>
    </div>
  </div>
  <div class="wb-file-footer">
    <span v-if="loading" role="status">{{ t("loading") }}</span>
    <template v-else-if="!failed">
      <span>{{ t("entriesCount", { count: entries.length }) }}{{ props.truncated ? "+" : "" }}</span>
      <span v-if="selection.length">{{ t("selectedCount", { count: selection.length }) }}</span>
      <!-- 批量重命名（parity-tools）：多选时可键盘到达的常驻入口（只读态禁用，
           与 delete/rename 门禁一致）。 -->
      <button
        v-if="selection.length > 1"
        type="button"
        class="wb-toolbar-button"
        data-test="batch-rename"
        :disabled="!canWrite"
        @click="emit('batch-rename')"
      >{{ t("batchRenameMenu") }}</button>
    </template>
  </div>
  <!-- 列显隐菜单：复用 wb-context-menu 视觉；名称列锁定为常显（disabled），
       其余列为 menuitemcheckbox 复选语义。切换后菜单保持打开便于连续调整。 -->
  <div
    v-if="columnMenu"
    ref="columnMenuEl"
    class="wb-context-menu"
    role="menu"
    data-test="column-menu"
    :style="{ left: `${columnMenu.x}px`, top: `${columnMenu.y}px` }"
    @click.stop
    @keydown.esc.stop.prevent="closeColumnMenu"
  >
    <button
      v-for="col in COLUMN_DEFS"
      :key="col.key"
      type="button"
      role="menuitemcheckbox"
      data-test="column-menu-item"
      :aria-checked="!isColumnHidden(col.key)"
      :disabled="col.locked"
      @click="toggleColumn(col.key)"
    >
      <Check v-if="!isColumnHidden(col.key)" aria-hidden="true" />
      <span v-else class="wb-col-menu-gap" aria-hidden="true" />
      {{ t(col.labelKey) }}
    </button>
  </div>
</template>
