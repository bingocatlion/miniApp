# IM 协议说明文档（中文）

- 生成时间：`2026-03-09 05:42:23`
- 协议目录：`im-protocol/proto`
- 覆盖文件：`base.proto`、`api.proto`、`types.proto`

## 1. 协议分层与职责

本项目协议采用三层模型：

1. `base.proto`：基础通信层，负责连接、握手、心跳、消息容器。
2. `api.proto`：业务 API 层，负责请求/响应消息与方法编号。
3. `types.proto`：类型层，负责 API 与更新机制复用的数据结构。

该分层采用“请求 + 更新”模型，便于实现 `updates` 同步与推送。

## 2. 文件规模统计

| 文件 | 行数 | 顶层定义数(message/enum/service/oneof) | 字段数 | 枚举值数 |
|---|---:|---:|---:|---:|
| `base.proto` | 184 | 15 | 67 | 8 |
| `api.proto` | 7516 | 1079 | 2075 | 540 |
| `types.proto` | 16825 | 2211 | 5265 | 1363 |

## 3. base.proto（基础通信层）

### 3.1 核心消息

| 名称 | 说明 | 位置 |
|---|---|---:|
| `DeviceInfo` | 基础通信层消息结构定义 | 15 |
| `ECDHClientHello` | 基础通信层消息结构定义 | 56 |
| `ECDHServerHello` | 基础通信层消息结构定义 | 66 |
| `ECDHClientRetry` | 基础通信层消息结构定义 | 80 |
| `ECDHClientVerify` | 基础通信层消息结构定义 | 87 |
| `ReauthRequired` | 基础通信层消息结构定义 | 94 |
| `ECDHKeyExchange` | 基础通信层消息结构定义 | 101 |
| `EncryptionKey` | 基础通信层消息结构定义 | 108 |
| `Ping` | 基础通信层消息结构定义 | 117 |
| `Pong` | 基础通信层消息结构定义 | 123 |
| `MessageContainer` | 基础通信层消息结构定义 | 136 |
| `Message` | 基础通信层消息结构定义 | 157 |

### 3.2 核心枚举

| 名称 | 说明 | 位置 |
|---|---|---:|
| `HandshakeStatus` | 基础通信层枚举定义 | 47 |
| `CompressionType` | 基础通信层枚举定义 | 129 |

### 3.3 典型链路

1. 设备握手：`ECDHClientHello -> ECDHServerHello -> ECDHClientVerify`。
2. 业务调用：`MessageContainer.messages[].api_request`。
3. 服务推送：`MessageContainer.messages[].uk_updates`。

## 4. api.proto（业务 API 层）

### 4.1 统一调用框架

- 请求封装：`ApiRequest`
- 响应封装：`ApiResponse`
- 错误结构：`ApiError`

### 4.2 请求/响应消息统计

- `*Request` 消息数量：**538**
- `*Response` 消息数量：**538**

### 4.3 ApiMethodId 方法域统计

| 方法域 | 数量 |
|---|---:|
| `MESSAGES` | 237 |
| `CHANNELS` | 59 |
| `ACCOUNT` | 39 |
| `AUTH` | 30 |
| `BOTS` | 30 |
| `CONTACTS` | 28 |
| `HELP` | 25 |
| `FILE` | 13 |
| `CHATLISTS` | 11 |
| `STICKERS` | 11 |
| `UPLOAD` | 8 |
| `MATCHMAKING` | 7 |
| `USERS` | 7 |
| `LANGPACK` | 5 |
| `PHOTOS` | 5 |
| `CHAT` | 4 |
| `FEED` | 4 |
| `UPDATES` | 3 |
| `FOLDERS` | 1 |
| `METHOD` | 1 |
| `UK` | 1 |

说明：方法域来自 `API_<DOMAIN>_<METHOD>` 命名约定，例如 `API_MESSAGES_SENDMESSAGE`。

## 5. types.proto（类型层）

`types.proto` 承载了 UK 构造器、实体类型、更新类型、Peer/Chat/User/Message 等通用模型。

### 5.1 类型名前缀分布（Top 30）

| 前缀 | 定义数(message+enum) |
|---|---:|
| `Input` | 243 |
| `Update` | 154 |
| `Messages` | 149 |
| `Message` | 135 |
| `Channel` | 81 |
| `Help` | 51 |
| `Page` | 46 |
| `Secure` | 42 |
| `Bot` | 40 |
| `Chat` | 39 |
| `Auth` | 37 |
| `Privacy` | 28 |
| `Account` | 21 |
| `Contacts` | 21 |
| `Peer` | 21 |
| `Send` | 21 |
| `Star` | 21 |
| `Business` | 20 |
| `Emoji` | 20 |
| `Web` | 19 |
| `Keyboard` | 18 |
| `Phone` | 18 |
| `Text` | 18 |
| `Attach` | 17 |
| `User` | 15 |
| `Top` | 14 |
| `Updates` | 14 |
| `Channels` | 13 |
| `Dialog` | 12 |
| `Document` | 12 |

### 5.2 更新机制（Updates）

- 客户端通过 `updates` 相关类型消费服务端事件。
- 配合 `api.proto` 中请求响应，可实现“拉取差量 + 推送增量”的同步模型。
- 设计目标为“拉取 + 推送”双通道一致，适配在线/离线场景。

### 5.3 P2P 协议分组

P2P 协议分组用于 SDK 内置 P2P 聊天服务器，不替代普通 IM 协议。它只补充 P2P route、设备级 peer、mailbox、同步空间、文件 manifest 和 WebRTC 信令所需的跨端类型。

核心共享类型：

- `P2pDevicePeer`：设备级 peer，身份由 `app_id + account_id + device_id + endpoint_id` 组成。
- `P2pEndpointInfo`：P2P endpoint、relay、ticket 和 Web relay-only 能力描述。
- `P2pTransportEnvelope`：P2P 传输 envelope，只承载密文和投递元数据。
- `P2pMailboxItem`：Backend mailbox 暂存 item，只保存密文、目标设备、TTL、大小和 trace id。
- `P2pSyncSpace` / `P2pSyncItem`：同账号跨设备同步空间。
- `P2pClipboardPayload`：剪贴板内容的加密前类型描述，传输前必须进入 E2EE。
- `P2pFileSyncManifest`：P2P 文件 manifest，大文件内容不进入消息主体。
- `P2pCallSignal`：WebRTC SDP / ICE / 控制信令的端到端加密载体。

新增 Updates：

- `UpdateP2pPeerOnline` / `UpdateP2pPeerOffline`：P2P 设备可达性变化。
- `UpdateP2pEncryptedMessage`：P2P 收到的加密 envelope。
- `UpdateP2pDeliveryAck`：设备级投递确认。
- `UpdateP2pFileProgress`：文件传输进度。
- `UpdateP2pSyncItemChanged`：同步空间 item 变化。
- `UpdateP2pMailboxSynced`：mailbox 同步结果。
- `UpdateP2pCallState` / `UpdateP2pCallSignal`：P2P WebRTC 通话状态和信令。

设计约束：

1. P2P payload 必须使用 `uk-sdk-crypto` 做端到端加密后再进入 `P2pTransportEnvelope`。
2. `P2pRouteValue` 只描述 direct、relay、mailbox、TURN 等 route，不改变业务消息模型。
3. mailbox pull 不能立即删除，必须由 SDK 解密并写入本地后调用 `p2p.mailboxAckDelete`。
4. Web/WASM 节点按 relay-only 能力处理，不承诺 UDP 直连、洞穿和 LAN discovery。

## 6. 中文注释规范（本次已补齐）

本次在三份 proto 中补齐了中文注释，覆盖范围包括：

1. 顶层定义：`message / enum / service / oneof`。
2. 未注释字段：补充中文字段说明。
3. 少量未注释枚举值：补充中文说明。

建议后续新增协议时遵循：

1. 先写“中文业务语义”，再给字段命名。
2. 统一在字段后保留中文注释，描述业务含义而非类型本身。
3. 对跨层复用字段明确来源（API 请求、UK 构造器、更新事件）。
