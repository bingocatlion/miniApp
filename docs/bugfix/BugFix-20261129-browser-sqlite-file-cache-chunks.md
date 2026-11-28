# BF-20261129-19 · SQLite WASM 文件缓存分块读写

## 复现

在 Chrome 中通过 `FileManager` 写入 3 MiB 加 73 字节的文件载荷。旧 SQLite 写入等待全部字节处理结束才执行已排队的浏览器计时回调。回归报出 `SQLite cache write occupied the browser until completion`。

## 修复

浏览器文件管理器和下载队列共用 SQLite 文件缓存后端。文件载荷每处理 1 MiB 让出浏览器事件循环。分块写入在独立版本中暂存，全部写完后用 SQLite 事务发布索引。取消、提交失败或重开缓存时会清理没有索引的暂存块。同库连接串行处理文件载荷，读者从一个完整版本取得所有分块。事务和 SQLite 语句均在一次执行片段内结束。

旧版 `session_data` 的 BLOB 用 SQLite 增量接口读取，每块读完释放数据库读锁。替换或删除文件时清理相应旧数据。缓存元数据和文件列表继续使用其既有存储路径。

## 验证

真实 Chrome 通过 18 项，覆盖多分块读写和尾块、旧版缓存读取与删除、跨连接并发替换、写入取消后原载荷可读，以及并发写入不同文件时文件列表完整。原生队列与存储验收共通过 54 项，保留 1 项既有忽略。 [FileManager 回归示例](../../sdk/core/src/file/wasm_sqlite_tests.rs)
