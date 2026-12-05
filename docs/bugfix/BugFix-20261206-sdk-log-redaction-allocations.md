# SDK 日志脱敏重复分配

原有脱敏流程对七条表达式执行替换，即使表达式未命中也把借用结果复制为新字符串。电话号码处理另外构造捕获和替换字符串。使用相同 Rust Release 体积参数的分配对照，预热后一条无需脱敏的日志分配 13 次。

未命中时继续借用原文本或保留上一条表达式生成的结果。电话号码扫描只替换至少含 10 位数字的匹配段，并在同一次输出处理中将控制字符归一为空格。正则保留 Unicode 边界、大小写、空白、惰性 DFA、有界回溯和字面匹配。1,164 条输入的完整输出逐字节一致，无需脱敏的日志分配降至 2 次。 [源码](../../sdk/core/src/logging/scrub.rs) [对照回执](../gates/evidence/f6-local-android-log-redaction-20261206/receipt.json)

用 Rust SDK 单测和 UniFFI 宿主日志合同验收字符边界、签名启动日志和日志文件。Android API 21 ARM64 的非 IM 库从 11,195,144 字节降至 11,135,904 字节。将两份库分别装入 APK，在本机 API 34 ARM64 模拟器完成签名绑定和 SQLite 写后读。 [阶段快照](../handoff/TASK-SNAPSHOT-2026-12-06-f6-android-log-redaction.md)
