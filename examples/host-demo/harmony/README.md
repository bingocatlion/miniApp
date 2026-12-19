# Harmony 宿主演示

演示从本机分发启动 Dimina 小程序，也可用同一宿主配置打开 AppSession 私聊。打开小程序时，宿主为当前启动票据注册扩展。返回时释放这份票据。私聊显示 Wire2 账号、连接状态、发送状态和历史。

## 准备 DevEco 工程

准备 Dimina `v1.8.0` 的完整源码和启用 IM 的 Harmony 原生 SDK。可复用已经交叉链接的原生库。需要重新生成时，从仓库根目录运行：

```sh
MP_HARMONY_KERNEL=real-im sdk/bindings-harmony/scripts/build-ohos.sh "$napi_out"
python3 examples/host-demo/harmony/scripts/stage-demo.py \
  --dimina-source "$dimina_source" --napi-out "$napi_out" --out "$demo_out"
```

`napi_out` 下需要 `arm64-v8a/libmp_sdk_napi.so` 和 `x86_64/libmp_sdk_napi.so`。脚本同时校验 ABI，且要求 `demo_out` 为不存在的路径。打开生成的 `demo_out/harmony`。此处包含四个模块。

装配脚本通过 `cargo metadata --locked --no-deps` 读取 SDK 版本。两个 HAR 模块及 NAPI 类型包使用 `mp-sdk-core` 的版本。若 Harmony 或共享 C ABI crate 的版本不同，脚本会在生成工程前退出。

| 模块 | 用途 |
| --- | --- |
| `mp_sdk` | 可独立构建的原生 SDK HAR，含 ArkTS API、Asset Store 适配和原生库 |
| `mp_sdk_dimina` | Dimina 容器接入 HAR，含签名发布启动、关闭和桥注册 |
| `dimina` | Dimina 1.8.0 容器源码及同版本 JSSDK |
| `entry` | ArkUI 启动、配置导入和私聊界面 |

在支持 HarmonyOS SDK 6.0.0（API 20，兼容版本 API 12）的 DevEco Studio 打开工程。同步 OHPM 依赖，为 `entry` 配置本地调试签名，构建并运行。构建两份 SDK HAR 时，在对应模块使用 DevEco 的 `assembleHar` 任务。Dimina 的 CMake 构建使用上游声明的 C/C++ 依赖。

生成工程的 Dimina 模块声明 `arm64-v8a` 和 `x86_64`。工程自带的 CMake 入口在 x86_64 下调整容器与 WAMR 的编译参数，并由 OHOS 头文件提供 `MAP_32BIT`。本机 OpenHarmony 5.0.1 NDK 已分别链接两种架构的 `libdimina.so`，原始 Dimina CMake 文件逐字节一致。DevEco 的 HAR/HAP 打包和模拟器启动继续验收。 [编译回执](../../../docs/handoff/TASK-SNAPSHOT-2026-12-10-f7-harmony-dimina-dual-abi.md) [Hvigor 原生构建配置](https://developer.huawei.com/consumer/en/doc/harmonyos-guides/ide-hvigor-cpp/)

## 导入本机账号

在本机服务准备已发布的演示小程序、宿主授权、设备注册和 `im.session` 能力。用两个测试账号分别生成 JSON，放在仓库外，选择「导入配置」。将地址设为 Harmony 测试环境可以访问的本地 Auth、分发和 Wire2 服务。

| 字段 | 用途 |
| --- | --- |
| `app_id`、`base_url` | 小程序发布引用和本机分发地址，旧配置可继续使用 `origin` |
| `host_key`、`host_secret` | 已登记的本机宿主凭据 |
| `host_user_token` | 当前测试账号的短期 `mphu_` 令牌 |
| `wire_app_ref` | Wire2 应用引用 |
| `signer_seed`、`signer_public_key` | 已登记的 Ed25519 私钥种子及对应公钥，各为 32 字节 JSON 数组 |
| `noise_key` | 独立的 32 字节 X25519 私钥 JSON 数组 |
| `auth_issuer`、`wire_endpoint`、`device_id` | 可选的独立 Auth 地址、期望网关地址和本机设备 ID |

1. 点击「打开小程序」，检查示例首页和桥入口，再返回宿主。
2. 两端点「连接私聊」，各自输入对方的 Wire2 用户 ID，打开会话并互发文字。
3. 一端断开，另一端继续发。恢复连接后比较历史及收发顺序，再点击「刷新历史」检查去重。
4. 点击「退出」，检查宿主回到配置导入状态。

## 后台通知与私聊恢复

在 AppGallery Connect 为与演示包名一致的应用开启 Push Kit，并为设备安装签名应用。连接私聊后点击「启用系统通知」。系统授权成功后，宿主获取 Push Kit token，并通过绑定的 IM 会话登记当前设备。之后连接或恢复私聊时，宿主读取当前 token，发现变化就更新登记。 [Push Kit 配置](https://developer.huawei.com/consumer/en/doc/harmonyos-guides-V14/push-config-setting-V14/) [通知授权](https://developer.huawei.com/consumer/cn/doc/harmonyos-guides-V5/notification-enable-V5) [获取 token](https://developer.huawei.com/consumer/en/doc/harmonyos-references/push-pushservice/)

应用退到后台后暂停 Wire2。点击通知时，单实例 `EntryAbility` 从 `Want.parameters` 读取普通私聊引用。宿主恢复连接并等待同步，再从当前账号可见的会话读取消息。如果系统重新启动了宿主进程，通知引用保留到本次会话导入测试账号配置后处理。 [点击数据传递](https://developer.huawei.com/consumer/en/doc/HarmonyOS-Guides/push-send-alert/)

本机验证复用下方的 `MP_TEST_HARMONY_DEMO=1` Wire2 合同。它在两个 Node 进程运行真实绑定和演示控制器，在接收者断开后提交五条离线消息，再向同一个私聊解析入口传入 PostgreSQL 中的通知引用，核对五条消息及顺序。系统通知栏、签名 HAP 和 Push Kit 送达需在 Harmony 设备环境验证。

## 本机下架与断网验收

在 `scripts/migrate/test-env.sh run --` 创建的一次性 Docker 环境中启动分发服务，发布示例 ZIP 并保留种子回执。提供 `MP_TEST_BR11_DIST_ORIGIN`、`MP_TEST_BR11_CDN_ORIGIN`、`MP_TEST_BR11_SEED` 与 `MP_TEST_BR11_PSQL`。分发和包服务使用带显式端口的 HTTP 回环地址。 [发布夹具](../web/README.md#清单令牌轮换与下架验收)

```sh
MP_TEST_HARMONY_DELISTED=1 TSC="$tsc" DIMINA_HARMONY_ROOT="$dimina_source/harmony/dimina" \
  sdk/bindings-harmony/scripts/test-napi-async-port.sh "$real_harmony_host_archive"
```

合同用真实 Harmony N-API、Rust SDK 和宿主包装启动发布包。服务端返回下架后，测试切断启动检查连接并重新打开 SDK。别名和规范 App ID 都应继续返回 `9018 delisted/keep`，且拒绝期间不创建容器、不读取清单、不请求卸载。宿主呈现和包操作由本机 Dimina 边界夹具观察，设备与容器运行验收在 Harmony NEXT 执行。

## Harmony 桥耗时 BR-06

使用本机真实 Harmony Rust 静态库和 Dimina 1.8.0 源码。`MP_TEST_HARMONY_BR06=1` 为握手成功和跨应用票据拒绝各预热 32 次、取样 1,000 次。两条路径的处理器 p99 均须小于 1 ms。回执同时记录回调窗口和完整样本计数。 [BR-06 基线](../../../perf/baseline/sdk-bridge-br06.md#harmony-本机-n-api)

```sh
MP_TEST_HARMONY_BR06=1 TSC="$tsc" DIMINA_HARMONY_ROOT="$dimina_source/harmony/dimina" \
  sdk/bindings-harmony/scripts/test-napi-async-port.sh "$real_harmony_host_archive"
```

## 本机合同

```sh
TSC=/path/to/tsc node --test examples/host-demo/harmony/tests/{controller,profile}.mjs
```

本机 Wire2 合同复用现有 `should_reconnect_bound_harmony_im_over_wss` 夹具。按 SDK 私聊合同设置本机探针参数，再加 `MP_TEST_HARMONY_DEMO=1`，即可让两个真实 NAPI 进程分别运行本演示的私聊控制器。 [Harmony 私聊实库合同](../../../docs/detailed-design/sdk/bindings.md#宿主私聊)

本机也可用 Chrome Dimina 界面与 Harmony 私聊控制器互发。准备启用 `im,redis-cache` 的 `im_platform_device_id_postgres_test`、独立 Auth 和 `mp-im-gateway` 制品，以及 Web 宿主 WASM 和 Dimina 产物。按 Web 合同设置 WASM、Dimina 和演示资源路径。 [Web 宿主验收](../web/README.md)

```sh
TSC="$tsc" MP_TEST_HARMONY_WSS_TEST="$local_wss_fixture" \
  MP_TEST_F7_IM_WEB_DEMO="$PWD/sdk/platforms/web/browser/bound-host-im.mjs" \
  MP_TEST_STANDALONE_AUTH_BIN="$auth_bin" MP_TEST_STANDALONE_GATEWAY_BIN="$gateway_bin" \
  MP_TEST_MIGRATE_BIN="$migrate_bin" \
  scripts/migrate/test-env.sh run -- sdk/bindings-harmony/scripts/test-napi-async-port.sh "$real_harmony_host_archive"
```

合同核对在线互发、Harmony TLS 断链回补、历史、退出及数据库位置。Harmony 控制器通过 macOS Node 加载 N-API，Chrome 使用实际界面和 WASM。Harmony HAP 和 ArkUI 由设备环境验收。 [跨端回执](../../../docs/gates/evidence/f7-local-harmony-web-standalone-20261206/receipt.json)

当前已复验配置和控制器、两种 ABI 的工程装配，以及双宿主本机 Auth 和 Wire2 收发。ArkTS/Hvigor 构建、文件选择器和 Crypto Framework 真机调用、Harmony UI 小程序启动与双账号交互仍是设备验收项。 [工程装配回执](../../../docs/gates/evidence/f7-local-harmony-demo-source-b27a7a7b/receipt.json)

## 宿主 P2P

使用以下切片生成 SDK 原生库，然后运行前面的工程装配命令。

```sh
MP_HARMONY_KERNEL=real-p2p-iroh sdk/bindings-harmony/scripts/build-ohos.sh "$napi_out"
```

导入有 `p2p` 启动能力、且所在租户启用 P2P 的本机授权配置。「打开 P2P」使用已签名 AppSession。两个账号开始监听，一端发现并连接对方设备后即可发送密文。界面接受标准 Base64，原始密文上限 64 KiB。直连收件和邮箱条目可展开查看对应的密文和追踪 ID。

发送方可继续向离线设备发件。收件方重新打开后点击「同步邮箱」，处理当前批次后点击「确认」。同一批次在确认前可以再次同步，确认后从网关移除。

本机回环合同使用 `p2p-iroh` 的 macOS 静态库。先准备一次性本机 PostgreSQL 和仓库的 `im_platform_device_id_postgres_test` 二进制，然后运行本机测试。

```sh
TSC="$tsc" MP_TEST_HARMONY_APPS=1 MP_TEST_HARMONY_EXPECT_IM=1 MP_TEST_HARMONY_EXPECT_P2P=1 \
  MP_TEST_HARMONY_P2P_TEST="$local_wss_fixture" \
  bash sdk/bindings-harmony/scripts/test-napi-async-port.sh "$p2p_host_archive"
```

设置 `MP_TEST_HARMONY_P2P_DEMO=1` 可复验演示会话适配器。设置 `MP_TEST_HARMONY_P2P_PANEL=1` 用同一合同驱动 ArkUI 页面的控制器和快照。两份独立授权会话分别发现和连接对端，双向核对各 1 KiB 密文。关闭对端后检查设备消失，继续发送并确认离线投递。重新绑定后两次读取同一邮箱项，确认之后再次读取为空，PostgreSQL 核实记录删除。

回环验收使用在临时源码目录应用 [Iroh 回环补丁](../ios/Tests/Fixtures/iroh-loopback-simulator.patch) 后构建的 macOS 静态库。Node 探针限制在回环内。ArkUI 页面需要 DevEco/Hvigor 构建及实际 Harmony 运行环境验收。
