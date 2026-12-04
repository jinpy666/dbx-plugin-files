// @vitest-environment happy-dom
import { beforeEach, describe, expect, it, vi } from "vitest";

type PdfjsWorkerHolder = { pdfjsWorker?: { WorkerMessageHandler?: unknown } };

describe("pdfWorkerShim", () => {
  beforeEach(() => {
    delete (globalThis as PdfjsWorkerHolder).pdfjsWorker;
    vi.resetModules();
  });

  it("注册包内 WorkerMessageHandler，renderer 不再请求外部 pdf.worker.mjs", async () => {
    await import("./pdfWorkerShim");
    const holder = (globalThis as PdfjsWorkerHolder).pdfjsWorker;
    // @file-viewer/renderer-pdf 的 createPdfWorker 以该全局为前置条件；
    // 未注册时会退回 new Worker('vendor/pdf/pdf.worker.mjs')，在宿主自定义
    // 协议下该请求不会返回，PDF 预览停在「正在加载 PDF…」。
    expect(typeof holder?.WorkerMessageHandler).toBe("function");
  });
});
