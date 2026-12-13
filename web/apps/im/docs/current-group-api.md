# SDK 当前群视图

`mp_sdk_core::im::group_view::fetch_current_group(&transport, group_id).await` 读取当前授权的基本群视图，复用 `messages.getFullChat`。调用身份、应用和设备来自已认证 v2 transport；调用方只提供正 i64 群 ID，不提供可伪造的 user_id/app_id。

`CurrentGroupView` 包含规范 Chat 引用、应用/调用者、当前标题和描述、独立的 `revision` 与 `member_revision`、稳定排序的当前成员及调用者角色/权限。版本取显式 int64 扩展字段，必须区分缺失和零，不使用兼容 int32 version、消息 PTS 或 StateEntry.rev 补齐。标识和版本在 JSON/Web 接口中须转为字符串，不能经过 Number。

成员为 Creator/Admin/Member，保留实际协议邀请者和加入时间；Creator 构造没有这两个字段，因此为 None。协议时间本身是有符号 int32 Unix 秒，SDK 仅无损拓宽成 i64，不伪称获得 wire 未提供的完整数据库时间。用户昵称、头像由既有资料接口加载；UserEmpty 仅是身份占位。

读取不使用原建群回执或旧缓存作为当前授权证明。RPC 拒绝原样保留公开 API 错误码，不能将 404/403 换成旧资料；作用域变化后丢弃旧结果。`AppImSession::current_group_view(group_id).await` 绑定本实例 runtime 和原始 lease，在网络前后核对，并优先取消已结束 lease 下的等待；关闭票据返回 1302，解绑返回 9010。完整 Foundation/Auth 生命周期的真实实测仍待完成。WASM 导出和浏览器群 UI 仍待实现，新 WASM 构建继续暂停。

```rust,no_run
# async fn sample(transport: &dyn mp_sdk_core::group_channel_session::SessionRpcTransport, group_id: i64) -> mp_sdk_core::SdkResult<()> {
let view = mp_sdk_core::im::group_view::fetch_current_group(transport, group_id).await?;
let current_versions = (view.revision, view.member_revision);
let caller_role = view.self_role;
// 展示 view.title/view.members；版本只能在各自计数器域中使用。
# let _ = (current_versions, caller_role);
# Ok(()) }
```

当前实现与验证进展以 `openspec/changes/standalone-web-im/progress.md` 为准。角色写入、通知传播、持久群投影、移除后的完整读写边界仍单独验收；测试 SQL 设置当前状态不能当作已实现成员操作 RPC。

## 本轮实际验证

固定 feature 组合 SDK 库 1130 通过、0 失败、7 原有忽略项，群操作 SQLite 回归 14/14；最小 im,rustls-tls 编译和原生示例构建通过。三账号 Auth/Noise/WSS 的建群重放及当前读取共 2/2：资料版本 9007199254740993、成员版本 9007199254740995，移除后仅成员版本增为 9007199254740996，移除者得到 404，其余成员获得两人名册。资料和角色变化由测试 SQL 设置，不是写操作或通知传播验收。

严格库 Clippy 仍有 115 项原有诊断；本轮群视图和 session 接线无诊断，但全库门禁没有通过。覆盖率未测。当前群综合回执见 OpenSpec evidence/local-sdk-current-group.json，公开三账号结果见 output/standalone-web-im/native-current-group-receipt.json。
