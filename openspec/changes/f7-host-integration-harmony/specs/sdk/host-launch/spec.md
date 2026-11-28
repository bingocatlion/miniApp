# Spec Delta

## Purpose

定义宿主经 mp-sdk 启动小程序的客户端行为：设备登记、清单令牌 `mpmt_` 的使用与轮换、启动前检查 `dist.launch.check` 及其离线缓存、启动票据 `mplt_` 的注入与生命周期、下架强制执行，使四端 demo 宿主在不改 dimina 的前提下可控地启动小程序。

## ADDED Requirements

### Requirement: 唯一启动入口
宿主 MUST 只经 `MpPlatform.startMiniProgram(appId, …)`（Web 为 `@mp/host-web` 的 `startMiniProgram`）启动小程序；该入口 SHALL 依次完成设备登记检查、`dist.launch.check`、票据登记与 dimina 启动，任一步失败都不调用 dimina 启动接口。

#### Scenario: 首次启动先登记设备
- **WHEN** 设备从未登记，宿主调用 `startMiniProgram("mp_app_01JB…")`
- **THEN** SDK 先调用 `dist.device.register` 获得 `device_key_ref` 与 `mpmt_` 令牌，再调用 `dist.launch.check`，最后才调用 dimina 启动

#### Scenario: 启动检查网络失败且无缓存
- **WHEN** `dist.launch.check` 因网络不可用失败且本地无该 appId 的缓存结果
- **THEN** `startMiniProgram` 返回失败（`9001`），dimina 启动接口未被调用

### Requirement: 清单 URL 组装
SDK 交给 dimina 的清单 URL MUST 为 `{base}/v1/dist/apps/{appId}/manifest?mt=<mpmt_…>&lang=<locale>`，只含 `mt` 与 `lang` 两个 query 参数，SHALL NOT 附加 `ts`、`sign` 或任何请求头依赖；SDK 自身 SHALL NOT 请求清单。

#### Scenario: URL 只含 mt 与 lang
- **WHEN** locale 为 `zh-CN` 的宿主启动 `mp_app_01JB…`
- **THEN** 传给 dimina 的清单 URL query 恰为 `mt=mpmt_…&lang=zh-CN`（BR-11）

### Requirement: 清单令牌轮换
SDK MUST 在 `mpmt_` 到期前 7 天内调用 `dist.manifest_token.rotate` 换取新令牌，之后组装的清单 URL 使用新令牌；轮换失败时 SHALL 继续使用旧令牌并在下次启动重试，不阻断启动。

#### Scenario: 临近到期轮换
- **WHEN** 当前令牌距到期 6 天，宿主启动小程序
- **THEN** SDK 调用 `dist.manifest_token.rotate` 一次，本次清单 URL 的 `mt` 为新令牌

#### Scenario: 复用旧 URL 不失败
- **WHEN** iOS / Web 宿主在轮换后仍复用含旧令牌的清单 URL，且处于新旧并存 7 天窗口内
- **THEN** dimina 拉取清单成功（BR-11）

### Requirement: 启动前检查必调
每次启动 MUST 调用 `dist.launch.check{app_id, device_key_ref, installed_version_code?}`；`allowed=false` 时 SDK SHALL NOT 启动小程序，并向宿主返回 `9018 LaunchRefused`，`details.reason ∈ {delisted, suspended, host_not_bound, dimina_too_old}`、`details.action`。`9018` 只回给宿主，不进入桥。

#### Scenario: 已下架拒绝启动
- **WHEN** `dist.launch.check` 返回 `allowed=false, reason="delisted", action="keep"`
- **THEN** 宿主收到 `LaunchRefused`（`details.reason="delisted"`），dimina 启动接口未被调用，本地包保留（BD-02）

### Requirement: 卸载动作
`dist.launch.check` 返回 `allowed=false, action="uninstall"` 时，SDK MUST 拒绝启动并调用 dimina 卸载：Android `Dimina.uninstallMiniProgram(appId, clearUserData, completion)`，iOS `DMPAppManager.uninstallMiniProgram(appId:clearUserData:)`，Harmony `DMPAppManager.uninstallMiniProgram(appId, clearUserData)`；Web 容器无卸载接口时 SHALL 只拒绝启动并清除宿主侧记录的该 appId 清单地址。

#### Scenario: 原生端卸载
- **WHEN** Android 宿主收到 `allowed=false, action="uninstall"`
- **THEN** 小程序未启动，`Dimina.uninstallMiniProgram` 被调用一次，之后 dimina 判定该 appId 无本地包（BR-09、BD-02）

### Requirement: Harmony 卸载串行化
Harmony 上 SDK MUST 串行化对 `DMPAppManager` 的安装 / 卸载调用，同一时刻至多一个进行中；不得把 dimina 抛出的 `another mini program operation is in progress` 透传给宿主。

#### Scenario: 并发两次卸载
- **WHEN** 两个小程序在 100 ms 内先后得到 `action="uninstall"`
- **THEN** 两次 `uninstallMiniProgram` 依次执行且均成功，宿主未收到 `operation is in progress` 错误

### Requirement: 启动检查离线缓存
SDK MUST 按 appId 持久缓存最近一次在线 `dist.launch.check` 结果：`allowed=true` 的结果在 24 小时内可用于离线放行；`reason` 为 `delisted` 或 `suspended` 的拒绝结果不过期，直到下一次在线检查改写。离线放行时 SDK SHALL 使用缓存中的能力集与域名白名单。

在线授权票据明文仅随该次计划传递。离线放行 MUST 为本次容器登记新的本地 `mplt_` 票据，截止时间取原始授权与缓存 24 小时窗口的较早值。离线读取不得恢复曾关闭的票据。启动缓存须与宿主、平台源和设备身份隔离。

#### Scenario: 24 小时内离线放行
- **WHEN** 上次在线检查（20 小时前）为 `allowed=true`，本次网络不可用
- **THEN** 小程序以缓存结果启动（BR-09）

#### Scenario: 超过 24 小时
- **WHEN** 上次 `allowed=true` 结果距今 25 小时，本次网络不可用
- **THEN** 启动失败，dimina 启动接口未被调用

#### Scenario: 下架结果不过期
- **WHEN** 30 天前在线检查为 `reason="delisted"`，此后一直离线
- **THEN** 本次启动仍被拒绝（E-HOST-02）

### Requirement: 启动票据注入
`allowed=true` 时 SDK MUST 把 `launch_ticket`（`mplt_…`）放入启动 query 的 `__mpt`：Android 拼进 `MiniProgram.path` 为 `"<entry>?__mpt=<T>"`（`<entry>` 为宿主指定页或检查返回的 `path`），iOS 与 Harmony 写入 `DMPLaunchConfig.query["__mpt"]`，Web 拼进 `openApp` 的 `path`；小程序 SHALL 能从 `wx.getLaunchOptionsSync().query.__mpt` 读到同一票据。

#### Scenario: 四端票据到达
- **WHEN** 示例小程序在 Android、iOS、Harmony、Web demo 宿主分别启动
- **THEN** 四端小程序读到的 `getLaunchOptionsSync().query.__mpt` 都等于本次 `launch_ticket`（BR-08）

### Requirement: 本地票据表
SDK MUST 在本地登记 `ticket → {appId, device_key_ref, expires_at}`，`expires_at` 取 `ticket_expires_at`（服务端 24 小时）；容器销毁回调触发时 SHALL 作废该容器的票据；进程重启后票据表为空，小程序须重新经 `startMiniProgram` 启动。票据明文 SHALL NOT 写入日志。

#### Scenario: 容器销毁后票据失效
- **WHEN** 小程序被关闭销毁后，其旧票据被用于桥调用
- **THEN** 调用失败 `1302`

#### Scenario: 日志脱敏
- **WHEN** 启动全过程以 debug 级别记录日志
- **THEN** 日志中不出现完整的 `mplt_…` 或 `mpmt_…` 值

### Requirement: 启动检查结果为运行期权威
SDK MUST 以 `dist.launch.check` 返回的 `app_id` 作为规范 appId（别名启动也归一为 `mp_app_…`），并将 `capabilities[]`、`scopes[]`、`allowed_domains` 按票据缓存为本次启动的运行期依据，每次启动刷新；未获得 `allowed_domains` 时域名白名单视为空。

#### Scenario: 别名启动归一
- **WHEN** 宿主以别名启动，`launch.check` 返回 `app_id="mp_app_01JB…"`
- **THEN** 票据表、能力缓存与 dimina 启动均使用 `mp_app_01JB…`

### Requirement: dimina 版本区间检查
`mp-sdk-dimina` MUST 声明支持的 dimina 版本区间（首版 `[1.8.0, 1.9.0)`）；宿主初始化时 dimina 版本不在区间内 SHALL 记录 warn 日志并上报一次事件，但不阻断启动。

#### Scenario: 版本越界告警
- **WHEN** 宿主集成 dimina 1.9.2
- **THEN** 初始化成功，日志出现一条版本越界 warn，并上报一次版本告警事件

### Requirement: 示例小程序四端启动
由 `mp-server seed sample-app` 种下的示例小程序 MUST 能在 Android、iOS、Harmony、Web 四个 demo 宿主中经 `startMiniProgram` 完成：设备登记 → `launch.check` → 带 `__mpt` 启动 → dimina 用 `mt` 拉清单并下载校验 → 运行 → 至少一次携带票据的桥往返成功。

#### Scenario: 端到端启动旅程
- **WHEN** 对 staging 全栈在四个 demo 宿主依次运行 E-HOST-01
- **THEN** 四端均显示示例小程序首页，`MPAuth.__hello` 与 `MPUpdate.getLaunchInfo` 往返成功

#### Scenario: 下架后再启动
- **WHEN** 示例小程序被下架后在 demo 宿主再次启动
- **THEN** 启动被拒绝，宿主显示 `delisted` 提示（E-HOST-02）
