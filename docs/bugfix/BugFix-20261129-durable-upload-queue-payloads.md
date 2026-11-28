# BF-20261129-22 · 任务队列持久化待上传数据

## 复现

在暂停调度后入队上传，使用新的真实 SQLite 连接重开任务队列。旧任务快照显示为暂停状态。调用 `resume_task` 时返回 `cannot continue without request context`。

## 修复

SDK 持久任务存储先登记任务 ID，再将原始数据按 1 MiB 暂存。所有数据写入成功后发布任务快照。重开后 `resume_task` 读取原始字节，以相同的任务 ID、文件名及桶调度；重试也复用同一路径。旧版仅有快照的任务可继续查询，并提示需要重新提交数据。

任务完成或显式删除时清理原始字节。重新打开时任务索引可以发现并清理没有发布快照或已完成的暂存。自定义快照存储可实现 `FileTransferTaskStore::save_upload` 与 `load_upload_payload` 以支持恢复。

## 验证

真实 SQLite 重开后向执行器交付相同任务 ID、文件名、桶以及 2 MiB 加 37 字节的原始输入。SQLite 触发器拒绝尾块写入时，重开无法发现未完整入队的任务，并回收此前成功写入的分块。 [队列回归示例](../../sdk/core/tests/file_transfer_queue_test.rs)

启用 IM、P2P 和 SQLite 的原生 SDK 通过 1,489 项。默认特性的文件队列和文件管理器通过 54 项，Chrome WASM 通过 18 项。
