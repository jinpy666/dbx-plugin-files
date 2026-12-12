// @vitest-environment happy-dom
// issue #109 / PR #111 评审修正：图标滑杆拖动中只做内存预览、松手才落 prefs；
// 视图切换即时落盘；两栏共用同一组值。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import App from "./App.vue";
import FileTable from "./components/FileTable.vue";
import FileToolbar from "./components/FileToolbar.vue";
import { installMockHost } from "./lib/mockHost";
import { loadUiPrefs, prefsStore, UI_PREFS_KEY } from "./lib/prefs";
import { vTip } from "./lib/tooltip";

let wrapper: VueWrapper | undefined;

beforeEach(() => {
  vi.useFakeTimers();
  window.localStorage.clear();
  prefsStore.removeItem(UI_PREFS_KEY);
  Reflect.deleteProperty(window, "dbxPlugin");
  window.history.replaceState(null, "", "/?mock=1&locale=en&delay=0");
  installMockHost();
});

afterEach(() => {
  wrapper?.unmount();
  wrapper = undefined;
  vi.clearAllTimers();
  vi.useRealTimers();
  vi.restoreAllMocks();
  Reflect.deleteProperty(window, "dbxPlugin");
});

async function settle() {
  for (let i = 0; i < 8; i++) {
    await vi.advanceTimersByTimeAsync(1);
    await nextTick();
  }
}

async function mountApp() {
  wrapper = mount(App, { attachTo: document.body, global: { directives: { tip: vTip } } });
  await settle();
  return { app: wrapper, toolbar: wrapper.getComponent(FileToolbar) };
}

async function switchToGrid(toolbar: Pick<VueWrapper, "find">) {
  await toolbar.find(".wb-view-toggle").trigger("click");
  await toolbar.find('[data-test="view-mode-grid"]').trigger("click");
}

describe("view preferences persistence (PR #111 review)", () => {
  it("previews the icon size while dragging and persists once on release", async () => {
    const { app, toolbar } = await mountApp();
    await switchToGrid(toolbar);
    await settle();
    expect(loadUiPrefs().viewMode).toBe("grid");

    const writes = vi.spyOn(prefsStore, "setItem");
    const prefWrites = () => writes.mock.calls.filter(([key]) => key === UI_PREFS_KEY).length;
    const slider = toolbar.find(".wb-view-size-input");
    // 拖动中的两个 input 事件（setValue 会连触发 change，不像真实拖拽）。
    for (const value of ["72", "80"]) {
      (slider.element as HTMLInputElement).value = value;
      await slider.trigger("input");
    }
    await settle();
    // 拖动中：两栏的 tile 立即按新尺寸排布，但 prefs 一个字节都没写。
    expect(prefWrites()).toBe(0);
    expect(toolbar.props("iconSize")).toBe(80);
    expect(app.findAllComponents(FileTable).every((table) => table.props("iconSize") === 80)).toBe(true);

    await slider.trigger("change");
    expect(prefWrites()).toBe(1);
    expect(loadUiPrefs().iconSize).toBe(80);
  });

  it("persists the view mode switch immediately", async () => {
    const { toolbar } = await mountApp();
    const writes = vi.spyOn(prefsStore, "setItem");
    await switchToGrid(toolbar);
    expect(writes.mock.calls.filter(([key]) => key === UI_PREFS_KEY)).toHaveLength(1);
    expect(loadUiPrefs().viewMode).toBe("grid");
  });
});
