# 同次预检报告 JavaScript 与 WASM 导出缺项

浏览器矩阵要求每个操作既有 JavaScript 方法也有二进制函数。旧入口遇到 JavaScript 缺项时提前返回，二进制是否存在其他缺项只能在修复绑定后重新查看。

预检现在分别核对两层并输出各自结果。二进制读取或解析失败时保留已确认的 JavaScript 缺项。任一层失败仍在启动浏览器与 Docker 项目前退出。

公开命令的夹具故意让两层缺少不同操作，并复验二进制损坏时的报告。现有冻结包实测两层都缺相同的 17 项。 [双层 SDK 导出回执](../../openspec/changes/standalone-web-im/evidence/local-web-sdk-export-layers.json)
