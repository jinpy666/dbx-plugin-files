// @vitest-environment happy-dom
// issue #113：S3 兼容连接内按桶绑定公开外链域名（公开空间）。
// 菜单对 S3 家族协议出现（gcs 暂不纳入，本地栏排除）；弹窗走
// files/bucketDomain / files/bucketDomainSet，留空保存即清除绑定。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mount, type VueWrapper } from "@vue/test-utils";
import { nextTick, type Component } from "vue";
import App from "./App.vue";
import FileTable from "./components/FileTable.vue";
import { installMockHost } from "./lib/mockHost";
import { workbenchMessage } from "./lib/i18n";
import { vTip } from "./lib/tooltip";
import { saveUiPrefs } from "./lib/prefs";
import type { FileEntry } from "./lib/api";

let wrapper: VueWrapper | undefined;

function installHost(search: string) {
  Reflect.deleteProperty(window, "dbxPlugin");
  window.history.replaceState(null, "", search);
  return installMockHost()!;
}

beforeEach(() => {
  vi.useFakeTimers();
  window.localStorage.clear();
  saveUiPrefs({
    sort: { column: "name", direction: "asc" },
    leftSideTab: "quick",
    rightSideTab: "tree",
    leftSideCollapsed: false,
    rightSideCollapsed: false,
  });
  installHost("/?mock=1&locale=en&delay=0&presign=1&protocol=s3");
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

function mountWorkbench(stubs?: Record<string, boolean | Component>) {
  wrapper = mount(App, { attachTo: document.body, global: { directives: { tip: vTip }, stubs } });
  return wrapper;
}

function table() {
  return wrapper!.findAllComponents(FileTable).find((pane) => pane.props("paneId") === "left")!;
}

function openEntryMenu(entry: FileEntry) {
  table().vm.$emit("contextmenu", { entry, x: 10, y: 10 });
  return nextTick();
}

function menuItem(label: string) {
  return wrapper!.findAll("[role=menuitem]").find((item) => item.text() === label);
}

function bucketEntry(path = "/media/readme.md"): FileEntry {
  return { name: "readme.md", path, kind: "file", size: 10, modifiedAt: new Date().toISOString() };
}

describe("S3 bucket public-link domain", () => {
  it("hides the menu for non-S3 connections", async () => {
    installHost("/?mock=1&locale=en&delay=0&presign=1");
    mountWorkbench();
    await settle();
    await openEntryMenu(bucketEntry());
    expect(menuItem(workbenchMessage("en", "bucketDomainMenu"))).toBeUndefined();
    wrapper!.unmount();
    wrapper = undefined;
  });

  it("hides the menu for gcs (native backend)", async () => {
    installHost("/?mock=1&locale=en&delay=0&presign=1&protocol=gcs");
    mountWorkbench();
    await settle();
    await openEntryMenu(bucketEntry());
    expect(menuItem(workbenchMessage("en", "bucketDomainMenu"))).toBeUndefined();
    wrapper!.unmount();
    wrapper = undefined;
  });

  it("shows the menu for every first-class S3-compatible protocol", async () => {
    for (const protocol of ["qiniu", "oss", "cos", "obs", "r2", "wasabi", "bos"]) {
      installHost(`/?mock=1&locale=en&delay=0&presign=1&protocol=${protocol}`);
      mountWorkbench();
      await settle();
      await openEntryMenu(bucketEntry());
      expect(
        menuItem(workbenchMessage("en", "bucketDomainMenu")),
        `${protocol} should expose the bucket-domain menu`,
      ).toBeDefined();
      wrapper!.unmount();
      wrapper = undefined;
    }
  });

  it("binds and clears a bucket domain through the dialog", async () => {
    mountWorkbench();
    await settle();
    await openEntryMenu(bucketEntry());
    await menuItem(workbenchMessage("en", "bucketDomainMenu"))!.trigger("click");
    await settle();

    const dialog = wrapper!.find(".wb-dialog");
    expect(dialog.exists()).toBe(true);
    expect(dialog.text()).toContain("media");
    const input = dialog.get("input");
    expect((input.element as HTMLInputElement).value).toBe("");

    await input.setValue("cdn.example.com");
    await dialog.get(".wb-dialog-primary").trigger("click");
    await settle();
    expect(wrapper!.get(".wb-notice").text()).toBe(
      workbenchMessage("en", "bucketDomainSaved", { bucket: "media" }),
    );

    // Reopen: the mock store returns the bound domain.
    await openEntryMenu(bucketEntry());
    await menuItem(workbenchMessage("en", "bucketDomainMenu"))!.trigger("click");
    await settle();
    const reopened = wrapper!.find(".wb-dialog");
    expect((reopened.get("input").element as HTMLInputElement).value).toBe("cdn.example.com");

    // Clearing: empty value + save removes the binding.
    await reopened.get("input").setValue("");
    await reopened.get(".wb-dialog-primary").trigger("click");
    await settle();
    expect(wrapper!.get(".wb-notice").text()).toBe(
      workbenchMessage("en", "bucketDomainCleared", { bucket: "media" }),
    );
  });
});
