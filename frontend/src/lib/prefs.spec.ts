import { describe, expect, it, vi } from "vitest";
import { clampIconSize, clampSidebarWidth, loadDownloadDir, loadFavorites, loadOpenAppPrefs, loadUiPrefs, onViewPrefsChange, persistDownloadDir, persistFavorites, persistOpenAppPrefs, saveUiPrefs, resolveOpenApp, updateViewPrefs, DEFAULT_ICON_SIZE, DEFAULT_SIDEBAR_WIDTH, DEFAULT_VIEW_MODE, DOWNLOAD_DIR_KEY, FAVORITES_KEY, ICON_SIZE_MAX, ICON_SIZE_MIN, OPEN_APP_KEY, UI_PREFS_KEY, type OpenAppPrefs, type UiPrefs } from "./prefs";

function brokenStorage(): Storage {
  const unavailable = () => {
    throw new Error("unavailable");
  };
  return {
    get length(): number {
      throw new Error("unavailable");
    },
    clear: unavailable,
    getItem: unavailable,
    key: unavailable,
    removeItem: unavailable,
    setItem: unavailable,
  } as Storage;
}

function memoryStorage(initial: Record<string, string> = {}): Storage {
  const map = new Map(Object.entries(initial));
  return {
    get length() {
      return map.size;
    },
    clear: () => map.clear(),
    getItem: (key) => map.get(key) ?? null,
    key: (index) => [...map.keys()][index] ?? null,
    removeItem: (key) => map.delete(key),
    setItem: (key, value) => map.set(key, String(value)),
  } as Storage;
}

const prefs: UiPrefs = {
  sort: { column: "size", direction: "desc" },
  leftSideTab: "quick",
  rightSideTab: "tree",
  leftSideCollapsed: true,
  rightSideCollapsed: false,
  viewMode: "grid",
  iconSize: 64,
};

describe("ui prefs", () => {
  it("round-trips prefs through storage", () => {
    const storage = memoryStorage();
    saveUiPrefs(prefs, storage);
    expect(storage.getItem(UI_PREFS_KEY)).toContain('"column":"size"');
    expect(storage.getItem(UI_PREFS_KEY)).not.toContain("dualPane");
    expect(loadUiPrefs(storage)).toEqual(prefs);
  });

  it("falls back to defaults for missing or corrupt data", () => {
    expect(loadUiPrefs(memoryStorage())).toEqual({
      sort: { column: "name", direction: "asc" },
      leftSideTab: "quick",
      rightSideTab: "tree",
      leftSideCollapsed: false,
      rightSideCollapsed: false,
      viewMode: DEFAULT_VIEW_MODE,
      iconSize: DEFAULT_ICON_SIZE,
    });
    expect(loadUiPrefs(memoryStorage({ [UI_PREFS_KEY]: "{broken" })).sort.column).toBe("name");
  });

  it("sanitizes unknown sort columns and legacy fields", () => {
    const storage = memoryStorage({
      [UI_PREFS_KEY]: JSON.stringify({ sort: { column: "hacker", direction: "sideways" }, rightTab: "admin", sideTab: "magic" }),
    });
    const loaded = loadUiPrefs(storage);
    expect(loaded.sort.column).toBe("name");
    expect(loaded.leftSideTab).toBe("quick");
    expect(loaded.rightSideTab).toBe("tree");
    expect("rightTab" in loaded).toBe(false);
  });

  it("ignores legacy dualPane in stored prefs (session-only toggle now)", () => {
    // 历史版本持久化过 dualPane；新版本不读不写，加载结果恒不含该字段。
    const storage = memoryStorage({ [UI_PREFS_KEY]: '{"dualPane":true,"sort":{"column":"name","direction":"asc"}}' });
    const loaded = loadUiPrefs(storage);
    expect("dualPane" in loaded).toBe(false);
  });
});

describe("sidebar width preference (issue #90 超长目录名撑开分栏)", () => {
  it("round-trips a stored width through storage", () => {
    const storage = memoryStorage({ [UI_PREFS_KEY]: JSON.stringify({ ...prefs, sidebarWidth: 320 }) });
    expect(loadUiPrefs(storage).sidebarWidth).toBe(320);
  });

  it("stays unset when missing (default handled by the consumer)", () => {
    expect(loadUiPrefs(memoryStorage()).sidebarWidth).toBeUndefined();
    expect(loadUiPrefs(memoryStorage({ [UI_PREFS_KEY]: "{broken" })).sidebarWidth).toBeUndefined();
  });

  it("clamps out-of-range widths and falls back for non-numeric values", () => {
    const below = memoryStorage({ [UI_PREFS_KEY]: JSON.stringify({ ...prefs, sidebarWidth: 10 }) });
    const above = memoryStorage({ [UI_PREFS_KEY]: JSON.stringify({ ...prefs, sidebarWidth: 9999 }) });
    const junk = memoryStorage({ [UI_PREFS_KEY]: JSON.stringify({ ...prefs, sidebarWidth: "wide" }) });
    expect(loadUiPrefs(below).sidebarWidth).toBe(120);
    expect(loadUiPrefs(above).sidebarWidth).toBe(480);
    expect(loadUiPrefs(junk).sidebarWidth).toBe(DEFAULT_SIDEBAR_WIDTH);
  });

  it("clamps non-finite input to the default width", () => {
    expect(clampSidebarWidth(Number.NaN)).toBe(DEFAULT_SIDEBAR_WIDTH);
    expect(clampSidebarWidth(200.6)).toBe(201);
  });
});

describe("view mode / icon size preference (issue #109)", () => {
  it("defaults to the compact list view with the default icon size", () => {
    const loaded = loadUiPrefs(memoryStorage());
    expect(loaded.viewMode).toBe(DEFAULT_VIEW_MODE);
    expect(loaded.iconSize).toBe(DEFAULT_ICON_SIZE);
  });

  it("round-trips grid mode and the tile size", () => {
    const storage = memoryStorage();
    saveUiPrefs({ ...prefs, viewMode: "grid", iconSize: 72 }, storage);
    const loaded = loadUiPrefs(storage);
    expect(loaded.viewMode).toBe("grid");
    expect(loaded.iconSize).toBe(72);
  });

  it("sanitizes unknown modes and clamps icon sizes", () => {
    const junk = memoryStorage({
      [UI_PREFS_KEY]: JSON.stringify({ ...prefs, viewMode: "mosaic", iconSize: 1000 }),
    });
    const below = memoryStorage({
      [UI_PREFS_KEY]: JSON.stringify({ ...prefs, viewMode: "grid", iconSize: 1 }),
    });
    const notANumber = memoryStorage({
      [UI_PREFS_KEY]: JSON.stringify({ ...prefs, iconSize: "huge" }),
    });
    expect(loadUiPrefs(junk).viewMode).toBe("list");
    expect(loadUiPrefs(junk).iconSize).toBe(ICON_SIZE_MAX);
    expect(loadUiPrefs(below).iconSize).toBe(ICON_SIZE_MIN);
    expect(loadUiPrefs(notANumber).iconSize).toBe(DEFAULT_ICON_SIZE);
    expect(clampIconSize(Number.NaN)).toBe(DEFAULT_ICON_SIZE);
    expect(clampIconSize(48.6)).toBe(49);
  });

  it("updateViewPrefs persists, clamps, and broadcasts without clobbering other keys", () => {
    const storage = memoryStorage({ [UI_PREFS_KEY]: JSON.stringify({ ...prefs, sort: { column: "size", direction: "desc" } }) });
    const listener = vi.fn();
    const unsubscribe = onViewPrefsChange(listener);
    const next = updateViewPrefs((current) => ({ ...current, viewMode: "grid", iconSize: 999 }), storage);
    unsubscribe();
    expect(next).toEqual({ viewMode: "grid", iconSize: ICON_SIZE_MAX });
    expect(listener).toHaveBeenCalledWith(next);
    const loaded = loadUiPrefs(storage);
    expect(loaded.viewMode).toBe("grid");
    expect(loaded.iconSize).toBe(ICON_SIZE_MAX);
    expect(loaded.sort).toEqual({ column: "size", direction: "desc" });
  });
});

describe("download dir preference (对标 ssh downloadDir)", () => {
  it("round-trips a trimmed directory through storage", () => {
    const storage = memoryStorage();
    persistDownloadDir("  /Users/me/Downloads  ", storage);
    expect(storage.getItem(DOWNLOAD_DIR_KEY)).toBe("/Users/me/Downloads");
    expect(loadDownloadDir(storage)).toBe("/Users/me/Downloads");
  });

  it("empty value clears the preference (back to default dir)", () => {
    const storage = memoryStorage({ [DOWNLOAD_DIR_KEY]: "/old" });
    persistDownloadDir("", storage);
    expect(storage.getItem(DOWNLOAD_DIR_KEY)).toBeNull();
    expect(loadDownloadDir(storage)).toBe("");
  });

  it("missing key and unavailable storage fall back to empty string", () => {
    expect(loadDownloadDir(memoryStorage())).toBe("");
    expect(loadDownloadDir(brokenStorage())).toBe("");
    expect(() => persistDownloadDir("/x", brokenStorage())).not.toThrow();
  });
});

describe("favorites preference (rclone-ui parity 收藏夹)", () => {
  it("round-trips per-connection favorites through storage", () => {
    const storage = memoryStorage();
    const favorites = { "mock-conn": ["/docs", "/"], __local__: ["/Users/demo"] };
    persistFavorites(favorites, storage);
    expect(storage.getItem(FAVORITES_KEY)).toContain("/docs");
    expect(loadFavorites(storage)).toEqual(favorites);
  });

  it("falls back to an empty map for missing or corrupt data", () => {
    expect(loadFavorites(memoryStorage())).toEqual({});
    expect(loadFavorites(memoryStorage({ [FAVORITES_KEY]: "{broken" }))).toEqual({});
    expect(loadFavorites(brokenStorage())).toEqual({});
  });

  it("sanitizes non-string paths, trims, dedupes and drops empty rows/keys", () => {
    const storage = memoryStorage({
      [FAVORITES_KEY]: JSON.stringify({ "mock-conn": ["/docs", " /docs ", "", 42, "/a"], "": ["/x"], lone: [] }),
    });
    expect(loadFavorites(storage)).toEqual({ "mock-conn": ["/docs", "/a"] });
  });

  it("survives unavailable storage on save", () => {
    expect(() => persistFavorites({ "mock-conn": ["/docs"] }, brokenStorage())).not.toThrow();
  });

  it("accepts the fav side tab as a persisted value", () => {
    const storage = memoryStorage({
      [UI_PREFS_KEY]: JSON.stringify({ leftSideTab: "fav", rightSideTab: "fav" }),
    });
    const loaded = loadUiPrefs(storage);
    expect(loaded.leftSideTab).toBe("fav");
    expect(loaded.rightSideTab).toBe("fav");
  });
});

describe("open-app preference (issue #11 对标 downloadDir)", () => {
  const prefs: OpenAppPrefs = {
    defaultApp: "/Applications/Notepad++.app",
    mappings: [
      { ext: "ini", app: "/usr/local/bin/np" },
      { ext: "conf", app: "/usr/local/bin/vim" },
    ],
  };

  it("round-trips prefs through storage", () => {
    const storage = memoryStorage();
    persistOpenAppPrefs(prefs, storage);
    expect(JSON.parse(storage.getItem(OPEN_APP_KEY)!)).toEqual(prefs);
    expect(loadOpenAppPrefs(storage)).toEqual(prefs);
  });

  it("falls back to the system default app for missing or corrupt data", () => {
    expect(loadOpenAppPrefs(memoryStorage())).toEqual({ defaultApp: "", mappings: [] });
    expect(loadOpenAppPrefs(brokenStorage())).toEqual({ defaultApp: "", mappings: [] });
    expect(loadOpenAppPrefs(memoryStorage({ [OPEN_APP_KEY]: "{broken" }))).toEqual({ defaultApp: "", mappings: [] });
  });

  it("sanitizes extensions (lowercase, no leading dots) and drops half-filled rows", () => {
    const storage = memoryStorage({
      [OPEN_APP_KEY]: JSON.stringify({
        defaultApp: "  /apps/np  ",
        mappings: [
          { ext: ".INI", app: " /apps/np " },
          { ext: "orphan", app: "  " },
          { ext: "", app: "/apps/x" },
          "junk",
        ],
      }),
    });
    const loaded = loadOpenAppPrefs(storage);
    expect(loaded.defaultApp).toBe("/apps/np");
    expect(loaded.mappings).toEqual([{ ext: "ini", app: "/apps/np" }]);
  });

  it("resolveOpenApp prefers the extension mapping over the global default", () => {
    const withDefault: OpenAppPrefs = { defaultApp: "/apps/fallback", mappings: [{ ext: "ini", app: "/apps/np" }] };
    expect(resolveOpenApp(withDefault, "server.INI")).toBe("/apps/np");
    expect(resolveOpenApp(withDefault, "/Downloads/report.pdf")).toBe("/apps/fallback");
    // Extension-less names and dotfiles go straight to the default.
    expect(resolveOpenApp(withDefault, "/Downloads/Makefile")).toBe("/apps/fallback");
    expect(resolveOpenApp(withDefault, "/Downloads/.gitignore")).toBe("/apps/fallback");
  });
});
