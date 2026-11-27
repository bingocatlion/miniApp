# BF-20261127-51 · IM SDK 设备推送登记和登出

## RED

- `account_register_device_accepts_standard_push_without_secret` 收到 `account.registerDevice secret cannot be empty`。普通 APNs、FCM 和 Harmony 请求被 SDK 拦在本地。
- `logout_unregisters_only_the_latest_authenticated_push_token` 命中显式未实现的登记入口。
- `receives_buffered_frames_after_peer_close` 收到 `NotConnected`。实际 WebSocket 同时复现了登出 RPC 等待超时。修复缓冲读取后，同一用例收到 `logout response is missing logged_out payload`。
- `production_stub_registrars_cannot_restore_soft_success_or_secret_chat_duplicates` 原先同时要求共用撤销协调器及空回执。更新合同以保留撤销协调器检查，并要求成功响应包含 `AuthLoggedOut`。

## 实现

- 原始 `AccountSession` 保留供应商请求字段，通道与密钥校验由登记服务完成。`SdkApi` 按已认证 Wire2 的宿主、账号、设备、通道与环境记录最近一次成功登记的令牌和版本。
- 登出先解绑当前账号的已登记端点，再调用 `auth.logOut`。失败时保留对应令牌和版本，重试可在端点已不存在时继续。令牌留在当前运行时内存中。
- 传输在收到关闭后消费已排队的接收数据，再报告连接结束。`auth.logOut` 在授权撤销成功后返回 `AuthLoggedOut` 构造器。

## 验收范围

`should_unregister_rotated_push_token_via_sdk_before_wire2_logout` 使用真实 SDK WebSocket 和受限 PostgreSQL IM 池。设备换绑后只剩新令牌的密文。登出确认解绑、授权失效及本地待发请求清理。认证夹具显式使用 `public` 搜索路径，与 IM 应用连接分开。

本阶段的托管 SDK 入口完成单一活跃账号路径。同一设备存在多个并行活跃账号时，服务器仍要求同设备账号证明。宿主生命周期与多端绑定由 F6 9.7 跟踪，公开 RPC 终态验收由 F5 5.4 跟踪。
