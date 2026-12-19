# 示例小程序播种与宿主接入

用 `mp-server seed sample-app` 在隔离开发库发布 Dimina 示例。宿主使用首次回执的签名凭据进行设备登记，以发布别名发起启动检查，再使用返回的规范小程序 ID 和设备清单令牌读取清单。

## 准备本地分发

在仓库根目录准备 Docker、仓库锁定的 Rust 工具链、OpenSSL 和 `jq`。使用 `scripts/local/mp-db.sh up` 启动开发数据库并执行迁移，按本地部署说明配置受限服务登录的 `DATABASE_URL` 与本机 Redis 的 `REDIS_URL`。以下命令以仓库根目录为起点。 [数据库和 Redis 配置](../detailed-design/ops/deployment.md)

```sh
cargo build --locked -p mp-server --features redis-cache --bin mp-server

umask 077
demo_repo="$PWD"
demo_config_dir="$(mktemp -d "${TMPDIR:-/tmp}/miniapp-sample.XXXXXX")"
demo_dist_port=18080
demo_dist_origin="http://127.0.0.1:$demo_dist_port"
sample_zip="$demo_repo/dimina/shared/jsapp/wx92269e3b2f304afc/wx92269e3b2f304afc.zip"

openssl rand -out "$demo_config_dir/local-kms.bin" 32
export RUN_MODE=development
export KMS_BACKEND=local KMS_LOCAL_KEY_FILE="$demo_config_dir/local-kms.bin"
export KMS_TENANT_KEY_WRAP_REF=sample-tenant KMS_HOST_KEY_WRAP_REF=sample-host
export STORAGE_BACKEND=local FS_LOCAL_BASE_PATH="$demo_config_dir/objects" PACKAGE_BUCKET=private
export APP__STORAGE_TRANSFER__BASE_URL="$demo_dist_origin"
export APP__STORAGE_TRANSFER__SIGNING_KEY="$(openssl rand -hex 32)"
export CACHE_BACKEND=redis REDIS_MODE=standalone
export REDIS_KEY_PREFIX="sample-guide:$(openssl rand -hex 8):"
export CASBIN_MODEL_PATH="$demo_repo/crates/mp-server/casbin/model.conf"
```

同一演示库续跑时复用原 KMS 文件、密钥引用和对象存储。ZIP 与 `config.json` 放在同一目录。ZIP 文件名去掉扩展名后须等于配置的 `appId`，`path` 须出现在包内页面清单。样例的版本名为 `1.0.66`，入口为 `example/index`。

## 播种并保存回执

```sh
"$demo_repo/target/debug/mp-server" seed sample-app --package "$sample_zip" \
  > "$demo_config_dir/first-receipt.json"

jq -e --arg base_url "$demo_dist_origin" \
  'select(.host_key_secret | type == "string") | {base_url: $base_url, host_key, host_key_secret}' \
  "$demo_config_dir/first-receipt.json" > "$demo_config_dir/web-host.json"
demo_app_alias="$(jq -er '.release.app_alias' "$demo_config_dir/first-receipt.json")"
```

回执为一行 JSON。将其中的签名密钥保存在受控配置中。复跑时将标准输出写入另一个文件，原宿主及密钥继续有效，复跑回执省略 `host_key_secret`。同一别名和版本改用不同包时，命令失败并保留原发布。

| 回执字段 | 用途 |
| --- | --- |
| `tenant_ref`、`tenant_domain` | 演示租户的公开引用及登记域名。`base_url` 取实际分发监听地址 |
| `host_ref`、`host_key`、`host_key_secret` | 宿主引用、production 签名标识与首次发放的密钥 |
| `developer_org_ref` | 演示开发者组织引用 |
| `release.app_alias`、`release.app_id` | 启动选择器和平台规范小程序 ID |
| `release.version_name`、`release.version_code` | 发布版本名和平台分配的版本号 |
| `release.sha256` | ZIP 的 SHA-256，用于核对清单和下载内容 |
| `im.app_id`、`im.users` | 启用 `im` 构建特性、应用 IM 迁移并传入 `--with-im` 时返回 IM 应用及演示用户引用 |

命令支持 `development` 和 `staging`。Staging 使用目标环境的隔离数据库、存储及兼容 KMS，`KMS_LOCAL_KEY_FILE` 的文件提供者限于开发环境。

## 启动 API 并导入宿主配置

在保留上述环境变量的终端运行分发 API。待 `/api/v1/health/live` 返回 200 后，在另一终端或宿主应用中启动演示。

```sh
(cd "$demo_repo/crates/mp-server" && \
  MP_ROLE=api "$demo_repo/target/debug/mp-server" serve \
    --host 127.0.0.1 --port "$demo_dist_port")
```

原生演示配置中的 `host_secret` 取回执的 `host_key_secret`，`app_id` 填可识别的发布别名或规范 ID。`base_url` 填演示端可访问的分发来源。分发与 Auth 拆开部署时，原生宿主另填 `auth_issuer`，Web demo 另传 `--auth-origin`。Android 回环调试可对实际使用的端口配置 `adb reverse`，iOS 模拟器可访问 Mac 的回环监听。Harmony 设备使用其能访问的本地分发和 Auth 地址。

| 宿主 | 配置入口 |
| --- | --- |
| Web | 把 `web-host.json` 交给 `--host-credentials`，用 `--app-id "$demo_app_alias"` 选择发布。准备相同版本的 Web 资源和 CDN 前缀签名，确保 demo 来源能读取清单中的 `webBaseUrl`。 [Web 接入](../../examples/host-demo/web/README.md#接入真实分发) |
| Android | Debug 应用通过 `run-as` 读取应用私有目录的 `files/im-host.json`。真实发布验证使用签名分发的宿主入口。 [Android 宿主配置](../../examples/host-demo/android/README.md) |
| iOS | 在 `MiniAppHostImDemo` scheme 中用文件选择器导入 JSON。配置需包含 `device_id`，映射账号需提供当前 `host_user_token` 和兼容字段 `im_user_id`。 [iOS 宿主配置](../../examples/host-demo/ios/README.md) |
| Harmony | DevEco 工程中选择「导入配置」。除当前账号的 `host_user_token`，还需提供与 `signer_seed` 对应的 `signer_public_key`。 [Harmony 导入配置](../../examples/host-demo/harmony/README.md#导入本机账号) |

映射账号的 `host_user_token` 由宿主会话签发接口为当前测试用户签发，回执 `im.users` 提供账号引用。原生演示的 `wire_app_ref` 从目标网关配置取得，`signer_seed` 是设备 Ed25519 种子，`noise_key` 是独立的 X25519 私钥。两种密钥各 32 字节，按原生示例要求表示成 JSON 字节数组。需要验证 IM 收发时，按本地 IM 部署说明运行 `MP_MIGRATION_SET=core,im scripts/local/mp-db.sh up`、构建带 `im,redis-cache` 的 `mp-server`，并准备已配置 IM 能力和授权的发布及对应网关。 [宿主会话与 IM 配置](../detailed-design/ops/deployment.md#33-双宿主-im-收发与重连验收)

## 验收一次启动

1. 设备登记 `POST /v1/dist/device:register` 返回 200 和 `manifest_token`。
2. 签名调用 `POST /v1/dist/launch:check` 返回 200、`allowed=true`、规范 `app_id`、`path` 和 `mplt_` 启动票据。
3. 使用规范 ID 及 `mt` 参数读取清单。原生端下载 `packageUrl` 后核对回执中的 SHA-256。Web 端校验 `webBaseUrl` 可读取对应版本的资产，再从宿主打开示例首页。

验收归档记录 HTTP 状态、票据前缀、版本和摘要；签名密钥、完整启动票据和令牌留在本地凭据文件。 [分发契约](../detailed-design/api/catalog.md)
