# BF-20261129-102 · IM 推送桥线程交接栈溢出

实际 OAuth、PG17 和 WSS 的双宿主断线恢复用例在投递实时更新时收到 `stack overflow`，子进程因 `SIGABRT` 终止。macOS 崩溃栈指向 `ConnectionManagerPushBridge::deliver_push` 中的 `Scope::spawn`。本轮改动前的崩溃记录也命中同一路径。

同步推送桥原先先构造异步任务，再将整个任务转移给工作线程。异步投递的内部状态会增加线程交接时的栈占用。现在只交接构造任务所需的输入，在执行线程内构造并轮询任务。普通同步线程继续在本地运行同一任务。推送目标、回执和错误处理沿用原有路径。

回归使用 `im_platform_device_id_postgres_test::should_resume_bound_app_im_after_bearer_loss`。它断开接收方的实际 WSS，验证其重连后先提交五条离线消息及连续 PTS，再报告 `CaughtUp`。本项使用系统默认 Rust 线程栈。

修复后回执为 `APP_IM_RESUME_DIFFERENCE_PASS online_messages=2 offline_messages=5 pts_delta=5`。宿主入口四项、推送桥十四项、NATS 双节点十一项均通过。回归使用 PostgreSQL 17.12、独立 Redis 和 NATS JetStream 实例。
