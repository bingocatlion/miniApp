# BF-20261126-32 v2 首次同步漏掉 DeviceReady 持久任务

真实 Noise 与 PG17 回归限制了 `im.device_ready` 写入。旧实现继续提交首次同步时间。此时再次同步只读取已有基线，会漏掉本次授权对应的首次同步任务。

- 基线和 `im.device_ready` 在同一事务内写入。任一写入失败时回滚这两项，客户端仍可收到已读取的位置并再次同步。
- 以完整授权范围去重，任务随成功的 WebSocket 同步响应入队获得执行资格。异步任务领取器按资格筛选，已释放的首次同步任务在普通异步任务前领取。
- 将限定种类的写入函数授给现有 IM 数据库角色，普通异步任务沿用平台权限。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features im,redis-cache \
  --test message_envelope_sync_postgres_test --test async_job_runner_test
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features im,redis-cache \
  --lib should_release_device_ready_after_the_wire2_sync_response
```
