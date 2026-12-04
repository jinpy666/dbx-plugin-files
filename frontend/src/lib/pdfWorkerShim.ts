// 单文件插件没有可访问的静态资源目录：`ui/index.html` 是唯一产物，宿主也
// 不会为 `vendor/…` 提供文件服务。PDF.js 默认先 `new Worker('vendor/pdf/
// pdf.worker.mjs')`；在宿主自定义协议下这个请求可能一直不返回，预览就永远
// 停在「正在加载 PDF…」（0 页）。
//
// 包内 worker 模块在求值时会把 `WorkerMessageHandler` 挂到
// `globalThis.pdfjsWorker` 上；@file-viewer/renderer-pdf 的 createPdfWorker
// 看到它就跳过外部 Worker，直接使用同一份已内联的 fake worker。因此提前静态
// 引入该模块即可完全去掉这次外部请求（副作用导入，不导出任何东西）。
import "../../node_modules/@file-viewer/renderer-pdf/dist/vendor/pdfjs/legacy/build/pdf.worker.mjs";
