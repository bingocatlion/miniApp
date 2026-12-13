# 在安装前验收独立 Web IM SDK 候选包

原浏览器矩阵只读取已安装的 `pkg-web`，因此无法用同一份接口检查验证另一个目录中的 SDK。该矩阵的内容用例也不要求浏览器通话接口。

候选检查复用内容矩阵的 JavaScript 方法和二进制导出检查，再加入六个通话方法。命令接收候选目录，两层有缺项时同时报告，二进制损坏时保留已收集的 JavaScript 缺项。

新增回归覆盖无已安装 SDK、包含空格的路径、两层各缺一个不同方法、二进制损坏以及全部导出可用时文件字节一致。当前冻结包的两层各缺 17 个内容方法和 6 个通话方法。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-standalone-sdk-candidate.json)
