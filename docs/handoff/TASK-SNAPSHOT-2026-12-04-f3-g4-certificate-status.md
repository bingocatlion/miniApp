# F3 G4 双宿主用户证书与吊销验收

F3 15.2 已通过。本机 Docker 提供 PostgreSQL 17.12 和 Redis 7.4.12，独立 Auth 和两台本机 WSS 网关使用受限登录。两个宿主用户以各自的设备会话和设备签名调用 `oauth2/im:credentials`。测试核对实际签发的证书签名、租户和宿主，再用 PostgreSQL 只读角色调用在线状态服务。 [本机回执](../gates/evidence/f3-local-g4-certificate-status-20261204/receipt.json)

| 操作 | 实测状态 |
| --- | --- |
| 两个用户完成凭据兑换 | 双端原证书均为 `valid` |
| 发送端设备换钥提交 | 约 2 ms 查到原证书 `revoked`，接收端证书仍为 `valid` |
| 接收端宿主会话吊销提交 | 约 2 ms 查到其原证书 `revoked` |

网关同时验证了端点失效通知、旧证书登记和邮箱写入被拒、跨节点消息投递、断线补齐五条消息、Redis 撤销通知和 PostgreSQL 定时复查。独立证书合同复验四秒仍可复用缓存以及第五秒刷新后返回 `revoked`。F5 的物理双设备和供应商真机推送继续按各自的验收任务跟踪。 [G4 记录](../gates/G4-f2.md)

## 本机复验

使用独立 Cargo 目标目录，让协议生成物跟随本次检出。以下入口使用本机 Docker 夹具，按日志中的 `G4_DEVICE_CERTIFICATE_STATUS` 与 `G4_DEVICE_CERTIFICATE_REVOCATION` 核对状态和提交后耗时。

```sh
export CARGO_TARGET_DIR="$(mktemp -d "${TMPDIR:-/tmp}/mp-g4-cert-status.XXXXXX")"
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
cargo build --locked -p mp-im -p mp-server --no-default-features \
  --features mp-im/gateway-bin,mp-server/im,mp-server/redis-cache \
  --bin mp-im-gateway --bin mp-server \
  --test im_platform_device_id_postgres_test --test device_certificate_status_postgres_contract_test

g4_case="$(rg --files --no-ignore "$CARGO_TARGET_DIR/debug/deps" \
  | rg '/im_platform_device_id_postgres_test-[0-9a-f]{16}$')"
MP_TEST_STANDALONE_P2P=1 \
MP_TEST_STANDALONE_AUTH_BIN="$CARGO_TARGET_DIR/debug/mp-server" \
MP_TEST_STANDALONE_GATEWAY_BIN="$CARGO_TARGET_DIR/debug/mp-im-gateway" \
  scripts/migrate/test-env.sh run -- scripts/test/run-cargo-test-strict.sh --label f3-g4-certificates -- \
  "$g4_case" --exact \
  standalone_process::standalone_delivery::should_deliver_and_catch_up_with_separate_auth_and_gateway_processes \
  --ignored --nocapture --test-threads=1
```
