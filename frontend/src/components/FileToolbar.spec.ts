// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { mount, config } from "@vue/test-utils";
import FileToolbar from "./FileToolbar.vue";
import { vTip } from "../lib/tooltip";

// 模板里的 v-tip（图标按钮提示）在测试挂载时同样需要指令注册。
config.global.directives = { tip: vTip };

const t = (key: string, values?: Record<string, string | number>) =>
  values && "rate" in values ? `${key}:${values.rate}` : key;

type ToolbarProps = InstanceType<typeof FileToolbar>["$props"];

function mountToolbar(overrides: Partial<ToolbarProps> = {}) {
  return mount(FileToolbar, {
    attachTo: document.body,
    props: {
      canWrite: true,
      busy: false,
      hasSelection: false,
      dockOpen: false,
      dockTab: "transfers",
      dualPane: false,
      connectionName: "OSS",
      readOnly: false,
      connState: "connected",
      showMount: false,
      canMount: false,
      showOpenInHost: false,
      canOpenInHost: false,
      bwlimit: null,
      starred: false,
      viewMode: "list",
      iconSize: 56,
      t,
      ...overrides,
    },
  });
}

function bwlimitButton(wrapper: ReturnType<typeof mountToolbar>) {
  return wrapper.find(".wb-bwlimit-toggle");
}

async function openMenu(wrapper: ReturnType<typeof mountToolbar>) {
  await bwlimitButton(wrapper).trigger("click");
}

beforeEach(() => {
  window.localStorage.clear();
});

afterEach(() => {
  document.body.innerHTML = "";
});

describe("FileToolbar bwlimit quick control (令牌桶常驻切换入口)", () => {
  it("shows the bwlimit button even when no limit is set (旧徽标只在生效时可见)", () => {
    const wrapper = mountToolbar();
    expect(bwlimitButton(wrapper).exists()).toBe(true);
    expect(bwlimitButton(wrapper).classes()).not.toContain("is-active");
    expect(wrapper.find(".wb-bwlimit-rate").exists()).toBe(false);
    wrapper.unmount();
  });

  it("marks the control active and inlines the rate when a limit applies", () => {
    const wrapper = mountToolbar({ bwlimit: "10M" });
    expect(bwlimitButton(wrapper).classes()).toContain("is-active");
    expect(wrapper.find(".wb-bwlimit-rate").text()).toBe("10M");
    wrapper.unmount();
  });

  it("opens a menu with presets and applies one via bwlimit-set", async () => {
    const wrapper = mountToolbar();
    await openMenu(wrapper);
    const items = wrapper.findAll(".wb-bwlimit-menu button");
    expect(items.length).toBe(6); // 4 presets + 不限速 + 自定义
    await items[0].trigger("click");
    expect(wrapper.emitted("bwlimit-set")?.length).toBe(1);
    expect(wrapper.emitted("bwlimit-set")![0][0]).toBe("1M");
    // 选择后菜单收起。
    expect(wrapper.find(".wb-bwlimit-menu").exists()).toBe(false);
    wrapper.unmount();
  });

  it("emits an empty rate for the unlimited item (off)", async () => {
    const wrapper = mountToolbar({ bwlimit: "5M" });
    await openMenu(wrapper);
    const items = wrapper.findAll(".wb-bwlimit-menu button");
    await items[4].trigger("click");
    expect(wrapper.emitted("bwlimit-set")![0][0]).toBe("");
    wrapper.unmount();
  });

  it("routes the custom item to the settings dialog via bwlimit-click", async () => {
    const wrapper = mountToolbar();
    await openMenu(wrapper);
    const items = wrapper.findAll(".wb-bwlimit-menu button");
    await items[5].trigger("click");
    expect(wrapper.emitted("bwlimit-click")?.length).toBe(1);
    expect(wrapper.emitted("bwlimit-set")).toBeUndefined();
    wrapper.unmount();
  });

  it("closes the menu when clicking outside (capture pointerdown)", async () => {
    const wrapper = mountToolbar();
    await openMenu(wrapper);
    expect(wrapper.find(".wb-bwlimit-menu").exists()).toBe(true);
    document.body.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
    await wrapper.vm.$nextTick();
    expect(wrapper.find(".wb-bwlimit-menu").exists()).toBe(false);
    wrapper.unmount();
  });
});

describe("FileToolbar view options (issue #109)", () => {
  it("opens the view menu and emits the chosen mode", async () => {
    const wrapper = mountToolbar({ viewMode: "list" });
    await wrapper.find(".wb-view-toggle").trigger("click");
    expect(wrapper.find(".wb-view-menu").exists()).toBe(true);
    await wrapper.find('[data-test="view-mode-grid"]').trigger("click");
    expect(wrapper.emitted("set-view-mode")?.at(-1)).toEqual(["grid"]);
    await wrapper.find('[data-test="view-mode-list"]').trigger("click");
    expect(wrapper.emitted("set-view-mode")?.at(-1)).toEqual(["list"]);
    wrapper.unmount();
  });

  it("offers the tile size slider in grid mode and emits the new size", async () => {
    const wrapper = mountToolbar({ viewMode: "grid", iconSize: 64 });
    await wrapper.find(".wb-view-toggle").trigger("click");
    const slider = wrapper.find(".wb-view-size-input");
    expect((slider.element as HTMLInputElement).value).toBe("64");
    // 拖动中的一个 input 事件（setValue 会连触发 change，不像真实拖拽）：
    // 只预览、不提交——一次拖拽几十个 input 事件不该逐个落盘。
    (slider.element as HTMLInputElement).value = "80";
    await slider.trigger("input");
    expect(wrapper.emitted("set-icon-size")?.at(-1)).toEqual([80]);
    expect(wrapper.emitted("commit-icon-size")).toBeUndefined();
    // 松手（change）才提交。
    await slider.trigger("change");
    expect(wrapper.emitted("commit-icon-size")?.at(-1)).toEqual([80]);
    wrapper.unmount();
  });

  it("closes the view menu when clicking outside", async () => {
    const wrapper = mountToolbar();
    await wrapper.find(".wb-view-toggle").trigger("click");
    expect(wrapper.find(".wb-view-menu").exists()).toBe(true);
    document.body.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
    await wrapper.vm.$nextTick();
    expect(wrapper.find(".wb-view-menu").exists()).toBe(false);
    wrapper.unmount();
  });
});

describe("FileToolbar stats dock entry", () => {
  it("offers a dedicated stats icon that opens the dock on the stats tab", async () => {
    const wrapper = mountToolbar();
    await wrapper.find(".wb-stats-toggle").trigger("click");
    const dockEvents = wrapper.emitted("toggle-dock");
    expect(dockEvents?.length).toBe(1);
    expect(dockEvents![0][0]).toBe("stats");
    wrapper.unmount();
  });

  it("hides the dedicated stats entry while the dock is open on stats (dock 开关已承载)", () => {
    const wrapper = mountToolbar({ dockOpen: true, dockTab: "stats" });
    expect(wrapper.find(".wb-stats-toggle").exists()).toBe(false);
    // 唯一高亮按钮即 dock 开关（此时显示 stats 页签的 Activity 图标）。
    const activeButtons = wrapper.findAll(".wb-toolbar-actions button.is-active");
    expect(activeButtons.length).toBe(1);
    wrapper.unmount();
  });
});
