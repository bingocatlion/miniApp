# 独立 Web IM 设计

## Context

本地 tweb 使用 TypeScript、Solid 与 Vite。会话、消息、群组、媒体等管理器直接调用 Telegram 方法和数据类型。IM 基座采用 Wire2、独立宿主凭据与自己的消息同步。两端的方法名有重合，身份、更新游标和附件引用仍需按各自契约处理。

## Goals / Non-Goals

- 让用户在独立 Web 客户端实际操作 IM 基座，形成可迁移的集成范例和能力对照。
- 逐项覆盖基座可供浏览器使用的公开能力。Telegram 产品专属业务如机器人商店、支付和故事留在上游产品范围。供应商原生推送、物理 P2P 直连与 F5 原有真机验收对照。

## Decisions

### 选型与移植

| 路线 | 实际起点 | 接入代价 |
| --- | --- | --- |
| 整体 fork tweb | 已有消息列表、编辑器、会话、媒体查看与大量 UI 用例 | 身份接入、MTProto worker、更新模型、媒体引用和服务调用都需改造，继续维护 Solid 与上游 Telegram 功能分支 |
| Astryx + React，选择性移植 tweb | Astryx 的 Chat Layout、Chat Composer、Chat Message、Avatar、Dialog、File Input、Lightbox、Progress Bar | 自建与 IM 基座一致的会话及消息模型，按实际边界移植 tweb 辅助代码、交互和测试 |

采用第二条路线。用户确认允许直接移植。首选移植纯逻辑和可移植用例，包括输入框可视区调整、文件拖入与剪贴板、媒体查看器键盘焦点，及连续发消息的浏览器回归用例。候选入口为 tweb 的 `src/components/chat/inputEditor/selectionVisibility.ts`、`src/helpers/clipboard.ts`、`src/components/chat/dragAndDrop.ts`、`src/components/mediaViewer/viewerFocusTrap.ts` 和 `e2e/sendFlightApp.spec.ts`。按依赖逐个筛选函数，接入 React 和真实 SDK 数据。tweb 开源源码提供交互逻辑及测试来源，Astryx 提供页面组件。

本地 tweb 快照缺少 Git 元数据和根许可证文本。导入前记录上游对应提交或本地文件哈希及快照来源，核对官方许可证与文件声明。独立客户端按 GPL-3.0-only 管理，保留相关来源、修改说明、版权与第三方许可声明，并在分发时按适用条款提供对应源代码。单独固定客户端构建与分发边界，共享 SDK、协议与服务留在各自的原有交付单元。主题、标识和界面使用本项目设计，清除导入代码里的 Telegram 外部端点、账号配置及品牌资产。

参考 [Astryx 组件目录](https://astryx.atmeta.com/components)、[Astryx 上游仓库](https://github.com/meta/astryx)、[Astryx MIT 许可](https://github.com/meta/astryx/blob/main/LICENSE) 和 [tweb 上游仓库及 GPL 许可](https://github.com/morethanwords/tweb)。

### 应用与基座

```mermaid
flowchart LR
    UI["React / Astryx 聊天页面"] --> Client["Web IM 操作与状态"]
    Client --> SDK["IM Web SDK / WASM"]
    SDK --> Auth["认证与设备绑定"]
    SDK -->|Wire2| GW["独立 mp-im-gateway"]
    GW --> PG["IM PostgreSQL"]
    SDK -->|授权上传与下载| Files["文件协议宿主与对象存储"]
    GW --> Files
```

- Web 应用定义面向页面的会话、发送与附件操作。Web SDK 管理 Wire2 连接、能力、持久化发件箱和补拉；UI 根据真实状态展示送达。账号、租户、宿主与设备构成缓存作用域，服务端分配的 64 位标识保留字符串或 BigInt。
- 认证从可配置的现有身份提供方换取设备绑定凭据，按平台已确认的设备签名合同执行；本地账号种子和凭据运行时生成，静态包只包含公开配置。会话断线、授权失效及账号切换分别处理。
- 私聊使用 SDK 的 Wire2 v2 文本、历史、回执和补拉入口。群组、频道与媒体逐个核对网关注册、WASM 导出和浏览器合同；兼容方法与 v2 投影只有在实际有混读证据时才共同对外。
- 文件模块复用 `mp-im` 的文件协议及 `FileTransferHost`、`MultipartUploadHost` 授权边界。当前可核验的生产注册在兼容 `mp-server`；独立网关的真实附件闭环为交付项。需要补齐时通过 IM 的宿主装配现有存储能力，用独立网关及对象存储实际验收收件方访问。
- 内部操作、可公开下载与授权下载由基座校验；安全格式才在线上预览。附件字节、证书私钥和令牌从可导出日志及测试报告中剔除。

## Risks / Trade-offs

- Astryx 为 Beta，固定经过本地构建和键盘可访问性验证的版本。业务模型放在 UI 组件外，尽量使用正式公开组件。
- 仅核对 SDK 导出不足以确认群组、图片、文件可用。以独立网关有真实处理、收件人状态更新、历史一致和对象存储回读作为完整验收。
- 当前 Web/WASM P2P 标记为 relay-only。通话信令、浏览器媒体、Web Push 和推送深链分别登记真实状态，浏览器能力的结果用于本项目验收。
- 风险顺序是设备凭据与两端私聊、群投递与权限、附件对象访问，再扩展消息操作及浏览器能力。完成一阶段后提交该阶段实现、验证和任务快照。
