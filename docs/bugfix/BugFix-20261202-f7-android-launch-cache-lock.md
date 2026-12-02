# Android 下架拒绝未写入离线启动缓存

同一本机实际分发服务和 PostgreSQL 上，Android 可以下载并打开发布包，在线下架后也返回 9018。切断分发连接后，同一应用返回 9001。应用私有缓存目录只出现锁文件。

API 34 ARM64 的原生探针复现 `std::fs::File::lock` 返回 `Unsupported`，同一个文件可以正常写入和同步。启动缓存因此在锁阶段提前返回，未写入加密快照。

Android 使用已有 `libc` 的 `flock(LOCK_EX)` 获取同一保护文件的排他锁，遇到信号中断时重试，文件关闭时释放。其他原生目标继续调用标准库文件锁。Android 上的快照仍通过加密、同步临时文件和原子替换发布。

用 `--scenario delisted` 复验 Android 从真实服务下载包、收到在线下架拒绝，再在断网后从缓存得到相同的 9018。两次拒绝后均保留安装包。 [设备回执](../gates/evidence/f7-local-android-delisted-offline-a5883176/receipt.json)
