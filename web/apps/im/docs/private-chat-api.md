# 私聊应用接口与接入示例

页面依赖 `src/chat/contracts.ts` 的 `PrivateMessagingPort`，由 `src/sdk/privateMessaging.ts` 适配公开 `MessagingClient`。`PrivateChatService` 管理当前已认证账号的视图引用、历史窗口和正在观察的发送结果；不持有 Host Key、不自行构造 RPC、不实现第二份发件箱。

## SDK 映射

| 应用接口 | 公开 SDK | 合同 |
|---|---|---|
| `verifyPeer(userId)` | `getImUserProfile(userId)` | 资料 ID 必须与请求一致，公开用户名为持久化 16 位值。 |
| `getDialogs(offset,limit)` | `get_local_dialogs_page(0,limit,offset)` | 只映射当前应用的 user 对话，保留真实未读、读位置和未经私聊筛选的 `nextOffset`。 |
| `getHistory(conversation,{before?,limit})` | `getHistory(...)` | 所有位置为十进制字符串；最多 50 条；保留同会话引用，完成后复核运行时。 |
| `createClientMessageId()` | UUIDv7 | 每次新提交只生成一次，SDK 持久化重试复用原 ID。 |
| `queueText(conversation,id,text)` | `queueWire2Text(...)` | 完成表示已持久化排队，不表示服务端已发送。 |
| `getDeliveryState(id)` | `getWire2OutboxStatus(id)` | `null`、`queued`、`sent` 或 `rejected`，不自行推断成功。 |
| `markRead(conversation,maxSequence)` | `markRead(...)` | 只有页面确实展示到结尾且浏览器可见时提交。 |
| `subscribeChanges(listener)` | `set_update_listener(...)` | 仅通知失效，协议载荷保留在适配器/SDK 内部。 |

用户搜索合同见 [用户搜索 API](user-discovery-api.md)。未知消息内容显示受控提示，消息文本由 React 转义，未接通的附件不冒充文本附件成功。

## 服务层示例

以下为当前 React 工作区使用的调用方式；`scope` 必须来自当前实例的 `getConfirmedImScope()`，`port` 来自当前实例适配器：

```ts
import { PrivateChatService } from '../src/chat/PrivateChatService';

const chats = new PrivateChatService(scope, port, () => `conv_${crypto.randomUUID()}`);
const unsubscribe = chats.subscribe(() => render(chats.getSnapshot()));
await chats.loadConversations();
if (chats.hasMoreConversations()) await chats.loadMoreConversations();
await chats.openUser(discovered.userId); // 再验证公开资料，再取最新历史
await chats.sendText('你好');            // 进入 SDK 持久队列
await chats.refreshDelivery();         // 更新 SDK 回执在当前页面的投影
const failed = chats.getFailedMessages();
// 用户点击“编辑重发”且当前草稿为空时调用 takeFailedMessage(failed[0].id)。
if (chats.canLoadOlder()) await chats.loadOlder();

unsubscribe();
chats.dispose(); // 退出账号/卸载时，丢弃所有延迟返回并清空可见资料
```

`selectedId` 是页面内 opaque 引用，不是协议会话键。UI 只把该引用交回 `selectConversation`；SDK 会话键、IM user ID 和服务端位置不会通过 Number 转换。

## 历史与生命周期

`loadOlder()` 使用首条消息的精确 `before` 位置，合并重复消息；同时请求复用同一 Promise。空旧页确认已到可见历史开头；失败保留原历史，用户可以重试。换会话和退出使旧请求失效。刷新从最新页向前补齐已加载范围，窗口版本变化时重读，避免覆盖同时完成的旧页。

`ImRuntime.subscribeConnectivity(scope, onChange)` 观察已登录工作区的 Wire2 连通状态，返回取消监听方法。订阅读取 SDK 当前确认的作用域。断开时当前会话与草稿仍可见，已读写入等到连接恢复后继续。SDK 原链路超过短暂恢复窗口时，使用已注册设备重新走 Auth。校验相同应用、账号和设备并完成 SDK 初次同步后，原消息端口接入新连接。运行时关闭后正在返回的恢复结果会被丢弃。

私聊工作区在消息区可见并到达会话末尾时调用 `PrivateMessagingPort.markRead(conversation, maxSequence)`。向上滚动和打开弹窗期间保留新消息的未读状态。关闭弹窗、回到末尾或重新显示页面后会重新检查。原服务端序号保持十进制字符串，同一会话已经在等待确认的位置只提交一次。 [已读时机回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-visible-read-receipts.json)

网页在 `queueText` 或 `queueTextReply` 的入队结果未知时，在发送会话显示「消息提交结果待确认」。直接选择「重试发送」会沿用原 UUIDv7、正文及回复目标。浏览器继续查询同一个耐久发件记录，后续草稿可以独立编辑。已知的入队前拒绝保留原草稿。 [文本提交恢复回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-text-submit-recovery.json)

```ts
const stop = runtime.subscribeConnectivity?.(scope, (online) => {
  showConnectionStatus(online ? '已连接' : '正在重连…');
});
// 结束工作区订阅时调用。
stop?.();
```

视图保存第一条可见消息的相对偏移，前插后调整滚动位置。等待旧页期间继续滚动时，以历史更新前最新的可见位置为准。到开头移除分页按钮前将焦点移至聊天记录区。切换会话回到最新首屏。收到新消息时，已经向上阅读的视图保留位置。

时间线按浏览器本地日历日期显示日期标题，供视觉浏览及辅助技术按标题导航。日期只分隔相邻消息，消息顺序仍由完整服务端序号决定。撤回占位保留原始日期，前插同一天的历史会与已显示部分共用日期标题。

用 Tab 从会话标题进入输入框跳转链接，可直接聚焦普通草稿或正在编辑的正文。桌面和登录页的列表跳转只移动焦点，保留通知链接中的消息定位。窄屏从聊天跳转到会话列表沿用返回流程。

队列在 SDK 的浏览器存储中按已认证账号/设备隔离。刷新清除页面登录态，重新登录同账号后 SDK 恢复队列；切换其他原生账号必须先正常退出。

独立网关暂时无法连接 PostgreSQL 时，已加载的私聊历史仍可查看。新提交的文本留在 SDK 发件箱，收到服务端回执后才显示为持久化消息。数据库恢复后由原队列重试，沿用原 UUID 和协议消息标识。 [数据库恢复回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-db-outage-recovery.json)

发送后，`PrivateChatService` 在当前会话保留一次页面内投影。SDK 返回明确的 `rejected` 后，原文和受控失败原因只在原会话显示；其他会话不会显示这条消息的待发或失败状态。点击“编辑重发”把正文取回空草稿，焦点移至输入框。只有再次提交才生成新 ID。已有草稿时保留该草稿。未确认的请求继续由 SDK 以原 ID 重试，原文的失败投影随页面关闭或账号退出清除。

普通群时间线用每条已确认消息的 `authorId` 查询公开资料。历史先显示，资料返回后补上发送者昵称。当前载入的同名作者另显示公开用户名，辅助技术可从消息行的描述读出发送者。查不到资料时保留通用标签和原消息。查询临时失败后，新消息或更早的历史到达时重新核对该作者。当前群视图复用成功结果及服务端明确返回的资料不可访问结果。切换会话或链路失效后的旧返回不会写入新界面。 [发送者恢复回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-group-author-recovery.json)

## 当前验证与边界

- 启动及退出合同见 [交互私聊验收入口](../README.md#交互私聊验收入口)。`start:acceptance` 启动完成后输出 JSON，`webOrigin` 为本轮浏览器地址，`accountCount` 为 3，`accountsFile` 指向本轮 0600 测试账号文件。自动化验收以本轮地址登录各自独立的上下文，Ctrl+C 触发回收。
- 前端服务及 UI 通过 `pnpm --filter @mp/im-web test` 验证分页合并、会话切换、迟到拒绝、草稿保护和键盘焦点。双引擎兼容脚本用 SDK 夹具验证了按 Enter 将拒绝原文取回草稿。
- 双账号历史与阅读锚点：`browser-dm.integration.test.mjs`，55 条消息跨 50 条首屏，并接收第 56 条消息。
- 同一个浏览器设备在断线和刷新后补齐完整序号，保留已打开会话和断线时草稿，恢复后继续收取实时消息。 [私聊重连回执](../../../../openspec/changes/standalone-web-im/evidence/local-private-reconnect.json)
- 真实确认丢失、刷新去重和跨账号队列隔离：`browser-outbox.integration.test.mjs`。只丢弃实际 WebSocket 帧；IndexedDB 只读检查元数据，不修改消息或伪造回执。
- PostgreSQL 故障用例只中断当前测试网关的数据库连接。Auth 和其他服务仍通过原路径访问各自的数据库。配置私聊验收环境并构建静态包后可运行下列命令，将 `MP_BROWSER_ENGINE` 设为 `webkit` 可复跑 Playwright WebKit。

```sh
MP_BROWSER_ENGINE=chromium node --test \
  --test-name-pattern='should retain confirmed history and retry an uncommitted send' \
  web/apps/im/scripts/browser-outbox.integration.test.mjs
```

同设备单活动标签及 Auth 撤销观察见 [标签协调](browser-session-coordination.md) 与 [身份宿主 API](auth-host-api.md)。单条失败后的真实多账号拒绝链路、回复发送、群和附件仍待验收。

## 接收端引用

`PrivateMessage.reply?: { authorId: string; randomId: string; quote?: { text: string; offset: number } }` 来自现有 SDK 历史字段。适配器拒绝跨会话目标、无效的完整消息键、孤立片段及负数或非安全整数 offset。片段由 React 按普通文本转义。原消息已加载时，引用直接将焦点移到原消息。原消息在页外时，`PrivateChatService.revealEarlierReply` 使用当前会话的授权历史及精确的 `before` 游标逐页查找，按作者和有符号随机标识匹配。取消或切换会话后忽略迟到的查询结果。定位成功时展示旧历史并保留普通草稿，用户可以返回最新记录。页外且无片段时显示「原消息内容暂不可用」，仍可发起查找。 [跨页回复验收回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-reply-history.json)

```ts
const page = await port.getHistory(conversation, { limit: 50 });
for (const message of page.messages) {
  if (message.reply) renderQuotedText(message.reply.quote?.text ?? page.messages.find(
    (target) => target.authorId === message.reply?.authorId && target.randomId === message.reply.randomId,
  )?.text ?? '原消息内容暂不可用');
}
```

适配器、React 组件和 390px Chromium 的键盘定位已验证。页外原消息使用现有占位文案，目标定位范围为当前已加载历史。

## 发送私聊回复

公开 SDK 源码提供 `queueWire2TextReply(conversation, clientMessageId, targetSequence, text)`。`targetSequence` 是原消息的完整正十进制会话序号。SDK 确认当前账号属于目标私聊，将回复关系和正文存入同一条耐久记录。重复提交沿用原 UUIDv7，变更回复目标视为不同内容。发送时网关按当前会话内的序号补齐原作者和消息键。

```ts
await client.queueWire2TextReply('dm:9007199254740993:9007199254740994',
  applicationMessageId, '9007199254741001', '收到');
```

网页通过该导出决定是否开放消息的回复按钮。引用条随会话草稿保存，点击取消或按 Escape 只移除引用，明确拒绝后可用「编辑重发」取回正文和原目标。当前生成包继续使用已有接收和跳转能力，浏览器发送需生成包含该导出的 SDK 后才能实测。

本机联验复用前述 Auth、WSS 和测试库配置。先构建原生探针，再将 `IM_NATIVE_REPLY_PROBE_BIN` 指向固定的可执行文件，运行下列测试。该默认路径用原生耐久发件箱发送，浏览器验收收到、跳转和已读。恢复 WASM 构建并获得新生成包后用 `IM_VERIFY_BROWSER_REPLY=1` 启用浏览器发送用例。

```sh
cargo build -p mp-sdk-core --features im,im-group,client-storage-sqlite,client-storage-redb --example private_reply_native
node --test web/apps/im/scripts/browser-private-reply.integration.test.mjs
```

## 发送普通群回复

同一个方法支持规范 `chat:<id>`。页面使用当前群消息的完整序号以及原会话草稿。群成员移除后立即失去回复权限，重新入群后服务端继续拒绝对离群期间消息的回复。若原消息仍可见，网关在同次提交中保存 `REPLY` 关系和正文。历史带回网关解析后的原作者和随机标识。

```ts
await client.queueWire2TextReply('chat:9007199254740993',
  applicationMessageId, '9007199254741017', '收到群里消息');
```

原生联验使用 `IM_NATIVE_GROUP_PROBE_BIN` 指定已编译的 `group_operations_native`，数据库、Auth 和网关配置沿用本地验收环境。浏览器直接发送需包含该绑定的新版 WASM。

```sh
node --test web/apps/im/scripts/native-group-reply.integration.test.mjs
```
