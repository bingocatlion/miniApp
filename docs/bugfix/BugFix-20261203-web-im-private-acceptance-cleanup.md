# BF-20261203-WEB-43 私聊验收入口退出后残留测试资源

通过 `pnpm --filter @mp/im-web start:acceptance` 启动并收发消息后，第一次 Ctrl+C 复现 Chromium 驱动抢先终止 Node，跳过外层服务回收。该轮残留数据库、两个数据库角色和含测试凭据的临时目录。命令统一处理信号后，数据库、角色和目录已回收，实测仍剩同一运行的 12 个 Redis 键。

交互命令负责浏览器和进程信号，先停止使用同一 Redis 前缀的网关，再停 Auth 并清理该前缀。Redis 目标必须匹配贴有测试标签的本机容器端口和配置的逻辑库。应用分批释放名称匹配当轮前缀的键。外层逐项尝试停机、数据库回收和目录删除，即使某项操作失败也会执行其余清理。

真实命令连续运行两次。首轮验证三个生成账号均可登录、Alice 与 Bob 中文双向收发及服务端已读，次轮验证重新生成凭据并从空历史启动。两轮 Ctrl+C 均回收自有数据库、角色、临时文件和 Redis 键。另一 Redis 前缀的哨兵键仍可读。 [本地验收回执](../../openspec/changes/standalone-web-im/evidence/local-private-acceptance-entry.json)
