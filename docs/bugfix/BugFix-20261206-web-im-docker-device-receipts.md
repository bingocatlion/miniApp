# Linux 设备验收漏掉远程退出回执丢失

公开 Docker 设备命令原来只选择 Auth 正常回执场景。跨浏览器矩阵同样没有在干净 Linux 项目中核对 Auth 已提交但页面丢失回执的情况。

两个入口现在各自验证两种回执路径，每项在独立项目中运行。丢失回执场景在实际 Auth 返回成功后丢弃浏览器响应，随后核对名单、退出请求次数、目标连接和复登保护。只记录已完成的阶段，登录与设备凭据留在夹具内。

CLI 回归先确认只选择一个场景，再验证两项均被公开命令选中。真实 Linux 执行需通过磁盘保护。 [回执](../../openspec/changes/standalone-web-im/evidence/local-web-docker-device-receipts.json)
