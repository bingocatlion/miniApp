# SDK 稳定群操作（原生实现中）

当前原生入口为 `mp_sdk_core::im::group_operations::NativeGroupOperations`；需要 `im` feature。此检查点不是浏览器群聊验收，WASM Web 导出已恢复并通过独立导出检查。群角色、当前资料与成员查询使用独立授权接口，不能用旧创建回执代替。

## 应用宿主入口

启用 `im,updates` 后，原生 `AppImSession` 提供 `queue_group_creation(uuid, title, invited_users).await` 和 `group_creation_status(uuid).await`。前者持久保存并唤醒后台驱动，后者只读本地记录；两者都检查原 launch lease。数据库按 AppNamespace、可信 Auth issuer 和认证应用/账号/设备分隔，不含短期票据 ID，因此新票据可恢复原账号操作。

群操作和私聊 outbox 在同一个 AccountSendQueue 所有者内并行，不替换彼此的注册。每次进入 SQLite 等待文件 gate、原生执行器后都复查原 lease；网络前后也复查。关闭或过期取消两个驱动，迟到结果不写入失效门禁。群队列空闲等待 Notify；未知结果从 500ms 指数退避至 30s；428 触发账户基线补拉。实现和纯生命周期/调度合同已接线，完整 AppImSession 加真实 Auth/网关的故障恢复仍待独立联验。

```rust,no_run
# async fn sample(im: &mp_sdk_core::im::app_runtime::AppImSession, persisted_uuid: uuid::Uuid) -> mp_sdk_core::SdkResult<()> {
im.queue_group_creation(persisted_uuid, "项目讨论", &[9007199254740994]).await?;
let outcome = im.group_creation_status(persisted_uuid).await?;
// outcome 为 Queued 时继续观察原操作；不能换 UUID 重新建群。
# let _ = outcome;
# Ok(()) }
```

## 存储合同

`open(absolute_path, verified_scope, runtime_handle)` 必须由宿主在存储执行器调用。路径由可信宿主选定，最终文件不得是符号链接或目录；不接受相对路径。`verified_scope` 来自当前已认证 Wire2 transport，不能从页面参数拼造。

`queue(operation_uuid, title, invited_user_ids).await` 只保存操作，不等于服务端已建群。调用方先保存非零操作 UUID；标题 trim 后 1–255 个 Unicode 字符且无 NUL；受邀 ID 必须为正整数，去重排序并排除创建者后为 1–199 人。应用 ID 取认证 scope，大整数保持 i64。相同作用域、UUID 和规范化请求幂等；不同内容返回 API 409 `GROUP_CREATE_REQUEST_CONFLICT`，原请求保持不变。

`dispatch_next(&verified_transport).await` 最多派发一个 FIFO 待处理操作。返回 true 表示已保存本次最终结果，false 表示无待处理项；错误不能当作“服务端未提交”的证明。请求落盘后才发起网络，重开仍使用原 UUID 和原 protobuf 字节。等待存储前后及收到网络结果后重新校验当前 v2 作用域；跨账号、应用或设备时不派发原账号请求。应用宿主还需要原始 AppImSession lease 和设备文件 gate，不能仅凭这个低层构造器推断应用关闭已受到保护。

发送前还会解码保存的请求，核对其中 operation_id 与记录键完全相同；无法解码或不匹配时返回存储错误、保留原记录并拒绝发送，避免损坏的载荷替换业务键。

`status(operation_uuid).await` 返回 `None` 或保留的状态：

- `Queued`：本地有请求，没有可用的最终结果；服务端可能已提交。
- `Created(ConversationRef)`：收到并保存带显式 replayed 标记的规范 Chat 引用，ID 是完整正 i64。
- `Rejected { code }`：本次返回永久拒绝码 400/403/404/409/413/422/501。若早先确认未知，这不抹除先前可能已提交的事实；不能自动生成新 UUID 重建。

401、408、428、429、5xx、网络错误、坏响应和本地结果写入失败继续保留待确认请求。新会话恢复后以原键查询/重试。所有已确认结果也保留，不删除行后让调用者丢失群引用。SQL 诊断对外统一存储错误，Debug 不输出标题、用户、路径或请求原文。

## 低层宿主示例

```rust,no_run
# async fn sample(path: std::path::PathBuf, transport: &dyn mp_sdk_core::group_channel_session::SessionRpcTransport, persisted_uuid: uuid::Uuid) -> mp_sdk_core::SdkResult<()> {
use mp_sdk_core::im::group_operations::{GroupCreationStatus, NativeGroupOperations};
let scope = transport.envelope_sync_scope().ok_or_else(||
    mp_sdk_core::SdkError::AuthenticationError("verified Wire2 scope required".into()))?;
let handle = tokio::runtime::Handle::current();
let store = tokio::task::spawn_blocking(move ||
    NativeGroupOperations::open(&path, scope, handle)
).await.map_err(|_| mp_sdk_core::SdkError::StorageError("store worker failed".into()))??;
store.queue(persisted_uuid, "项目讨论", &[9007199254740994]).await?;
store.dispatch_next(transport).await?;
if let Some(GroupCreationStatus::Created(reference)) = store.status(persisted_uuid).await? {
    // 保存引用；按当前授权另查资料，UI 中的 i64 标识使用字符串。
    assert!(reference.id > 0);
}
# Ok(()) }
```

当前 SQLite/transport 集成测试位于 `sdk/core/tests/group_operations_storage.rs`。使用真实临时 SQLite，transport 替身仅模拟服务边界；它不能替代真实 Auth/网关、AppImSession 完整生命周期、IndexedDB 或浏览器群聊证明。

## 真实 Auth/WSS 原生验收

`sdk/core/examples/group_operations_native.rs` 和 `scripts/native-group-operations.integration.test.mjs` 已通过三账号实际 Auth/Noise/WSS 联验。探针在真实响应与本地保存之间注入一次确认丢失，随后替换 bearer 和存储 handle，验证原 UUID 返回同一群；实际数据库只有一个群和一条操作回执。三个账号分别读取当前群，完整双版本与 SQL 相同。故障位置明确为 RPC/存储边界，不称为加密帧丢包；完整 AppImSession 生命周期仍需另验。

本用例只运行显式指定的已编译探针，不自动运行 Cargo 或 WASM 构建。在空间预检通过、专用 PostgreSQL/Redis 已启动的本机夹具中，先以 `cargo build --offline --locked -p mp-sdk-core --no-default-features --features im,updates,request,rustls-tls --example group_operations_native` 构建。使用单任务、无增量和无 debug 信息的既有构建配置，并把探针复制为按摘要命名的独立可执行文件；不要覆盖其他任务的 pin。

复验入口为 `node --test web/apps/im/scripts/native-group-operations.integration.test.mjs`。环境提供 `IM_NATIVE_GROUP_PROBE_BIN`、`IM_LOCAL_SERVER_BIN`、`IM_LOCAL_GATEWAY_BIN`、`IM_LOCAL_MIGRATE_BIN` 的绝对路径，以及本机专用 `TEST_DATABASE_URL`、`MP_TEST_REDIS_URL`；沿用现有私聊夹具的依赖校验和临时库清理。输入凭据由夹具通过 stdin 交付，回执仅保留虚拟 ID、操作键、版本及计数。该用例复用浏览器进程夹具，不记为浏览器群 UI 已通过。

本地公开结果 `output/standalone-web-im/native-group-gateway-receipt.json`，源/构建/清理和范围回执 `openspec/changes/standalone-web-im/evidence/local-group-sdk-gateway.json`。示例编译和实际运行通过；其 Clippy 被旧 SDK 库的 never_loop 阻断，未宣称完整 lint 或覆盖率门禁通过。

## 原生稳定邀请

原生 `NativeGroupOperations::queue_invitation` 和 `AppImSession::queue_group_invitation` 接受同一逻辑操作的非零 UUID、正群 ID 和正目标用户 ID。保存请求字节后返回，后台在匹配的 Wire2 应用、账号和设备上等待真实回执。断线、未知确认和重开数据库复用原请求。使用原 UUID 更换目标、群或操作类型返回冲突。

```rust,no_run
# async fn example(im: &mp_sdk_core::im::app_runtime::AppImSession, operation: uuid::Uuid, group: i64, user: i64) -> mp_sdk_core::SdkResult<()> {
use mp_sdk_core::im::group_operations::GroupInvitationStatus;
im.queue_group_invitation(operation, group, user).await?;
if let Some(GroupInvitationStatus::Completed { changed, member_revision, .. }) =
    im.group_invitation_status(operation).await?
{
    // 这两个值来自首次邀请回执。要看当前名册，另行读取 current_group_view。
    let _ = (changed, member_revision);
}
# Ok(()) }
```

旧 SQLite 队列在打开时使用单个事务升级。没有操作类型的旧记录按建群派发，已有邀请的表保留原类型、序号、请求和回执。邀请确认需有匹配规范群引用和显式 changed、replayed、member_revision。明确拒绝保留公开码，临时失败或非法回执继续待确认。完整成员版本保留为 i64。含待确认邀请的数据库需使用识别邀请类型的 SDK 来恢复。当前原生邀请经真实 SQLite 和 SDK 的 RPC 边界夹具验收，独立 Auth/WSS 原生联验和 WASM/浏览器调用继续实施。

## 原生稳定移除和主动离群

`NativeGroupOperations::queue_removal` 与 `AppImSession::queue_group_removal` 接受非零稳定 UUID、正群 ID 和正目标用户 ID。主动离群可传当前账号的协议用户 ID，当前群主仍受服务端权限约束。请求在本地持久提交后由现有群队列派发，确认未知时保留原 UUID 和原 protobuf 字节。

```rust,no_run
# async fn example(im: &mp_sdk_core::im::app_runtime::AppImSession, operation: uuid::Uuid, group: i64, user: i64) -> mp_sdk_core::SdkResult<()> {
use mp_sdk_core::im::group_operations::GroupRemovalStatus;
im.queue_group_removal(operation, group, user).await?;
if let Some(GroupRemovalStatus::Completed { changed, member_revision, .. }) =
    im.group_removal_status(operation).await?
{
    // 这是原移除的结果。随后重新加入会改变当前名册，仍须以授权查询为准。
    let _ = (changed, member_revision);
}
# Ok(()) }
```

移除有独立的操作类型和状态查询，沿用账户、应用、设备和票据守卫。同键更换目标、群或操作类型返回冲突。回执须包含匹配的规范群引用、显式是否变更、重放标识及非负完整成员版本。明确拒绝保留公开码。临时失败或无效回执保留待确认记录。持久队列升级保留以前的创建及邀请记录；有待确认移除的数据库需使用识别该类型的 SDK。

复验命令为 `cargo test --offline --locked -p mp-sdk-core --features im,im-group,client-storage-sqlite --test group_operations_storage`。真实 SQLite 与 RPC 传输夹具覆盖了确认丢失、重开后同字节重放、回执终态及两个旧表格式升级。浏览器绑定及真实 Auth/WSS 的移除链路继续验收。

## 原生稳定角色变更

宿主先持久保存同一逻辑操作的非零 UUID。使用 `AppImSession::queue_group_role_change` 保存操作，`is_admin=true` 提升，`false` 撤销；两种动作使用不同操作 ID。后台沿用原应用、账号、设备和票据守卫发送 `messages.editChatAdmin`。

```rust
im.queue_group_role_change(operation, group_id, target_user, true).await?;
if let Some(GroupRoleStatus::Completed { changed, member_revision, .. }) =
    im.group_role_status(operation).await?
{
    // 两个字段来自首次提交的回执。界面通过 current_group_view 刷新当前角色。
    let _ = (changed, member_revision);
}
```

低层方法为 `NativeGroupOperations::queue_role_change` 和 `role_status`。保存操作后状态为 `Queued`。未知确认后保留原字节，同键变更动作、目标或群返回 409。确认成功需有 `result=true`、匹配群引用、显式 `changed` 和 `replayed`、非负完整成员版本。无效响应保留在队列中，按原键继续重试。

SQLite 版本 2 在一笔事务中保留旧队列顺序、请求、已确认结果及拒绝码。升级后的数据库需要支持新版队列的 SDK。完整特性编译下的原生队列合同 20/20，已验证升级、重开重放及无效确认处理。真实 Auth/WSS 和浏览器仍待验收。

## 普通群资料编辑

独立 Wire2 网关提供 `messages.editChatTitle` 和 `messages.editChatAbout`。群主，或具有 `change_info` 权限的当前管理员，可以更新名称和简介。名称去除首尾空白后须为 1–255 个 Unicode 字符，简介最多 512 个字符，清空简介传空字符串。两字段均拒绝 NUL。缺少权限返回 403，群或当前成员资格不可用返回 404。

Rust SDK 使用 `edit_basic_group_info(transport, group_id, GroupInfoEdit::Title(title))` 或 `GroupInfoEdit::About(about)`。浏览器使用已认证的 `MessagingClient`，群标识和版本均为完整十进制字符串。

```ts
const current = await messaging.getWire2BasicGroupRoster(groupId);
if (current.canEditInfo) {
  await messaging.editWire2BasicGroupInfo(current.groupId, 'title', '项目讨论');
  const updated = await messaging.getWire2BasicGroupRoster(current.groupId);
  renderGroupTitle(updated.title);
}
```

一次调用保存一个字段。相同规范值重复提交不分配新账户位置；确认不明时先读取当前值。并发修改同一字段按服务端提交顺序生效。成功提交只增加资料版本，并记入当前成员的账户状态，离线设备可补收。以上 Web 入口已接入绑定源码，真实网页提交须用新版 WASM 联验。

群成员面板在名单明确收回资料编辑权限时关闭当前编辑。临时读不到名单时，草稿保留到下一次授权复核。已提交的保存仍按名单回读核对，恢复权限后从当前服务端字段开始一次新的编辑。

## 普通群会话置顶

`messages.toggleDialogPin` 接受当前应用的普通群 `InputPeerChat`。当前成员可以设置自己的会话置顶。顺序与私聊共用，最近置顶的会话排在前面。对同一值重试保留顺序和账号 SEQ。离群会清除该成员的置顶，重新加入后可以重新设置。

原生客户端通过已认证的 `AccountSession` 调用 `set_basic_group_dialog_pin(group_id, true)`，并通过 `SdkApi::get_dialogs_page` 查看 `is_pinned` 和 `pinned_order`。网页客户端使用确认连接的 `MessagingClient`，将群 ID 保留为十进制字符串。对应 WASM 构建恢复后可使用以下入口。

```ts
await client.setWire2DialogPinned('chat:9007199254741099', true);
const page = await client.get_local_dialogs_page(0, 20, 0);
```

失去当前群权限时，写入返回 404，网页关闭不可用的会话。跨应用选择器返回 403。服务端只向同账号设备发布置顶状态。

## 普通群输入状态

已认证的普通群成员可通过 `messages.setTyping` 发送开始或取消。请求使用当前应用的 `InputPeerChat`，普通群支持全群输入状态。网关只向当前可读群消息的其他成员投递事件。

新版 WASM 的网页入口如下。

```ts
await client.setWire2Typing('chat:9007199254741099', true);
await client.setWire2Typing('chat:9007199254741099', false);
```

SDK 监听器收到群 `user_typing` 事件时，群 ID 和发起者 ID 以十进制字符串投影。事件走实时通知，PTS、QTS 和 SEQ 保持原值。网页逐个更新成员的短时提示，取消、到期、切走、断开或失去群权限时清除相应提示。
