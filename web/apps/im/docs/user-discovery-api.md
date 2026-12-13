# 用户名和用户搜索

用户登录标识继续使用现有 Auth 合同。`mp_auth.mp_user.username` 是独立的公开查找标识：用户入库时自动分配 16 位小写英文字母和数字，至少包含一位字母和数字，数据库保证唯一。迁移会给已有终端用户补齐；更新昵称、登录和重复账号种子不会重置用户名。

分配由数据库触发器执行，不在浏览器生成。随机字节来自 UUID v4，跳过固定版本/variant 字节，以拒绝采样映射到 36 字符表。候选名称使用事务级锁和全局唯一约束处理碰撞。默认权限不公开触发器函数。

首次回填先建立可空唯一索引；原子迁移中的表排他锁已经隔离写入，不再为每个旧用户持有一个候选锁，避免大表耗尽共享锁。2 万名既有用户的原子回填有实库回归。

## 公开 WASM 接口

```ts
interface ImPublicUser {
  userId: string; // 原始 i64 的十进制字符串
  username: string | null;
  displayName: string;
  presence?: { state: 'online'; expiresAt: number } | { state: 'offline' };
}

const scope = await client.getConfirmedImScope();
if (scope) {
  const me = await client.getImUserProfile(scope.userId);
  const online = me.presence?.state === 'online' && me.presence.expiresAt > Date.now();
  const results = await client.searchImUsers('用户名或昵称', 20);
}
```

两个入口只使用调用实例自己的已确认连接。未配置、已断开或从未连接的实例返回 `NotReady`，不从其他实例继承身份。用户名和昵称是公开展示字段，邮箱、手机号和密码材料不进入该投影。调用方必须保留字符串 ID。

搜索查询去首尾空白后为 3–64 个 Unicode 码点，结果上限为 1–20。关键词按字面匹配用户名或昵称，大小写不敏感，百分号和下划线不作为通配符。服务端通过 `contacts.search` 及当前连接的租户/应用范围执行查询；选择结果后再通过 `users.getFullUser` 确认精确身份。

精确资料接口可返回 `presence`。`online` 携带毫秒到期时间，`offline` 表示网关完整观察到没有在线收件连接。缺失、到期或本地断开时，在线状态未知。目录搜索仍只返回展示资料。此字段需使用包含该投影的新生成包。

## 网关和数据库

- `PostgresContactsSearchHandler` 注册到独立网关的认证 RPC manifest；同时从旧接口禁用表移除该已实现方法。
- `mp_im.search_protocol_users` 和 `read_protocol_user_identity` 复用现有活跃用户资料可见性规则，只授权 `ab_im_app` 执行。
- Core 0057 增加用户名；IM 0138 增加受限搜索和资料投影。服务启动前使用正式 `mp-migrate up --set core,im`。
- Core 0058 留存 native 用户加入宿主的关系，由设备绑定触发器维护，Auth 角色不能直接写表；IM 0139 以持久成员关系判断资料及私聊收件者权限。退出只撤销设备授权，不让联系人消失；用户、租户或宿主停用仍按原有状态过滤。
- 网页邮箱注册已与现有 Auth 合同联验。新注册账号自动获得用户名，复登保持同名，并可由另一账号搜索。 [网页注册回执](../../../../openspec/changes/standalone-web-im/evidence/local-browser-registration.json)

## 网页交互

侧栏显示「我的用户名」。侧栏输入先筛选已加载的会话，点击「搜索用户」或按 Enter 后以同一关键词打开「新建会话」。输入法结束组字后 Enter 才提交，取消返回原筛选。也可从「新建会话」按钮直接进入用户搜索。

完整的 `@用户名` 可直接粘贴到目录搜索框。网页按用户名合同识别显示前缀，只把后面的 16 位用户名交给 SDK。搜索框保留显示前缀和大小写，其他以 `@` 开头的昵称继续按字面提交。 [公开用户名搜索回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-displayed-username-search.json)

搜索结果显示公开昵称和用户名。屏幕阅读器可读取每个结果的公开用户名，便于区分同名用户。侧栏和弹窗均在组字结束后才提交。选择结果后，会话服务保留完整十进制用户 ID，使用当前账号的 SDK 再次核对公开资料，然后打开会话并清除侧栏筛选。编辑查询或关闭弹窗后忽略过期结果。草稿按当前账号内的会话保留，退出时随组件销毁。

搜索完成后，输入框和结果按钮支持 ↑、↓ 移动焦点。输入框的 ↓ 和 ↑ 分别进入首个和末个结果，越过首尾后回到输入框。结果按钮沿用原生 Enter 激活及 Tab 顺序。输入法组字和带修饰键的方向键保留浏览器行为。

在弹窗提交搜索后，焦点回到搜索框。联系人搜索状态提示进行中、无结果或结果数量。等待时可修改搜索词并立即提交新查询，同一等待中的查询只提交一次，迟到的旧结果会被忽略。

打开前的资料核验若明确返回联系人不可访问，弹窗移除这条结果，并把焦点还给原查询框。其他同名结果和原搜索词可继续使用。 [联系人结果失权回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-contact-search-revocation.json)

等待资料或历史时可按 Escape 或点「取消」。弹窗立即关闭并把焦点还给入口。迟到的结果不会打开会话，原筛选、聊天内容和未发送草稿保留。取消只影响本次打开会话，随后可以重新选择联系人。

Wire2 在查询期间换到已核验的新连接时，网页在新连接上重查一次。搜索词留在原地，会话使用新连接的公开资料与授权结果。 [读取重连回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-replaced-link-reads.json)

创建群聊和邀请成员也使用同一套查询校验与方向键导航。输入框保留原输入，提交时去首尾空白并按 Unicode 码点判断长度。公开用户名随同名结果及群成员操作目标显示。

数据库回归命令：

```sh
TEST_DATABASE_URL=postgres://postgres:mp_test_only@127.0.0.1:65405/mp_platform \
  node --test web/apps/im/scripts/username-schema.integration.test.mjs
```

测试要求专用带 `mp.test-env=1` 标签的回环 PostgreSQL，核对 URL 端口与容器端口一致，每个用例建立并删除自己的数据库。DDL 合同直接应用候选 SQL；真实服务联验使用正式迁移工具记录版本。

配置私聊验收入口的本地 Auth、网关、迁移和测试库环境后，可从工作树根目录复跑联系人取消。运行命令前用 `pnpm --filter @mp/im-web build` 更新静态目录。将 `MP_BROWSER_ENGINE` 设为 `webkit` 可复跑 Playwright WebKit。

```sh
MP_BROWSER_ENGINE=chromium node --test \
  --test-name-pattern='should cancel a pending contact selection' \
  web/apps/im/scripts/browser-dm.integration.test.mjs
```
