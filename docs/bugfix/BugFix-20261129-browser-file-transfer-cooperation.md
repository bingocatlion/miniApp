# BF-20261129-18 · 浏览器传输摘要与中断调度

## 复现

在 Chrome 中计算 3 MiB 加 73 字节的上传摘要。旧实现返回摘要后才轮到已排队的浏览器计时回调。运行同一个浏览器环境中的传输控制测试，订阅中断时触发 Tokio 的 `there is no reactor running`。

## 修复

浏览器中的协议上传 MD5 和 IndexedDB 文件缓存校验按 1 MiB 增量计算，处理完尚有后续数据的块时让浏览器调度其他任务。上传继续发送同格式 MD5，缓存保留现有校验算法及存储格式。队列在调度传输后复用同一缓冲区，分片初始化前复核暂停和取消状态。

队列每次尝试拥有中断信号。暂停和取消均可中断已开始的 HTTP 或 RPC。每个调用者持有子令牌，取消一个订阅只影响该订阅。浏览器调度和传输工作沿用 `spawn_local`。只在原生平台运行需要本机监听端口或临时目录的测试。

## 验证

Chrome 实际通过 15 项，覆盖浏览器计时回调、MD5 一致性、暂停和取消订阅、IndexedDB 与 SQLite 缓存重开。原生 `im,p2p` 套件通过 1,482 项，包含 `file_transfer_queue_test` 和 `rusqlite_storage_tests`。macOS 上链接 SQLite WASM 使用 LLVM 的归档工具，可在运行验收命令时设 `AR_wasm32_unknown_unknown=/opt/homebrew/opt/llvm/bin/llvm-ar`。
