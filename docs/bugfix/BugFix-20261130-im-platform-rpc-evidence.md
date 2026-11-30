# IM 平台 RPC 验收证据

F5 任务 1.4 的验收测试曾因引用迁移前的六库路径而停用。RPC 清单只列出 27 个独立认证退役编号，兼容网关回归需要手写其余编号。登出告警的测试从触发检查前就提交了新的成功时间。

## 实现

- `rpc_acceptance_evidence.json` 记录兼容网关 `account.setAuthorizationTTL` 与 `auth.logOut` 的当前验收。历史上游记录完整保存在 `upstream_historical_methods`。
- 已通过的记录包含验收来源和范围，待验收记录包含缺项说明。会话 RPC 的 PostgreSQL 与 ScyllaDB 共同决定平台数据库检查项。固定 204 个 RPC 的总体退出门禁保持原判定。
- 生成器从共享退役表与 protobuf 枚举输出全部 135 个退役编号。27 个独立认证方法的专用视图保留。兼容和独立网关的回环 Wire2 合同覆盖完整退役列表。
- TTL 及管理举报的 PostgreSQL 夹具读取平台迁移后的表，并使用 `ab_im,public` 路径。两组 outbox 告警链接更新至平台运行手册。登出告警夹具验证触发前、触发时及新确认后的状态。

## 回归

- RED 阶段两次运行出现 `current platform session RPC evidence is missing` 与 `Wire2 retirement inventory is missing`。
- 迁移后的首次 TTL 运行报租户映射表缺少 `ab_app_id`。追查发现夹具创建了旧的同名公开表。
- PostgreSQL 与 JetStream 回归通过 13 项，覆盖授权策略回滚、低基数指标、两组消费者、精确会话撤销及故障重试。原生 SDK 的真实 Wire2 登出合同另通过 1 项。
- Promtool 的授权策略和登出 outbox 两组告警夹具通过。登出夹具在修复前于 25 分钟触发断言失败。
- PostgreSQL 17.12 迁移库上的两项 Wire2 TTL 测试及管理举报 HTTP 合同通过。有效 TTL 持久化且未改变相邻应用，零天请求返回错误且未写入策略。
- 新构建的 WASM 在浏览器运行两个账号的共享设备登出合同。原生和浏览器均完成解绑和会话撤销，保留其他账号的关系。
- 兼容网关用完整清单逐个验证 135 个方法未注册且返回状态 12。独立网关套件 626 项通过，包含同一退役集合和单独执行的真实 Redis 合同。
- 重新生成两次得到相同结果。204 项固定基线、编译使用的描述符及原设备令牌验收记录均与变更前一致。ScyllaDB 和未执行的 SDK 组合保留待验收状态。
- RPC 清单合同 17 项通过，其中恢复的证据测试逐项核对平台来源、验收状态及生成结果。
- `mp-server --features im` 编译检查和 OpenSpec 严格校验通过。
