# 群资料共享存储接口（实施中）

共享层入口位于 `crates/mp-im/src/groups.rs`，启用 `mp-im/postgres`。原子创建现已通过 `with_postgres_envelope` 接入独立网关并登记到 RPC 策略目录；**尚未提供浏览器建群入口**，也不代表群消息和完整更新传播验收完成。

## 稳定操作回执（网关接线中）

```rust
pub fn create_group_once(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    operation_id: uuid::Uuid,
    title: &str,
    members: &[i64],
) -> Result<GroupCreationReceipt, GroupStorageError>;
```

客户端必须先持久保存非零操作 UUID，并在确认未知、刷新或重新连接后重用它。传输 request_id、设备 ID 和短期 Auth 会话 ID 都不是业务幂等键。当前共享函数的作用域为 `(tenant_id, app_id, creator_id, operation_id)`；同一规范化标题/成员集合返回原群，不重新分配成员 SEQ；同键不同输入返回 `GROUP_CREATE_REQUEST_CONFLICT`。规范化规则与资料创建一致：标题 trim，成员去重排序并含创建者。空 UUID 返回 `GROUP_CREATE_OPERATION_INVALID`。

IM 0140 新增 `ab_im.group_create_requests` 和群范围唯一索引，回执与群资料及全体成员状态在一笔事务提交。复合外键确保群属于回执的租户/应用，回执不会随软删除清除。完整作用域键的事务级 advisory lock 序列化同键并发重试；哈希碰撞只会多等待，真正查重始终使用全部作用域字段。数据库错误由外层事务完整回滚，调用方仍需等待最外层提交再展示成功或发布更新。

重放先验证当前网关 scope、宿主活动资料、群未删除、成员记录与未结束的 joined 区间；不可用统一返回 `GROUP_NOT_AVAILABLE`。回执只保存最初提交的请求结果，不代表当前群标题或成员视图。

```rust
let receipt = mp_im::groups::create_group_once(
    &mut connection, &gateway_verified_scope, persisted_operation_uuid,
    "项目讨论", &[bob_im_user_id, carol_im_user_id],
)?;
let group_id = receipt.group.id;
if !receipt.replayed {
    // 等最外层事务成功提交，再发布 receipt.updates。
}
// 重放时 updates 为空。用 group_id 获取当前已授权群视图，不重播旧角色快照。
```

原生重连、冲突、非法操作/会话、当前资格和并发合同已建立；存储检查点见 `openspec/changes/standalone-web-im/evidence/local-group-requests.json`。协议现已增加业务键和稳定群引用，下述控制器与独立网关装配已有原生合同；原生 SDK 耐久记录、AppImSession 入口及低层三账号真实 Auth/WSS 恢复联验见 [SDK 群操作 API](group-operations-sdk-api.md)，完整 AppImSession 生命周期仍待验收。WASM 构建已恢复，浏览器入口仍需以真实 Docker 场景回执确认完整群操作。旧连接建群 501 保持，不用客户端自动重建群来掩盖确认丢失。

### Wire2 控制器

`mp_im::protocol::group_create::create_chat_handler(pool, check_quota, publish)` 返回异步 `RpcHandler`，沿用 `ApiMessagesCreatechat` 方法 ID。请求扩展 `operation_id`（tag 100），响应扩展 `conversation`（tag 100）和可选 `replayed`（tag 101）；旧 `result` 字段保持原编号，新控制器仅返回规范群引用。新建返回 `replayed=false`，同键重放返回原引用和 `true`，不发布旧快照。

```rust
let handler = mp_im::protocol::group_create::create_chat_handler(
    pool,
    check_host_quota,
    |committed_state| publish_committed_state(committed_state),
);
rpc_server.register_handler(handler);
// 客户端先持久化 operation_id，再编码 MessagesCreateChatRequest 发出。
// 确认未知时使用相同标题、成员及 operation_id 重试。
```

只接受已协商 v2、服务器绑定的 AuthSessionScope，以及内存和持久同步基线。至少邀请一位其他用户；只接受同应用具体用户 ID 或 self，self 不计作受邀者。未知选择器、空成员和无效操作键返回 400，未实现 TTL 返回 501。同步基线缺失返回 428，不可用成员返回 404，重试内容冲突返回 409，存储失败返回 503；错误不带 SQL 私有诊断。旧连接保持 `CHAT_CREATION_ATOMICITY_PENDING`。

事务工作在 blocking worker，最终提交前观察到取消则整体回滚；COMMIT 已开始且成功后仍须释放连接并尝试向所有成员发布，即使请求确认已超时。发布失败保留建群成功及可恢复的账户状态，不把该结果重新解释为未创建。默认 RPC 时限 5 秒；只有同一稳定操作键能够解决超时后的结果不确定性。

`Wire2WebSocketGateway::with_postgres_envelope` 共用宿主配额和提交后发布回调，自动注册此控制器。适配后的 `UpdateMessage` 仅包含 `UpdateState.entry`，不占用消息 PTS/QTS 或容器 SEQ。独立进程的策略目录为该方法声明认证和写操作，经过既有限流与审计入口。`with_redis_envelope` 沿用同一装配，再使用真实部署提供的 `CacheClient` 和唯一节点 ID 发布；传输格式为既有 Realtime 通知，离线恢复以持久账户 SEQ 为准。编码单元合同、受限实库装配和真实 Redis 链路验收应分别看对应证据，不能互相替代。

### 当前资料与成员读取

```rust
pub fn read_group(
    conn: &mut diesel::PgConnection,
    scope: &mp_im::protocol::auth_scope::AuthSessionScope,
    group_id: i64,
) -> Result<mp_im::groups::CurrentGroup, mp_im::groups::GroupStorageError>;

let current = mp_im::groups::read_group(
    &mut connection, &gateway_verified_scope, receipt.group.id,
)?;
// 使用 current.title/about/revision/member_revision/members 展示当前资料。
// receipt.group 是原始操作结果，不能作为当前角色和成员资格缓存。
```

`CurrentGroup` 返回规范 ID、当前标题/简介/创建者、实际创建秒数、64 位资料和成员集合版本，以及按用户 ID 排序的 `CurrentGroupMember { user_id, role, admin_rights, banned_rights, inviter_id, joined_at_seconds }`。角色来自数据库受约束的 creator/admin/member 值；权利保持服务器原始掩码。时间和邀请者取数据库原值，读取不分配账户状态，不发布更新。

它在同一 PostgreSQL 语句快照内检查当前活跃宿主身份、当前参与者和未结束 joined 区间，再读取同租户/应用的未删除且未迁移群及当前名册。无群或无当前资格统一返回 `GROUP_NOT_AVAILABLE`；非法 AuthSessionScope 和不匹配应用归属在查询前拒绝。事务结束不保留租户 GUC；不能把此前成功建群或同 UUID 重放当作永久读资格。

公开查询现通过 `mp_im::protocol::group_read::get_full_chat_handler(pool)` 装配到独立网关，沿用 `messages.getFullChat`。只接受已协商 v2、服务器绑定身份及内存/持久双同步基线；异步读取上述单语句授权视图，作为认证只读方法经过网关策略，不触发写配额或发布。

```rust
let request = im_protocol::protocol::MessagesGetFullChatRequest { chat_id: group_id };
// 从绑定的 Wire2 runtime 发送请求；新 SDK 应保留完整响应，而非只读取旧 result。
let response: im_protocol::protocol::MessagesGetFullChatResponse = query(request).await?;
let metadata_revision = response.revision; // optional int64/tag100
let roster_revision = response.member_revision; // optional int64/tag101
// response.result/tag1 保留原 MessagesChatFull 结构。
```

两个扩展版本是当前群表的原始资料/成员计数器，与账户 SEQ、状态条目的资源 rev 各有作用域，不能直接比较或混用；SDK 投影必须显式选择对应版本。旧响应缺少字段为 None，与 Some(0) 区分。旧 int32 Chat.version/ChatParticipants.version 分别投影资料和名册计数器，溢出只在旧投影中饱和，新扩展不截断。SDK 不得用消息 PTS 或饱和值代替完整版本。摘要按实际调用者设置 creator 和管理员权限，成员角色、入群时间与邀请者使用共享兼容投影；未知邀请者沿用旧合同的创建者回退。

未同步返回 428；无效编码/非正 ID 返回 400；无群或失去资格统一返回 404/GROUP_NOT_AVAILABLE；存储不可用返回 503/GROUP_VIEW_UNAVAILABLE，不附 SQL 诊断。旧连接返回 501/GROUP_VIEW_V2_NOT_NEGOTIATED。SDK 群投影、角色修改及浏览器群查询仍待完成，WASM 构建已恢复。不能用多步兼容 `FullChatReadHost` 或初始 `MessagesChatFull` 快照代替当前授权读取。

### 基础群管理员角色

`mp_im::groups::set_group_admin_once` 接受已验证的调用者、持久非零操作 UUID、群 ID、目标 ID 和是否提升为管理员。只有当前群主可修改其他当前成员。提升授予邀请和移除普通成员权限，撤销清空管理员掩码。目标已有请求角色时返回当前名册版本及空更新，保留已有自定义权限。角色变更只推进名册版本和收件账户状态。

```rust
let receipt = mp_im::groups::set_group_admin_once(
    &mut connection, &gateway_verified_scope, persisted_operation_uuid,
    group_id, bob_im_user_id, true,
)?;
// 等最外层提交成功后发布 receipt.updates。
// 读取当前名册时调用 read_group，回执记录首次执行的版本。
```

回执使用同一个成员操作命名空间，UUID 与群、目标、提升或撤销绑定。跨设备重试仍要求当前群主资格，返回原 `changed` 和 `member_revision`，`updates` 为空。非法 ID 返回 `GROUP_ROLE_INVALID`，非群主或群主自身为目标返回 `GROUP_ROLE_FORBIDDEN`，目标不在名册返回 `GROUP_MEMBER_NOT_AVAILABLE`，同键不同输入返回 `GROUP_MEMBER_REQUEST_CONFLICT`。

独立网关通过 `with_postgres_envelope` 注册 `messages.editChatAdmin` 为认证写操作。请求保留 `chat_id`、`user_id`、`is_admin`，新增 `operation_id`（tag 100）。响应在 `result`（tag 1）为 true 时返回群引用（tag 100）、`replayed`（tag 101）、`changed`（tag 102）和原始完整 `member_revision`（tag 103）。同步前返回 428，格式错误返回 400，权限不足返回 403，无可用群或成员返回 404，稳定键冲突返回 409，存储异常返回 503。新操作成功提交后通过既有账户状态通道发布，重复请求和无变更操作不分配新状态。旧兼容入口仍按原合同返回不可用。

## 仅创建资料与成员状态

`create_group_with_state` 是供稳定操作事务组合的内部基础能力；网关接线应使用前面的 `create_group_once`，同时处理确认丢失后的重试：

```rust
pub fn create_group_with_state(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    title: &str,
    members: &[i64],
) -> Result<CreatedGroupWithState, GroupStorageError>;
```

返回 `CreatedGroupWithState { group, updates }`。`group` 是下述资料操作的结果，`updates` 按用户 ID 升序排列，每位去重成员各有一个 `GroupStateUpdate { app_id, user_id, entry }`。同一事务提交三张群表和全部收件者的 `im_state_counters`、`im_state_entries`；计数器逐账户加锁、SEQ 加一、实体数加一。任一状态写入或最终提交失败，群资料及已经推进的计数器也一起回滚。该基础函数不去重，不能因确认未知直接再次调用；重试使用稳定操作回执。

状态实体键为 `chat:<id>`，`removed=false`、初始资源版本 `rev=1`；`data` 是现有 `MessagesChatFull` 的 protobuf 二进制，含一个 Chat、完整 ChatParticipants 角色名册和原始创建时间。`Chat.creator` 只对创建者为 true。这里的群资源版本与收件者的账户 SEQ 不同，后续变更必须另行推进资源版本。`users` 为空，成员公开资料继续经当前宿主授权的查询获取；不附带密码、令牌或 Auth 内部记录。不会分配消息 PTS/QTS。

```rust
let created = mp_im::groups::create_group_with_state(
    &mut connection,
    &gateway_verified_scope,
    "项目讨论",
    &[bob_im_user_id, carol_im_user_id],
)?;
for update in &created.updates {
    let snapshot = <im_protocol::protocol::MessagesChatFull as prost::Message>::decode(
        update.entry.data.as_deref().expect("inline snapshot"),
    )?;
    // entry.seq 属于 update.user_id；snapshot 包含相同群及按收件者区分的创建者标记。
    // 只有最外层事务提交成功后，网关才可将 entry 发布为 UpdateState。
}
```

当前原生合同已经用正式 `read_account_state` 为三名成员补拉同一快照，并验证大于 i32 的 SEQ、并发分配、跨租户/应用、外层回滚及 SQL/COMMIT 故障。该函数不自行发布消息；RPC 调用方等待最终提交后发布，SDK 群视图投影和在线浏览器传播仍待完成，旧连接保护保持。持久状态回执见 `openspec/changes/standalone-web-im/evidence/local-group-state.json`。

## 仅资料操作

```rust
pub fn create_group(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    title: &str,
    members: &[i64],
) -> Result<CreatedGroup, GroupStorageError>;
```

`scope` 来自网关已验证的租户、应用和创建者。存储层仍复核应用属于该租户，以及创建者和每位初始成员在当前活跃应用内可见；不能从浏览器请求取用户 ID 当作创建者。

标题先去除首尾空白，长度为 1–255 个 Unicode 字符，不接受 NUL。初始成员和创建者一起去重排序，用户 ID 必须为正、总人数最多 200。ID 全程使用 i64；浏览器后续接线须保持十进制字符串或 BigInt。

同一租户事务写入现有 `ab_im.chats`、`ab_im.chat_participants` 和 `ab_im.group_member_period`：创建者恰好一位，其余为普通成员，初始成员历史从当前新群的 0 位置开始，初始成员集合版本为 1。角色和应用范围使用显式字段，不使用全局默认 app。

返回 `CreatedGroup { id, title, members }`。调用方只能在最终事务提交成功后发布更新或展示成功；若在外层事务中调用，该外层事务仍拥有最终提交责任。发生错误应整体回滚，不将群创建和成员加入拆成多次仓储调用。

资料操作本身不写账户状态，也不去重。网关使用上面的 `create_group_once`，使群可恢复发现与未知结果重试一致。当前未解除旧连接建群 501 或 retired-method 保护；客户端稳定业务键、成员角色操作、SDK 投影、v2 `chat:<id>` 会话模型、WASM 和三账号浏览器验证完成后才可开放产品入口。

错误类型独立于消息信封：`GroupStorageError::Validation` 表示参数或授权范围不成立，`Database` 表示 SQL/提交失败。成员不可用返回统一 `GROUP_MEMBER_NOT_AVAILABLE`，不区分另一租户、另一应用、停用或未知用户。网关接线时应映射受控 RPC 错误，不能向浏览器直接返回数据库错误详情。

依赖保持 `groups → tenancy / mp_kernel / Diesel`，不反向依赖消息信封存储或 Web。调用示例：

```rust
let created = mp_im::groups::create_group(
    &mut connection,
    &gateway_verified_scope,
    "项目讨论",
    &[bob_im_user_id, carol_im_user_id],
)?;
// 在最终事务提交后，后续 RPC 装配才可发布群更新。
// 规范会话引用为 format!("chat:{}", created.id)。
```

## 本机合同

先以当前源码构建 `group_creation_postgres_contract`，将确切测试二进制路径放入 `IM_GROUP_CONTRACT_BIN`。它与正式迁移工具均采用固定副本，数据库只允许本任务带标签的 loopback 容器：

迁移工具必须以包含 IM 0140 的当前源码和 `im` feature 构建。既有浏览器检查点的旧固定工具仅嵌入 198 文件，不能用于新增操作回执合同；本阶段本机独立副本 `/Users/mac/.codex/worktrees/standalone-web-im/runtime/bin/mp-migrate-group-requests` 嵌入 200 文件，具体摘要保存在回执中。

```sh
export IM_LOCAL_MIGRATE_BIN=/absolute/path/to/pinned/mp-migrate
export IM_GROUP_CONTRACT_BIN=/absolute/path/to/group_creation_postgres_contract
export TEST_DATABASE_URL=postgres://postgres:mp_test_only@127.0.0.1:65405/mp_platform
node --test web/apps/im/scripts/group-storage.integration.test.mjs
```

夹具新建 `web_im_group_*` 数据库、正式迁移 core/im、创建两个租户和多个应用的虚拟用户，并在受限 `ab_im_app` 下运行存储合同。结束删除自有数据库；不修改已有业务数据库或容器。构建/空间注意事项见任务研发记录；WASM 构建已按用户授权恢复。

合同目前覆盖：正常创建与大整数 ID、成员可见性、标题非法输入、人数/用户 ID 非法输入、255 字符/200 人的上限、调用者作用域、连接跨应用与租户复用、三条写入分别失败，以及延迟到 COMMIT 的约束失败。故障通过实际 PostgreSQL 触发器注入，断言三张表的行数不增加，不伪造事务结果。

## 基本群直接邀请

共享 PostgreSQL API `mp_im::groups::invite_group_member` 接收经过网关认证的 `AuthSessionScope`、正 i64 群 ID 和目标用户 ID。创建者和持有 invite_users 权限的管理员可以邀请同宿主的有效用户。目标的最近成员区间为封禁状态时拒绝。已有有效成员的重复邀请返回空更新，群达到人数上限时拒绝新增成员。

```rust,no_run
# fn example(conn: &mut diesel::PgConnection, scope: &mp_kernel::im_session::AuthSessionScope, group_id: i64, invited_user: i64) -> Result<(), mp_im::groups::GroupStorageError> {
let committed = mp_im::groups::invite_group_member(conn, scope, group_id, invited_user)?;
// 调用方若持有外层事务，在该事务提交后再发布这些账户更新。
# let _ = committed;
# Ok(()) }
```

结果是每个当前成员新的账户状态，按用户 ID 排序。写入包含当前名册和成员版本，既有群实体的状态覆盖旧快照并前移 SEQ，新增的群实体计入账户状态总数。资料版本和群消息 PTS 不随邀请变化。当前群读与状态快照共用同一角色及邀请者投影。

该接口用于共享存储层。独立网关使用下节的跨连接稳定回执入口。同一群消息 PTS 上的重入通过 IM 0142 的成员区间序号保存历史。


### 持久邀请回执

共享存储入口 `invite_group_member_once(conn, scope, operation_id, group_id, target)` 使用经过认证的调用者和非零 UUID。第一次操作会在群事务内保存 `changed`、`member_revision` 和本次新生成的账户状态。同一 UUID 与同一输入重放时保留原结果，`replayed` 为 true、`updates` 为空。若调用者已失去群邀请权限，拒绝重放。相同 UUID 指向其他群或用户且原群仍授权时，返回 GROUP_MEMBER_REQUEST_CONFLICT。

```rust,no_run
# fn sample(conn: &mut diesel::PgConnection, scope: &mp_kernel::im_session::AuthSessionScope, operation: uuid::Uuid, group_id: i64, target: i64) -> Result<(), mp_im::groups::GroupStorageError> {
let receipt = mp_im::groups::invite_group_member_once(conn, scope, operation, group_id, target)?;
// 若调用方持有外层事务，待最终提交后发布 receipt.updates。
# let _ = receipt;
# Ok(()) }
```

真实受限 PostgreSQL 上，第一次成功后由测试 SQL 移除成员并推进版本。换连接重放返回旧提交版本，对当前名册及账户状态无副作用。SDK 应用独立当前群 API 确认现时资格。下节说明独立网关入口及当前联验的范围。


### 独立网关邀请 API

`messages.addChatUser` 在独立网关要求协商 Wire2 v2、授权身份和已完成的双同步基线。客户端以当前应用内的 `InputUser` 选择邀请对象，`fwd_limit` 只能为 0。为每次逻辑操作生成一个非零 UUID，保存在待确认请求中。确认未知时重用相同的输入和 UUID。

响应增量包括 `conversation`（tag 100）、`replayed`（101）、`changed`（102）及 `member_revision`（103）。`member_revision` 是首次提交版本，传入 JavaScript 时保持十进制字符串。请求的 `operation_id` 使用 tag 100。旧 tag 1–3 保持原义。兼容宿主的旧邀请路径仍按既有合同运行。

- 400 表示请求、选择器或操作键无效。
- 403 表示当前成员缺少邀请权限。
- 404 表示当前群或目标不可用。
- 409 表示同键更换输入或群容量已达上限。
- 428 表示需要先补齐同步基线。
- 503 表示存储或执行失败，响应不包含 SQL 细节。

网关在提交完成且归还连接后发布账户状态。发布失败时已提交回执仍有效，成员通过 SEQ 补拉。Noise 与真实 PostgreSQL 的装配验收覆盖调用、原回执、三名成员提交后发布和准入边界。原生 SDK 的耐久邀请入口见 [SDK 群操作 API](group-operations-sdk-api.md)，浏览器邀请与完整 Auth/WSS 邀请继续验收。

## 基本群移除和主动离群

`mp_im::groups::remove_group_member_once` 接收网关验证后的调用者、持久化的非零操作 UUID、群 ID 和目标用户 ID。创建者可移除其他成员。管理员须拥有 `ban_users` 权限位，且目标必须为普通成员。普通成员及管理员可以主动离群。创建者的成员资格受保护。移除将当前成员区间标为 `left`，其结束位置取群当前消息 PTS。

```rust,no_run
# fn example(conn: &mut diesel::PgConnection, scope: &mp_kernel::im_session::AuthSessionScope, operation: uuid::Uuid, group_id: i64, target: i64) -> Result<(), mp_im::groups::GroupStorageError> {
let receipt = mp_im::groups::remove_group_member_once(conn, scope, operation, group_id, target)?;
// 主动离群时传 scope.user_id。收到未知结果后重用原 UUID 和输入。
// 最外层事务提交后发布 receipt.updates。
# let _ = receipt;
# Ok(()) }
```

同一事务删除当前参与者、推进成员版本和账户 SEQ，向仍在群的成员写入新名册，为离群成员写入没有载荷的 `removed=true` 状态。状态条目或最终提交失败时，名册、区间、账户计数器和操作回执一起回滚。同一消息 PTS 可重新邀请开立新区间。

原请求重放时返回首次提交的 `changed` 和 `member_revision` 及空更新。重新加入的成员保留当前资格。重放他人移除要验证调用者现有权限；主动离群回执允许原调用者在群和宿主账号仍有效时取回。已授权原群中的同键更改动作、群或用户返回 `GROUP_MEMBER_REQUEST_CONFLICT`。共享储存实库合同见 `openspec/changes/standalone-web-im/evidence/local-group-member-removal.json`。

### 独立网关移除 API

`messages.deleteChatUser` 已进入独立网关的认证写方法目录。请求保留 `revoke_history`、`chat_id` 和 `user_id`，扩展 tag 100 `operation_id`。目标使用同应用明确 `InputUser`，主动离群使用 `InputUserSelf`。客户端先持久化操作 UUID，确认未知时重用相同的请求。

```rust
let request = MessagesDeleteChatUserRequest {
    revoke_history: None,
    chat_id: group_id,
    user_id: Some(scoped_input_user),
    operation_id: Some(persisted_operation_uuid.to_string()),
};
```

新服务响应沿用邀请的 tag 100 至 103，包含 Chat 引用、`replayed`、`changed` 和完整的 `member_revision`。响应保留原 tag 1，旧 SDK 辅助方法仍消费其兼容宿主回包。非法目标或 `revoke_history=true` 返回 400，权限缺失返回 403，群或成员不可用返回 404，同键变更返回 409，未同步返回 428，存储异常返回 503。未协商 v2 时返回 501。

装配测试用已绑定的 Noise 身份调用真实受限 PostgreSQL，核对提交后通知及重放。原生耐久移除队列、真实 Auth/WSS 和浏览器入口继续实施。

同位置区间迁移还可以独立复验。以下命令使用只包含 0141 及之前迁移的正式工具，临时创建和删除完全隔离的 PostgreSQL 17 实例。

```sh
python3 scripts/migrate/group-member-period-contract.py \
  --base-migrate /absolute/path/to/0141/mp-migrate \
  --postgres-bin /absolute/path/to/postgres17/bin
```

## 普通群消息历史

Wire2 完成同步后可使用规范普通群引用调用 `messages.getHistory`。完整 `conv_seq` 用于分页。`before_conv_seq`、`after_conv_seq` 和 `around_conv_seq` 任选其一，全部省略时读取最新页。

```rust
let request = im_protocol::protocol::MessagesGetHistoryRequest {
    conversation: Some(im_protocol::protocol::ConversationRef {
        kind: im_protocol::protocol::ConversationKind::Chat as i32,
        id: group_id,
        ..Default::default()
    }),
    before_conv_seq: oldest_visible_sequence,
    limit: 50,
    ..Default::default()
};
```

群资格、离群间隙过滤、可见页头与消息来自同一快照。无当前群资格返回 404 `GROUP_HISTORY_NOT_AVAILABLE`。仍有群资格且没有可见消息时返回空页，页头为 0。重新入群可以看到前后两段合法成员区间。没有被授权的消息不计入分页条数。群消息写入和浏览器群会话仍待接入。

## 普通群消息发送

`messages.send` 接收已完成同步的 Wire2 连接。普通群消息信封使用 `ConversationRef { kind: Chat, id: group_id }`，`user_lo` 与 `user_hi` 均为 0。请求中的每条消息使用同一群引用和稳定的非零 `random_id`。同一批请求在确认未知时按原内容重试。

```rust
let reference = ConversationRef {
    kind: ConversationKind::Chat as i32,
    id: group_id,
    ..Default::default()
};
// 将 reference 写入 PLAIN 信封的 conversation，并随 messages.send 提交。
```

群的当前资格、有效接收者以及发送限制在持有群锁时确认。事务一并推进群 PTS、群会话序号和各接收者账户 PTS，保存消息、回执与会话状态。提交完成后发布本次更新，原请求重放只返回原回执。同键异参返回 409，群不可用或已失去当前群资格返回 404，发送受限返回 403。群回复的目标须属于发送者可见的成员区间。

账户补拉要复核当前资格和原消息范围。若页面含失去授权的群消息，返回已有的差量重建结果。当前已验证受限数据库与独立网关装配；浏览器端现有生成包仍需群消息解码及群会话接线。

## 新设备发现已有群

协商 Wire2 信封并建立首次账户基线后，SDK 调用现有 `messages.getDialogs`。请求的 `include_basic_groups` 为真时，在同一分页中返回当前成员的普通群引用。翻页复用原请求选项和服务端的 `next_cursor`。

```json
{ "limit": 20, "include_basic_groups": true, "cursor": "" }
```

普通群项为 `CHAT` 类型。发现项携带完整群 ID、群创建时间和资料 revision。历史正文和未读状态使用各自的授权视图。群续页标记绑定请求账号和应用，受限查询核对当前活动宿主用户、群名册和开放成员区间。新 SDK 应用快照时独立保存类型化会话，并以当前网关授权查询群资料和历史。旧请求省略此字段时仍读取原有私聊页。
