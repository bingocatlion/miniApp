# 部署、拓扑、容量与备份

> 版本 v0.1 · 2026-10-29。端口与组件来自架构 P28；配置键来自 `_conventions/ids-time-config.md` §3；数据保留见 `db/schema.md` §14 与 `nfr/slo-capacity-limits.md`。
> [搬: `deploy/local/docker-compose.yml`、`deploy/observability/docker-compose.yml`、`deploy/README.md`、`scripts/local/ab-db.sh`] [参: `docs/agent-base/detailed-design/ops/environments.md`、`incident-backup-dr.md`、`adr/0002-deployment-topology-regions-rpo-rto.md`、`adr/0004-kms-and-secrets.md`]。
> 假设（`01-review` §4）：单区域；K8s 或 3 台 VM；PG17 主从；S3 兼容对象存储。云厂商未定，用中性名词。

## 1. 环境

| 环境 | 用途 | 数据 | 组件 | 访问 |
|---|---|---|---|---|
| local | 开发者单机 | 合成 | docker-compose（§2） | 本机 |
| ci | PR 门禁 | 一次性 | `scripts/migrate/test-env.sh` 随机端口容器 [搬] | runner |
| staging | 主干自动部署、E2E、压测 | 合成 / 匿名 | 生产拓扑缩小版（单副本可接受） | 研发 + QA |
| production | 正式 | 真实 | §3 | 公网；运维走堡垒 + MFA |

规则：production 独立云账号、独立 KMS、独立 PG；生产数据不进非生产环境；staging 每周重置。

## 2. 本地环境（`deploy/local/docker-compose.yml` 改造）

在 [搬] 基础上：去掉 `redis-cluster` 默认、把 `scylla` 保留为 profile，新增 `search`、`analytics`、`im` profile；MinIO 桶改 `mp-packages mp-exports mp-files`。

```sh
docker compose -f deploy/local/docker-compose.yml up -d --wait                       # postgres redis minio(+init)
docker compose -f deploy/local/docker-compose.yml --profile search up -d             # + typesense
docker compose -f deploy/local/docker-compose.yml --profile analytics up -d          # + clickhouse
docker compose -f deploy/local/docker-compose.yml --profile scylla up -d --wait scylla
docker compose -f deploy/local/docker-compose.yml --profile scylla run --rm scylla-init
docker compose -f deploy/local/docker-compose.yml --profile im up -d --wait postgres redis nats
scripts/local/mp-db.sh up        # compose → mp-migrate bootstrap-local → up → roles.sql → rls.sql → check
scripts/local/mp-db.sh status | reset | down
```

| 服务 | 镜像 | 本地端口（127.0.0.1） | profile |
|---|---|---|---|
| postgres | `pgvector/pgvector:pg17` | 25432 | 默认 |
| redis | `redis:7`（appendonly） | 26379 | 默认 |
| minio / console | `minio/minio` | 29000 / 29001 | 默认 |
| typesense | `typesense/typesense:27.1` | 28108 | search |
| clickhouse http / native | `clickhouse/clickhouse-server:24` | 28123 / **29009** 默认值（P28 写 29000，与 MinIO 冲突，本文改） | analytics |
| nats | `nats:2-alpine` | 24222 | im |
| scylla | `scylladb/scylla:5.4` | 29042 | scylla |
| 观测栈 | `deploy/observability/docker-compose.yml` [搬] | OTel 4317/4318、Prometheus 29090、Grafana 23000、Tempo 23200、Loki 23100 | 单独 compose |

本机 mp-server：`DATABASE_URL=postgres://mp_service_local:local_dev_only@127.0.0.1:25432/mp_platform`（`mp-migrate bootstrap-local` 创建的服务登录角色；以超级用户或属主 `mp_migrate_local` 启动会被拒绝，f2 任务 7.6），`REDIS_URL=redis://127.0.0.1:26379`，`S3_ENDPOINT=http://127.0.0.1:29000`，`MP_ROLE=all`，`RUN_MODE=development`。

使用带 `redis-cache` 特性的二进制时，可用 `CACHE_BACKEND=redis REDIS_MODE=standalone REDIS_URL=redis://127.0.0.1:26379 mp-server serve` 启用缓存。集群可用 `REDIS_NODES` 指定逗号分隔的种子地址。哨兵使用 `REDIS_SENTINEL_MASTER` 指定主节点名称，默认 `mymaster`，并可用 `REDIS_SENTINEL_NODES` 指定多个哨兵地址。配置错误时进程退出。Redis 断线时就绪检查报告 `checks.redis.status=degraded`，其他必需依赖正常时返回 HTTP 200。恢复连接后的下一次检查报告 `ok`。

平台通知总线默认是进程内的 `MQ_BACKEND=basu`。启用本地 Core NATS 时使用带 `mq-nats` 特性的二进制，并配置 `MQ_BACKEND=nats NATS_URL=nats://127.0.0.1:24222`。NATS 不可达时 `checks.mq.status=degraded`，其他必需依赖正常时 API 仍返回 HTTP 200。恢复连接后返回 `ok`。

`scylla-init` 在节点健康后创建 `SCYLLA_KEYSPACE`（默认 `uak`），随后通过 `scripts/migrate/scylla-migrations.sh` 依原版本顺序执行兼容宿主和 `mp-im` 的 `up.scylla.cql`。`000039` 创建兼容宿主启动时读取的 Casbin 策略表。初始化命令以退出码报告迁移结果。平台 Wire2 使用 ScyllaDB 端点仓储时，仍需配置 PostgreSQL 授权池。 [双库配置](../services/mp-im.md)

`search` profile 默认仅在 `127.0.0.1:28108` 发布 Typesense。用 `TYPESENSE_PORT` 和 `TYPESENSE_API_KEY` 覆盖本地端口与密钥。启动与契约命令见 [本地 Typesense 指南](../../../deploy/README.md#typesense-search-profile)。

`analytics` profile 初始数据库和本地用户为 `mp_analytics`，本地占位口令为 `local_dev_only`。使用 `CLICKHOUSE_TAG` 覆盖镜像标签，使用 `CLICKHOUSE_HTTP_PORT` 和 `CLICKHOUSE_NATIVE_PORT` 覆盖端口。启动和契约测试命令见 [本地 ClickHouse 指南](../../../deploy/README.md#clickhouse-analytics-profile)。镜像参数见 [ClickHouse 官方镜像](https://hub.docker.com/r/clickhouse/clickhouse-server/)。

### 2.1 本地开通 IM 宿主与凭据

在仓库根目录执行。需要 Docker Compose、仓库锁定的 Rust 工具链、`psql`、Node.js、`jq` 和 `curl`。本例用独立 Compose 项目初始化测试数据库、开通宿主及验证 Auth 签发配置。NATS 监听本机 24222，可用 `NATS_PORT` 覆盖。服务默认使用进程内总线，选择 NATS 时按 [NATS 配置](#8-typesense--clickhouse--nats) 设置。

```sh
export MP_LOCAL_PROJECT=miniapp-im-runbook AB_LOCAL_PROJECT=miniapp-im-runbook
export POSTGRES_PORT=25432 REDIS_PORT=26379 NATS_PORT=24222
docker compose -f deploy/local/docker-compose.yml --profile im up -d --wait postgres redis nats
MP_MIGRATION_SET=core,im scripts/local/mp-db.sh up
CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo build --locked -p mp-server --features im

# 只在本例独立数据库中创建合成测试宿主。
psql -X -v ON_ERROR_STOP=1 'postgres://agent_base:local_dev_only@127.0.0.1:25432/mp_platform' <<'SQL'
INSERT INTO public.tenants (id, name, domain)
VALUES ('11111111-1111-4111-8111-111111111111', 'IM Runbook', 'im-runbook.example.test')
ON CONFLICT (id) DO NOTHING;
INSERT INTO mp_identity.host_app (id, tenant_id, host_ref, name, platforms)
VALUES ('22222222-2222-4222-8222-222222222222', '11111111-1111-4111-8111-111111111111',
        'hosts_im_runbook', 'IM Runbook Host', ARRAY['web'])
ON CONFLICT (id) DO NOTHING;
SQL

export DATABASE_URL='postgres://mp_service_local:local_dev_only@127.0.0.1:25432/mp_platform?sslmode=disable'
enable_im_host() {
  LOG_CONSOLE_ENABLED=false LOG_FILE_ENABLED=false target/debug/mp-server im enable-host hosts_im_runbook --env sandbox
}
binding=$(enable_im_host)
test "$binding" = "$(enable_im_host)"
printf '%s\n' "$binding" | grep -Ex 'hosts_im_runbook:sandbox:[1-9][0-9]*'
export MP_WIRE2_ENVELOPE_V2_HOSTS
MP_WIRE2_ENVELOPE_V2_HOSTS=$(jq -cn --argjson app_id "${binding##*:}" \
  '[{app_ref:"hosts_im_runbook", app_id:$app_id, tenant_id:"11111111-1111-4111-8111-111111111111"}]')
```

`enable-host <host_ref> --env sandbox|production` 只接受活跃宿主。输出为 `宿主引用:环境:IM 应用号`，同一宿主和环境重复执行返回原编号。正式环境通过受控运维 PostgreSQL 登录执行，登录需可切换到 `mp_identity_worker` 和 `ab_im_app`。将输出登记到 IM 网关的 `MP_WIRE2_ENVELOPE_V2_HOSTS`，并用宿主记录对应的租户 UUID 填写 `tenant_id`。

本地命令生成开发文件 KMS、IM 凭据签名密文和 Wire2 静态密钥对。`wss://im.example.test/ws/integrated` 是用于验证启动配置的示例地址，客户端测试时填写实际提供 TLS 的网关地址。

```sh
repo_root=$(pwd)
im_local=$(mktemp -d "${TMPDIR:-/tmp}/miniapp-im-runbook.XXXXXX")
(
  umask 077
  node - "$im_local" <<'JS'
const { createCipheriv, generateKeyPairSync, randomBytes } = require('node:crypto');
const { writeFileSync } = require('node:fs');
const dir = process.argv[2];
const keyRef = 'local:im-jwt';
const wrappingKey = randomBytes(32);
const nonce = randomBytes(12);
const cipher = createCipheriv('aes-256-gcm', wrappingKey, nonce);
cipher.setAAD(Buffer.from(keyRef));
const ciphertext = Buffer.concat([cipher.update(randomBytes(32)), cipher.final()]);
const envelope = Buffer.concat([Buffer.from([1]), nonce, ciphertext, cipher.getAuthTag()]);
const { privateKey, publicKey } = generateKeyPairSync('x25519');
writeFileSync(`${dir}/kms.key`, wrappingKey);
writeFileSync(`${dir}/device-cert.key`, randomBytes(32));
writeFileSync(`${dir}/im-jwt.b64`, envelope.toString('base64'));
writeFileSync(`${dir}/wire2-private.hex`, Buffer.from(privateKey.export({ format: 'jwk' }).d, 'base64url').toString('hex'));
writeFileSync(`${dir}/wire2-public.hex`, Buffer.from(publicKey.export({ format: 'jwk' }).x, 'base64url').toString('hex'));
JS
)

export RUN_MODE=development KMS_BACKEND=local
export KMS_LOCAL_KEY_FILE="$im_local/kms.key" KMS_TENANT_KEY_WRAP_REF=local:tenant-derivation
export DEVICE_CERT_SIGNING_KEY_REF="local:$im_local/device-cert.key"
export IM_JWT_WRAP_KEY_REF=local:im-jwt JWT_SECRET_IM="$(cat "$im_local/im-jwt.b64")"
export IM_CREDENTIAL_ENVIRONMENT=sandbox IM_CREDENTIAL_TTL_SECS=600
export IM_WIRE2_ENDPOINT=wss://im.example.test/ws/integrated
export IM_WIRE2_SERVER_PUBLIC_KEY="$(cat "$im_local/wire2-public.hex")"
export CASBIN_MODEL_PATH="$repo_root/crates/mp-server/casbin/model.conf"
ln -s "$repo_root/crates/mp-server/locales" "$im_local/locales"
(
  cd "$im_local" && MP_ROLE=auth exec "$repo_root/target/debug/mp-server" serve --host 127.0.0.1 --port 28080
) >"$im_local/auth.log" 2>&1 &
im_auth_pid=$!
curl --retry 15 --retry-connrefused --retry-delay 1 -fsS http://127.0.0.1:28080/api/v1/health/live
```

`IM_CREDENTIAL_TTL_SECS` 默认 900 秒，接受 1 至 900 的整数。签发凭据的过期时间也受设备会话等平台授权的有效期限制。`IM_CREDENTIAL_ENVIRONMENT` 默认 `production`，配置值须与宿主开通时的环境一致。

`JWT_SECRET_IM` 填写 32 字节签名密钥经 KMS 封装后的标准 Base64 字符串，`IM_JWT_WRAP_KEY_REF` 填写封装引用。Auth 签发和 IM 网关验签使用同一个环境的信封与引用，值由部署密钥设施注入。配置 `IM_WIRE2_ENDPOINT` 启用 Auth 签发，网关收到 `JWT_SECRET_IM` 后启用平台凭据认证。`IM_WIRE2_SERVER_PUBLIC_KEY` 使用网关活跃的 X25519 公钥，格式为 64 个十六进制字符。对应私钥由网关通过 `MP_WIRE2_SERVER_STATIC_KEYS` 的首项读取。请求参数和设备签名示例见 [IM 凭据接口](../services/mp-im.md#32-用户令牌换取-im-凭据)。

在同一终端停掉示例进程及容器，保留本地数据库卷。

```sh
kill "$im_auth_pid"
docker compose -f deploy/local/docker-compose.yml --profile im down
```

### 2.2 本地 IM 网关就绪检查

沿用上一节尚在运行的 Compose 项目和临时密钥。PostgreSQL 服务登录需要 `ab_im_app` 成员资格。配置连接的 `search_path=ab_im,public` 让 Updates 启动时校验并使用迁移表。协议设备存储和编号分配器直接选择 `ab_im` 中的迁移表，服务登录可保持无 schema `CREATE` 权限。

```sh
export DATABASE_URL='postgres://mp_service_local:local_dev_only@127.0.0.1:25432/mp_platform?sslmode=disable&options=-c%20search_path%3Dab_im%2Cpublic'
export REDIS_URL=redis://127.0.0.1:26379
export MP_WIRE2_SERVER_STATIC_KEYS="$(cat "$im_local/wire2-private.hex")"
export UPDATES_STORAGE_BACKEND=diesel PROTOCOL_STORAGE_BACKEND=postgres
(cd "$im_local" && MP_ROLE=im "$repo_root/target/debug/mp-server" serve --host 127.0.0.1 --port 8081)
```

在另一个终端检查 `curl -fsS http://127.0.0.1:8081/api/v1/health/ready | jq -e '.checks.im.status == "ok"'`。启用 `APP_TLS_ENABLED=true` 并提供 `TLS_CERT_PATH`、`TLS_KEY_PATH` 后，同一监听端口提供 HTTPS 及 `/ws/integrated` 的 WSS 升级。使用信任该证书的客户端检查。Updates 初始化失败时 `checks.im` 为 `down`，服务返回 503。

## 3. 生产拓扑

```mermaid
flowchart TB
    subgraph Internet["公网"]
        H["宿主 App / dimina"]
        D["开发者服务器"]
        C["三个控制台 + 官网（浏览器）"]
    end
    subgraph Edge["接入层"]
        WAF["L7 LB + WAF + TLS 终结"]
        CDN["CDN：静态站、包下载（签名 URL）"]
        NG["Nginx 静态托管（4 个前端）"]
    end
    subgraph App["应用层（K8s 命名空间 mp）"]
        API["mp-server MP_ROLE=api ×N"]
        DIST["mp-server MP_ROLE=api（dist 专用池，可选）"]
        AUTH["mp-server MP_ROLE=auth ×M"]
        WK["mp-server MP_ROLE=worker ×2"]
        IM["mp-server MP_ROLE=im（feature im，P7）"]
        MIG["Job mp-migrate"]
    end
    subgraph Data["数据层（私网）"]
        PGP[("PG17 primary")]
        PGR[("PG17 replica（同步或异步）")]
        PGB["pgbouncer"]
        RD[("Redis 7 Sentinel")]
        S3[("S3：mp-packages / mp-files / mp-exports / mp-backup")]
        TS[("Typesense")]
        CH[("ClickHouse（可选）")]
        NATS[("NATS（可选）")]
    end
    H --> WAF --> DIST
    H --> CDN --> S3
    D --> WAF --> AUTH
    C --> CDN --> NG
    C --> WAF --> API
    API & DIST & AUTH & WK & IM --> PGB --> PGP
    PGP --> PGR
    API & DIST & AUTH --> RD
    WK --> S3 & TS & CH
    API & AUTH --> NATS
```

域名默认值：`api.<domain>`（三控制台 API，按 Host 路由到 `/api/v1/{dev,tenant,admin}`）、`dist.<domain>`（`/v1/dist`）、`auth.<tenant-slug>.<domain>`（`/oauth2`、`/.well-known`、`/v1/open`）、`cdn.<domain>`（包与静态）、`dev.<domain>` / `tenant.<domain>` / `ops.<domain>`（前端）、`account.<domain>`（账户 H5）。`ops.<domain>` 只允许企业网 / 零信任来源。

### 3.1 预发 IM 部署清单

该清单为 `mp-im` 定义两副本、8081 服务端口、HTTP 就绪探针和 `/ws/integrated` TLS 入口。渲染后，部署环境须提供 `mp` 命名空间、已发布的 `mp-server` 镜像（含 `im,redis-cache`）、实际域名及 TLS Secret。入口控制器须允许 WebSocket 升级。容器在 8081 接收 TLS 入口转发的请求。 [Kustomize 清单](../../../deploy/staging/im/kustomization.yaml)

```sh
kubectl kustomize deploy/staging/im
```

`mp-im-runtime` Secret 提供 `DATABASE_URL`、`REDIS_URL`、`JWT_SECRET_IM` 和 `MP_WIRE2_SERVER_STATIC_KEYS`。数据库连接使用受限登录及 `search_path=ab_im,public`。`mp-im-config` ConfigMap 配置 `MP_WIRE2_ENVELOPE_V2_HOSTS`、`IM_JWT_WRAP_KEY_REF`、环境 Redis 命名空间和部署需要的其他运行参数。Auth 与两副本使用相同的 IM 签名信封和引用。发布时通过环境覆盖实际镜像、域名和入口类。

清单设置 `UPDATES_CLUSTER_TOTAL_SHARDS=2`，并通过 Downward API 将每个 Pod 的 `metadata.uid` 注入 `MP_IM_POD_UID`。两个副本在同一 Redis 命名空间各自注册独立节点号，并使用 Redis 转发实时更新。显式 `UPDATES_CLUSTER_NODE_ID` 优先，采用显式配置时须为每个实例指定独立数字。验收时同时检查 Redis 注册表中的两个节点。

PostgreSQL 服务登录用于 IM 授权策略事件和到期 worker 时，沿用 `ab_im_worker`、`mp_identity_app` 与 `mp_platform_worker` 的运行时权限。`ab_im_worker` 访问 IM 队列，`mp_identity_app` 在目标租户事务内写入核心刷新会话和撤销 outbox。迁移 `0079` 和角色授权就绪后，派发器通过 `SET LOCAL ROLE mp_platform_worker` 批量认领到期通知。就绪验证可用一条测试策略事件和一个到期会话，观察事件送达、会话撤销和两条通知送达。

预发的 `RUN_MODE=staging` 需要已接入的非本地 KMS 实现。开发文件 KMS 只供本地验收。预发验收逐一检查两 Pod 的 `/api/v1/health/ready` 返回 200 且 `checks.im=ok`，再验证入口域名的 WSS 升级。

#### 独立 IM 网关

镜像工作流通过后，下载对应提交的 `mp-im-gateway-linux-amd64-<commit>` 产物。解压下载包后验证归档并导入镜像。

```sh
sha256sum -c mp-im-gateway-linux-amd64.tar.gz.sha256
docker load -i mp-im-gateway-linux-amd64.tar.gz
```

打包清单包含本地镜像 ID 和验收日志。推送至部署使用的镜像仓库后，用仓库返回的 manifest digest 设置 Kustomize 的镜像引用。 [Linux 镜像工作流](../../../.github/workflows/im-gateway-image.yml)

`im-standalone` 使用独立的 `mp-im-gateway` 镜像。容器使用镜像入口以 UID 和 GID 10001 启动，在 8081 提供 HTTP 供 TLS Ingress 转发。两种清单管理同名的 Deployment、Service 和 Ingress，每个环境选择一个部署入口。发布配置需指定实际镜像版本、Ingress 域名和 TLS Secret。 [独立部署清单](../../../deploy/staging/im-standalone/kustomization.yaml)

```sh
kubectl kustomize deploy/staging/im-standalone
python3 scripts/test/im-staging-manifest-test.py
```

滚动更新时，旧 Pod 收到 SIGTERM 后立即停止接受新的 WebSocket 升级，就绪探针返回 503。独立网关每 2 秒探测一次就绪，一次失败即可摘除旧节点。网关保留 5 秒让已有连接处理在途帧，Pod 的终止宽限期为 30 秒。定位就绪失败时先检查进程是否已记录 `IM gateway draining connections`。 [渲染合同](../../../scripts/test/im-staging-manifest-test.py)

渲染合同需要 `kubectl` 和 PyYAML。部署前在 `mp` 命名空间准备以下输入。

| 资源 | 独立网关使用的内容 |
|---|---|
| Secret `mp-im-runtime` | `DATABASE_URL` 以 `ab_im_app` 访问已迁移数据库且使用 `search_path=ab_im,public`。P2P 吊销扫描和本地端点 outbox 派发需要登录具备事务内切换到 `ab_im_worker` 的权限。该 Secret 还提供 `REDIS_URL` 和 `MP_WIRE2_SERVER_STATIC_KEYS` |
| Secret `mp-im-gateway-signing` | `im-jwt.key` 的内容为 Auth 签发服务使用的同一份 32 字节原始签名密钥。文件由 Secret 投影至 `/run/secrets/mp-im/im-jwt.key`，权限为 `0440` |
| 可选 Secret `mp-im-device-token-vault` | 设置 `DEVICE_TOKEN_KEY_PROVIDER=vault`、`DEVICE_TOKEN_VAULT_ADDR` 和 `DEVICE_TOKEN_VAULT_TOKEN` 启用设备令牌登记。若使用自定义 KV 挂载、路径或命名空间，可另设 `DEVICE_TOKEN_VAULT_MOUNT`、`DEVICE_TOKEN_VAULT_PATH` 和 `VAULT_NAMESPACE` |
| 可选 Secret `mp-im-push-kms` | 提供 `KMS_BACKEND=vault`、`KMS_VAULT_ADDR`、`KMS_VAULT_TOKEN` 和 `KMS_PUSH_CREDENTIAL_WRAP_REF`。网关令牌只需该 Transit 密钥的解密权限 |
| ConfigMap `mp-im-wire-keyset` | `keyset.json` 为覆盖活动 Noise 公钥的离线签名文档，挂载至 `/etc/mp-im/wire2/keyset.json` |
| ConfigMap `mp-im-config` | `MP_WIRE2_ENVELOPE_V2_HOSTS` 与数据库中的宿主映射一致。若显式设置 `REDIS_KEY_PREFIX`，须与 Auth 撤销 worker 使用同一命名空间 |

预发和生产使用 HTTPS Vault 地址。默认密钥文档位于 KV v2 的 `secret/data/mp/device-token-envelope`。为网关凭据授予该路径的读取权限。密钥不可用时，登记返回 503 并保留已有绑定。显式解绑与退出清理仍可使用。

宿主供应商凭据与设备令牌分别解密。控制台和网关使用同一个 `KMS_PUSH_CREDENTIAL_WRAP_REF` 指向 Transit 包装密钥。已配置包装引用的网关在配置无效时退出。宿主凭据不可用时，独立派发器记录供应商不可用结果。开发环境亦可使用文件后端。 [Vault Transit 配置](#vault-transit)

独立网关使用 PostgreSQL 的租约处理设备端点 outbox 和规范私聊推送重试。数据库连接在日常请求中以 `ab_im_app` 执行，在处理 outbox 或执行 P2P 吊销扫描的事务内切换身份。外部消息总线配置也需要此权限，以便网关清理其宿主的 P2P 发现记录。升级时先应用 IM 迁移 `0134` 和运行时授权，再启动新网关。以下示例使用 `im_service_login` 代表实际网关登录。

独立网关在运行中继续核对 `ab_im_worker` 角色切换资格和 PTS 表权限。遇到 `/api/v1/health/ready` 返回 503 且 `checks.im.status=down` 时，核对 `DATABASE_URL` 的角色、`search_path` 与当前迁移的授权。恢复缺失授权后检查同一实例的就绪回执。 [权限故障复验](../../bugfix/BugFix-20261201-im-gateway-database-readiness.md)

```sql
GRANT ab_im_app TO im_service_login;
GRANT ab_im_worker TO im_service_login WITH INHERIT FALSE, SET TRUE;
```

默认 Redis 部署可用 `EXTERNAL_PUSH_RETRY_WORKER_ENABLED=false` 暂停重试轮询。默认每 30 秒读取最多 100 条当前宿主的任务，最多重试 3 次。分别通过 `EXTERNAL_PUSH_RETRY_WORKER_INTERVAL_SECONDS`、`EXTERNAL_PUSH_RETRY_WORKER_BATCH_SIZE`、`EXTERNAL_PUSH_RETRY_WORKER_MAX_ATTEMPTS` 调整。首次等待由 `EXTERNAL_PUSH_RETRY_WORKER_BASE_BACKOFF_SECONDS` 控制，默认 60 秒。使用外部消息总线时由既有 broker 装配负责重试。

两个副本从各自的 Pod UID 派生节点号。对每个 Pod 检查 `checks.im.status` 和 `checks.redis.status` 均为 `ok`。随后通过 Ingress 验证 `GET /v2/wire/keyset` 的离线签名和 `/ws/integrated` 的升级，再运行 G3 收发验收。 [独立镜像构建](../services/mp-im.md#独立可执行入口)

### 3.2 预发 IM 收发验收

`mp-server seed sample-app --with-im` 为演示宿主准备 `sample-alice` 和 `sample-bob`。通过该宿主的设备注册、宿主会话签发及 `oauth.device.session`，分别为两个账号绑定设备会话。`scripts/gates/g3-im.sh` 接收这两个会话、对应的 Ed25519 种子、独立持久化的 Noise X25519 私钥，以及网关配置中的宿主 `wireAppRef`。在已检出的工作目录运行脚本，输入由当前环境的密钥系统提供。 [G3 检查入口](../../../scripts/gates/g3-im.sh)

```sh
scripts/gates/g3-im.sh < "$G3_IM_SEED_INPUT" > g3-im-receipt.json
```

标准输入的 JSON 结构如下。`sender` 和 `recipient` 各使用一个绑定到不同账号的 `mpdv_`，两个密钥字段均为 32 字节的十六进制编码。

```json
{
  "authOrigin": "https://auth.staging.example.com",
  "wireAppRef": "sample-host",
  "expectedEndpoint": "wss://im.staging.example.com/ws/integrated",
  "sender": {
    "deviceSession": "<sender device session>",
    "ed25519SeedHex": "<sender enrolled signing seed>",
    "noisePrivateKeyHex": "<sender Noise private key>"
  },
  "recipient": {
    "deviceSession": "<recipient device session>",
    "ed25519SeedHex": "<recipient enrolled signing seed>",
    "noisePrivateKeyHex": "<recipient Noise private key>"
  }
}
```

预发输入的 `expectedEndpoint` 填写已发布的 WSS 入口。探针先比对两份 Auth 凭据中的地址，再使用 Auth 固定公钥完成 Noise XK。两个账号须在同一 IM App 建立增量同步基线。发送方提交一条 PLAIN 消息，收件方的实时更新和历史页须匹配同一个回执。成功退出码为 0，输出包含 `verifiedEndpoint`、`appId`、`messageRef`、`convSeq`、`wireMajor` 和核验时间。失败时标准错误显示失败阶段与错误类别。本地夹具可省略 `expectedEndpoint`。

### 3.3 双宿主 IM 收发与重连验收

在目标环境发布可启动的小程序，并为两个 demo 账号授予 `im.session`。为这两个账号准备宿主凭据、宿主用户令牌和对应设备密钥。验收期间让两个 demo 账号专用于检查，以便核对连续位置与 PTS 增量。

```sh
scripts/gates/g4-im.sh < "$G4_IM_SEED_INPUT" > g4-im-receipt.json
```

```json
{
  "platformOrigin": "https://api.staging.example.com",
  "authOrigin": "https://auth.staging.example.com",
  "appId": "<published miniapp ID>",
  "wireAppRef": "sample-host",
  "expectedEndpoint": "wss://im.staging.example.com/ws/integrated",
  "sender": {
    "hostKey": "<demo host key>",
    "hostSecret": "<demo host secret>",
    "hostUserToken": "<sender host user token>",
    "ed25519SeedHex": "<sender 32-byte signing seed in hex>",
    "noisePrivateKeyHex": "<sender 32-byte Noise key in hex>"
  },
  "recipient": {
    "hostKey": "<demo host key>",
    "hostSecret": "<demo host secret>",
    "hostUserToken": "<recipient host user token>",
    "ed25519SeedHex": "<recipient 32-byte signing seed in hex>",
    "noisePrivateKeyHex": "<recipient 32-byte Noise key in hex>"
  }
}
```

平台与 Auth 使用同一地址时可省略 `authOrigin`。脚本从标准输入读取凭据，用两个独立 SDK 实例启动并绑定小程序。两端通过 `AppSession.im()` 连接，分别发送并观察对方收到一条在线消息。收件端挂起连接后，发件端再提交五条。

验收指定环境时，把部署公布的 WSS 地址填入 `expectedEndpoint`。两端的凭据交换会在打开套接字前校验该地址，重连和续期沿用校验。地址不符时脚本退出 1，标准输出为空。完成验收后回执包含 `verifiedEndpoint`。兼容输入可以省略此字段。

收件端重新连接同一账号并报告 `CaughtUp` 后，脚本从本地缓存核对五条连续位置、按顺序送达的回调和 PTS 变化。成功回执记录 `runRef`、两段消息位置、消息数和 `ptsDelta`。探针消息会留在两个 demo 账号的会话中。 [双宿主检查入口](../../../scripts/gates/g4-im.sh)

源码包运行合同也执行这项检查。本地夹具承接设备绑定、启动和 SDK OAuth 授权，IM 凭据交换转发给包内 `mp-server` 的 Auth 角色，Wire2 连接由包内 `mp-im-gateway` 处理。`gatewayMode=packaged` 回执记录在线位置 1–2、补齐位置 3–7 和 PTS 增量 5。正式预发运行使用该环境的启动与授权接口。 [源码包验收入口](../../../scripts/test/im-host-source-bundle-test.sh)

### 3.4 IM 长连接和消息延迟基线

为压测环境准备同一 IM App 的独立绑定设备。`devices` 中每项使用 G3 的设备字段，前两项须属于不同账号，用于私聊延迟采样。其余设备持续保持已认证连接。输入还包含 `authOrigin`、`wireAppRef`、`rampParallelism`、`holdSeconds` 和 `sampleCount`。

```sh
scripts/gates/im-load.sh < "$IM_LOAD_DEVICE_INPUT" > im-load-receipt.json
```

脚本逐批通过 Auth 和 Noise XK 建立连接，两台采样端运行完整 SDK，其余设备的协议收包共享四个线程。采样从所有设备完成认证后开始，期间检查同一批 Noise 会话保持在线。`rampSeconds` 单独记录建连爬升。`deliveryP95Ms` 从发送请求提交开始计时，到收件 SDK 提交更新并触发回调结束。消息均匀分布在保持窗口，每条还会核对发送回执和历史页。

本地兼容网关合同可由一次性 PG17 夹具生成真实绑定设备，默认两台。较大连接数会保持 30 秒并采样 50 条消息。合同记录网关的已认证连接峰值、设备登记峰值和成功 WebSocket `push.enqueue` 跨度的 p95，并在压测客户端退出后验证两种计数都归零。

```sh
MP_TEST_IM_LOAD_CONNECTIONS=10000 scripts/migrate/test-env.sh run -- \
  cargo test --locked -p mp-server --features im,redis-cache,mq-nats \
  --test im_platform_device_id_postgres_test -- \
  should_measure_im_delivery_with_authenticated_wire2_connections --exact --nocapture
```

在目标环境运行时将 Auth 的 WSS 地址指向一个 IM 实例。从客户端 JSON 和该实例的 `push.enqueue` 追踪收集容量及延迟。 [客户端入口](../../../scripts/gates/im-load.sh)

独立进程合同启动单台 `mp-im-gateway`、单独的 Auth、PostgreSQL 和 Redis。SDK 确认 10,000 条 Noise 会话持续认证。夹具按设备数为回环 Auth 进程配置请求窗口，容纳同一客户端的凭据交换。独立网关记录设备登记峰值、断开后设备数和本机 WebSocket 入队耗时。可通过 `RUST_LOG=info,mp_im::gateway_telemetry=debug` 开启同一组观测。成功入队计时从构造账号更新包开始，到本机 WebSocket 出站队列接受更新结束。

同批回执的 `offlineDispatchEnqueueP95Ms` 计量消息事务内成功插入 PostgreSQL 推送意图的耗时，标注 `offlineDispatchEnqueueScope=postgres_intent_insert`。`offlineDispatchCommitP95Ms` 从解析消息所属宿主的数据库范围开始，到 PostgreSQL 确认提交结束，标注 `offlineDispatchCommitScope=postgres_message_transaction`。每个产生至少一条派发意图的事务记录一个提交样本。压测每次发送一条私聊消息，并逐条核对插入和提交样本。派发 worker 在提交后判断设备是否离线并选择通道。早期的进程内队列回执沿用原始口径。

```sh
cargo build --locked -p mp-im --features gateway-bin --bin mp-im-gateway
MP_TEST_STANDALONE_GATEWAY_BIN="$PWD/target/debug/mp-im-gateway" \
MP_TEST_PG_STORAGE=volume \
MP_TEST_IM_LOAD_CONNECTIONS=10000 scripts/migrate/test-env.sh run -- \
  cargo test --locked -p mp-server --features im,redis-cache,mq-nats \
  --test im_platform_device_id_postgres_test -- \
  standalone_process::standalone_delivery::load::should_measure_standalone_gateway_with_authenticated_wire2_connections \
  --exact --include-ignored --nocapture
```

`MP_TEST_PG_STORAGE=volume` 使用一次性 Docker 卷测量 PostgreSQL 提交。测试环境默认使用 tmpfs，适合复跑功能合同。回执记录存储类型和 PostgreSQL 提交设置，结束后清理专用容器及其匿名卷。

复测可迁移源码包时，仍从原工作区运行同一压测合同。把 `MP_TEST_STANDALONE_GATEWAY_BIN`、`MP_TEST_STANDALONE_AUTH_BIN` 和 `MP_TEST_MIGRATE_BIN` 分别指向从同一导出工作区构建的 `mp-im-gateway`、`mp-server` 和 `mp-migrate`。`MP_TEST_STANDALONE_AUTH_SOURCE_DIR` 指向解包目录中的 `crates/mp-server`，用于加载语言资源和 Casbin 配置。源码包性能回执记录源提交和归档 SHA-256。 [源码包构建](../services/mp-server.md#postgresql-im-源码迁移)

PostgreSQL 重试基线测量 `enqueue_retry` 接收一条待重试记录到提交返回的耗时。夹具使用 `ab_im_app` 写入 100 条不同事件，再通过独立的 `ab_im_worker` 连接核对所有键、待重试状态和 60 秒退避。供应商通知送达时延由 F5 8.2 验收。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features im,redis-cache,mq-nats \
  --test updates_postgres_runtime_test -- postgres_measures_durable_push_retry_enqueue --exact --nocapture
```

本地 PG17.12 兼容网关保持 10,000 条已认证连接和 10,000 台登记设备约 30 秒，断开后两项均归零。50 条私聊送达 p95 为 37.72 ms，100 个成功 WebSocket 入队跨度的 p95 为 0.54 ms。报告记录运行平台、建连时间和采样口径。 [实测基线](../../../perf/baseline/im.json)

独立网关在本机以 12 个监听 worker 保持 10,000 条已认证连接 30.005 秒。设备登记峰值为 10,000，断开后归零。50 条私聊送达 p95 为 15.35 ms，100 个本机 WebSocket 入队样本的 p95 为 0.188 ms。 [独立进程实测基线](../../../perf/baseline/im.json)

源码包 `785a3e94` 复测的建连爬升为 34.413 秒。10,000 条认证连接保持 30.006 秒。50 条私聊送达 p95 为 16.223 ms，100 个本机 WebSocket 入队样本的 p95 为 0.213 ms。爬升期间观测到同机另有 Cargo 构建。 [源码包实测回执](../../../perf/baseline/im.json)

`ce9a30b4` 的独立网关复测使用本机 Docker PostgreSQL 17.12 和 Redis 7.4.12。建连爬升 48.289 秒，10,000 条认证连接保持 30.007 秒。50 条私聊送达 p95 为 31.350 ms，100 次本机 WebSocket 入队 p95 为 0.275 ms。设备登记峰值为 10,000，断开后归零。 [复测回执](../../../perf/baseline/im.json)

## 4. mp-server 角色、扩缩与规格

| `MP_ROLE` | 监听 | 启动的 worker | 副本（默认值） | 请求 / 限制（默认值） | HPA 指标 |
|---|---|---|---|---|---|
| `api` | 8080：public、dev、tenant、admin、dist、health | 无 | 3（每 AZ ≥ 1） | 1 vCPU / 1 GiB；上限 2 vCPU / 2 GiB | CPU 60%、`mp_http_inflight` |
| `api`（dist 池） | 8080，仅 `/v1/dist` 路由（ingress 按路径分流） | 无 | 2 | 同上 | 清单 QPS |
| `auth` | 8080：`/oauth2`、`/.well-known`、`/v1/open` | `signing_key_rotation`（与 worker 角色抢同一租约） | 2 | 同上 | CPU、`mp_oauth_token_duration_seconds` |
| `worker` | 8080 仅 health/metrics | `services/mp-server.md` §8.1 全部 worker | 2（PG 租约保证每个 worker 单实例运行） | 2 vCPU / 2 GiB | `mp_outbox_lag_seconds` |
| `im` | 8080 + 8081 WSS | IM fanout | 2 | 2 vCPU / 2 GiB | 连接数 |
| `all` | 全部 | 全部 | 1（单机 / 租户自托管；`ANALYTICS_BACKEND=duckdb` 只允许此形态，DuckDB 读写必须同进程） | 4 vCPU / 4 GiB | — |

部署要求：`preStop` 排空 ≤ 30s；PDB ≥ 1；readiness = `/api/v1/health/ready`；单实例任务由 PG `mp_platform.worker_lease` 租约保证（`services/mp-server.md` §8），不使用 Redis 锁。

## 5. PostgreSQL

| 项 | 默认值 |
|---|---|
| 版本 / 镜像 | PG 17 + pgvector（搜索向量 tier 用） |
| 拓扑 | 1 primary + 1 同步副本（同城） + 1 异步副本（只读查询 / 灾备） |
| 规格起步 | 4 vCPU / 16 GiB / 500 GB NVMe；`max_connections=300` |
| 连接 | pgbouncer transaction pooling，`default_pool_size=20`；**RLS 用 `set_config(..., true)` 事务级**，与 transaction pooling 兼容 |
| 每域角色（`db/roles.sql` [搬]） | `mp_<d>_app`（写）、`mp_<d>_readonly`、`mp_<d>_worker`、`mp_ops_readonly`、`mp_migrator`；登录用户由 IaC 授予成员身份 |
| 连接池按角色 | api：每域 `mp_<d>_app` 池 10；worker：`mp_<d>_worker` 池 5；admin 跨租户读：`mp_ops_readonly` 池 3；只读副本池用于 `tenant.analytics` / `admin.audit.list` |
| 参数 | `shared_buffers=4GB`、`work_mem=16MB`、`wal_level=replica`、`synchronous_commit=on`、`log_min_duration_statement=500ms` |
| 分区 | `audit_log`、`analytics_outbox`、`webhook_delivery`、`release_event` 按月 RANGE；前三者按 `nfr` §6 保留，`release_event` 永久保留；`access_token`、`device_session` 按日 RANGE（保留 8 天）；`partition_maintainer` 预建（日 7 天、月 3 个月） |
| 备份 | §12 |

## 6. Redis

| 项 | 默认值 |
|---|---|
| 模式 | 生产 Sentinel（1 主 2 从 3 哨兵）；单机 / staging 单节点；`RedisConfig::from_env` [搬] 支持 cluster |
| 用途 | 限流、发布快照缓存（Redis 300s + 进程内 10s，发布时主动失效）、清单令牌正缓存 60s、幂等预检、Casbin / 平台设置失效广播、Host 签名重放缓存、OAuth access token 正缓存（撤销时同步删除，**不缓存撤销判定**）、consent_ref / 设备 challenge 等短期状态。逻辑键 `mp:…` 由客户端包装为 `mp:{env}:…`（`services/mp-server.md` §11） |
| 内存 | 2 GiB 起步；`maxmemory-policy volatile-lru`；限流库 `noeviction` |
| ACL | `mp-server` 用户仅 `mp:{env}:*` 前缀；禁 `FLUSH*/KEYS/CONFIG/DEBUG` |
| 降级 | 见 `nfr/slo-capacity-limits.md` §5：Redis 不可用时限流回退进程内固定窗口；清单直接查 PG |

## 7. 对象存储与 CDN

| 桶 | 内容 | 访问 | 生命周期 |
|---|---|---|---|
| `mp-packages` | `packages/{tenant_id}/{app_id}/{version_id}.zip` | worker 写；CDN 经签名 URL 读 | 版本化；tombstone 30 天后删 |
| `mp-files` | 用户文件 `files/{tenant_id}/{app_id}/{owner}/{file_id}` | api 预签名（direct_s3）或代理（proxy_s3） | 版本化；按配额 |
| `mp-exports` | `tmp/`：审计 / 分析 CSV 导出（签名 URL 24h）、用户数据导出（签名 URL 7 天）；`archive/`：审计月分区归档、分析 Parquet 日导出 | 签名 URL | `tmp/` 7 天过期；`archive/` 13 个月（对象锁） |
| `mp-backup` | PG 快照 + WAL | 独立账号；对象锁 35 天 | 35 天 |
| 企业版租户自有桶（D11） | 同 `mp-packages`/`mp-files` 前缀 | 租户提供凭据 → KMS 封装 | 租户策略 |

平台对象键由 `storage::ObjectKey` 生成。调用 `package(tenant_id, miniapp_id, version_id)` 取得版本包键，`user_file(tenant_id, miniapp_id, owner, file_id)` 取得文件键，`export(tenant_id, relative_name)` 取得临时导出键。例如 `export(tenant_id, "audit/daily.csv")` 生成 `tmp/{tenant_id}/audit/daily.csv`。

审计归档使用与文件服务相同的存储模式，独立访问私有 `mp-exports`。生产运维预建此桶并配置 `archive/` 对象锁和生命周期，归档 worker 仅上传和确认对象。审计分区通过迁移属主创建，使用默认的 PostgreSQL READ COMMITTED 隔离级别完成归档。归档回执记录具体对象键，重试使用新键，未被回执引用的对象也按该前缀的生命周期到期。

本地或代理 S3 需要向客户端签发存储 URL 时，为 API 设置 `APP__STORAGE_TRANSFER__BASE_URL=https://files.example.com`。通过 Secret 注入配套的 `APP__STORAGE_TRANSFER__SIGNING_KEY`，密钥至少 32 字节，同一公开来源的服务副本使用相同密钥。将 `/api/v1/storage/transfer` 交给 API 进程处理。入口访问日志使用路径字段，签名查询参数属于访问凭据。代理 S3 从 API 访问内网对象存储。本地分片与对象归属标记写入存储卷，进程重启后使用同一存储目录和签名配置可继续上传。

CDN：源站 `mp-packages`；签名算法以 `services/mp-dist.md` §6 为准：单对象 `?exp=&sig=`，`sig = base64url(HMAC-SHA256(cdn_key, "/" + storage_key + "\n" + exp))`，TTL 10 分钟；Web `webBaseUrl` 前缀签名 `/_s/{exp}/{sig}/{prefix}`，TTL 24h，边缘函数剥离并校验前缀；缓存键不含签名参数；清单永不经 CDN。CORS：`mp-files` 对控制台域名允许 `PUT`（分片上传）；`mp-packages` 不开 CORS（dimina 原生下载）；`/v1/dist/search` 与清单允许 `Origin: null`（API §9）。`STORAGE_BACKEND=direct_s3` 为生产默认值。

同时设置 `MANIFEST_CDN_BASE=https://cdn.example.com/dist`、`CDN_SIGN_KEY_REF` 和 `CDN_SIGN_KEY_ENVELOPE_FILE`。API 启动时读取挂载的二进制密文，以所配 KMS 解封签名密钥。配置文件使用 `[dist]` 的 `manifest_cdn_base`、`cdn_sign_key_ref` 与 `cdn_sign_key_envelope_file`，`APP__DIST__*` 优先级最高。当前本地文件 KMS 用于开发环境。

三项 CDN 配置均留空时，原生清单从 `PACKAGE_BUCKET`（默认 `mp-packages`）签发 600 秒的单对象存储链接。将该私有桶配入当前存储后端的桶列表，并为本地或代理 S3 配置上文的签名传输入口。Web 清单需要 CDN 前缀签名，缺少 CDN 时返回 503。升级已有数据库时，部署前执行 `db/roles.sql`，为 `mp_dist_app` 更新发布快照及两个外部应用标识列的读取授权。

### CDN 边缘签名验收

发布边缘规则前用 [CDN 签名向量](../../contracts/fixtures/cdn-sign-vectors.json) 逐项对照签发 URL、`expires_at` 和每条 `verification` 的结果。向量使用固定的测试密钥。每条校验记录提供请求 URL、Unix 秒和预期是否放行。

1. 校验请求来自已配置的 CDN 来源和路径范围。单对象链接读取查询参数 `exp` 和 `sig`，前缀链接从 `/_s/{exp}/{sig}/` 读取这两段，并取得拼接后的完整资源路径。当前时间达到 `exp` 时返回 403。
2. 单对象 MAC 使用 `"/" + storage_key + "\n" + exp`。前缀 MAC 使用含末尾斜杠的目录键，在真实目录边界比对。有向量所示的资源查询参数时，签名仍绑定目录和对象路径。资源路径逐段解码一次，以校验后的对象键访问源站。
3. 使用 HMAC-SHA256 和无填充 Base64URL，以恒定时间比对签名。只有校验通过的请求进入缓存和源站，缓存键使用已校验的资源键。过期或目录不匹配时按向量拒绝。

轮换时为签发服务与边缘校验器分发同一组当前密钥、上一把密钥和 Unix 激活时间。用新密钥签发，边缘仅在激活后 600 秒内接受上一把密钥的签名。Web 前缀链接即使还有剩余有效期，也须在旧密钥退役后刷新。轮换验收需核对第 5 分钟仍可用、第 10 分钟边界拒绝和第 11 分钟仍拒绝，并确认同一时点的新链接通过。

## 8. Typesense / ClickHouse / NATS

| 组件 | 生产默认值 | 说明 |
|---|---|---|
| Typesense 27 | 3 节点 Raft，2 vCPU / 4 GiB 各 | 别名 `{prefix}miniapps_{tenant}` → 物理索引 `…_g{n}`（`services/mp-search.md` §3）；mp-server 持服务端 key，租户过滤由 `FilterBuilder` 注入，不下发 scoped key；不备份，可重建 `admin.search.indexes.rebuild` |
| ClickHouse 24 | 托管或 2 分片 × 2 副本（P4 决定） | 仅按 `toYYYYMM(ts)` 分区，`tenant_id` 为排序键首列（R25）；行级 TTL 取写入时的套餐 `analytics_retention_days` |
| DuckDB | 仅单机 / 租户自托管 | `data/analytics/events.duckdb` 单文件，只允许 `MP_ROLE=all` 单实例 |
| NATS 2 | 可选 3 节点 | 平台 `MQ_BACKEND=nats` 使用 Core NATS。IM updates 通过自己的配置选择 NATS 和可选 JetStream。主题及业务队列边界见 [通知订阅接口](../services/mp-server.md#84-通知订阅接口)。 |

## 9. 入口、WAF、TLS、租户自定义域名

| 项 | 默认值 |
|---|---|
| TLS | 1.3 优先、1.2 兼容；HSTS 1 年；证书 cert-manager + ACME（平台域名通配） |
| WAF | SQLi/XSS 基线及请求体限制。包上传路由 ≤ `max_total_pkg_mb`+10%，其余 ≤ 2 MB。通用路由每 IP 120/60s，清单路径的独立额度与 `DIST_MANIFEST_RPM_PER_IP` 对齐。 |
| 安全头 | 前端 Nginx 加 CSP（`default-src 'self'`，连接 `api.<domain>`）、`X-Content-Type-Options`、`Referrer-Policy` |
| 租户自定义域名（`tenant_domain`） | 流程：`tenant.domains.create` → DNS TXT `_mp-verify.<domain>=<verify_token>` → `:verify`（`verified`，通知 PlatformOps `domain.issue_cert`）→ 运维用 cert-manager 为该域名建 `Certificate`（ACME HTTP-01，经平台 ingress）→ 证书就绪后 `admin.domains.activate` 写 `cert_ref`（K8s Secret 名）→ `state=active`。v1 证书签发与续期（T-30d）由 cert-manager 负责，mp-server 不运行 ACME worker；失败告警 `A-ACME-FAIL`。`kind=console` 指向租户控制台，`kind=auth_issuer` 作为 OIDC issuer（企业版） |
| ICP | 境内对外域名备案后解析 |

清单入口可通过 `DIST_MANIFEST_RPM_PER_TOKEN`、`DIST_MANIFEST_RPM_PER_IP` 和 `DIST_MANIFEST_RPM_PER_HOST` 设置每分钟的正整数额度。默认分别为 60、1200 和 20000。多实例使用 `HTTP_RATE_LIMIT_BACKEND=redis` 和相同的 Redis 地址、环境命名空间。Redis 不可用时沿用按实例数拆分全局额度的进程内限流。

代理部署时，用 `TRUSTED_PROXIES` 列出可转发来源的代理 IP，使用逗号分隔。入口代理需从实际连接来源构造或追加单一 `X-Forwarded-For` 头。API 从连接对端沿地址链向外解析，在第一个未受信的地址处停止。直连请求使用连接对端地址。

## 10. 配置与密钥注入

[搬: `AppConfig::load()`]：`config/default.toml` → `config/{RUN_MODE}.toml` → `config/local.toml` → `APP__*` 环境变量。每环境差异：

| 键 | local | staging | production |
|---|---|---|---|
| `RUN_MODE` | development | staging | production |
| `MP_ROLE` | all | `api,auth` / `worker`（2 个 Deployment） | api / auth / worker（/ im） |
| `STORAGE_BACKEND` | local 或 direct_s3（MinIO） | direct_s3 | direct_s3 |
| `SEARCH_ENGINE` | none / typesense | typesense | typesense |
| `ANALYTICS_BACKEND` | none / duckdb | clickhouse | clickhouse |
| `MQ_BACKEND` | basu | basu | basu（nats 可选） |
| `AUDIT_BACKEND` | db | db | db（+quickwit 镜像可选） |
| `HOST_SIGN_WINDOW_SECS` | 300 | 300 | 300 |
| `MIN_SDK_VERSION` | 0.1.0 | 发布列车值 | 发布列车值 |
| `OTEL` feature | 关 | 开 | 开，采样 10% |

搜索 worker 的样例以 `SEARCH_INDEXER_BATCH=500`、`SEARCH_MAX_ATTEMPTS=10` 和 `SEARCH_OLD_INDEX_RETENTION_HOURS=24` 运行。可以降低领取批量并调整每行死信阈值。旧索引至少保留 24 小时，调整窗口会作用于后续退役。索引前缀未设置时按环境生成，需沿用既有命名空间时设置 `SEARCH_INDEX_PREFIX`。相同配置也可写到 TOML 的 `[search]`，以 `APP__SEARCH__*` 覆盖扁平变量。

缓存的 Redis 物理前缀默认为 `mp:{RUN_MODE}:`。例如 `REDIS_KEY_PREFIX=mp:staging:` 让搜索和 HTTP、协议限流使用同一部署命名空间。也可在 TOML 的 `[redis]` 中设置 `key_prefix`，扁平环境变量优先于文件，`APP__REDIS__KEY_PREFIX` 优先于扁平变量。需要沿用历史物理键时使用 `REDIS_KEY_PREFIX=mp:`。

分析 worker 默认每轮领取 1,000 行，已投递的 outbox 至少保留 7 天。单实例 DuckDB 开发环境可使用 `ANALYTICS_BACKEND=duckdb ANALYTICS_DUCKDB_DIR=data/analytics`。本地 ClickHouse Compose 可使用 `ANALYTICS_BACKEND=clickhouse CLICKHOUSE_URL=http://127.0.0.1:28123 CLICKHOUSE_DATABASE=mp_analytics CLICKHOUSE_USER=mp_analytics`，并从本地服务配置注入 `CLICKHOUSE_PASSWORD`。生产集群另设置 `CLICKHOUSE_CLUSTER`。

部署可通过 `ANALYTICS_FLUSH_BATCH=500 ANALYTICS_OUTBOX_RETENTION_DAYS=14` 降低单批量并延长已投递记录保留期。所有运行分析和分区 worker 的实例使用同一保留值。TOML 键 `[analytics].flush_batch` 和 `[analytics].outbox_retention_days` 也接受优先级更高的 `APP__ANALYTICS__*` 覆盖。

密钥：引导凭据（`DATABASE_URL`、`REDIS_URL`、S3、`JWT_SECRET_*`、`CRON_AUTH_TOKEN`、日志 HMAC key）由 external-secrets 同步为 K8s Secret 挂环境变量；业务密钥（`OAUTH_SIGNING_KEY_REF`、`CDN_SIGN_KEY_REF`、`tenant_key`、TOTP DEK）只存 KMS 引用，进程运行时经 `SecretPort` 解封；镜像与 values 文件中禁止明文（CI gitleaks）。启动时校验所有必填键，缺失即退出（fail-fast）。

控制台签名配置由 Secret 设施成组注入。为 `JWT_SECRET_DEV`、`JWT_SECRET_TENANT` 和 `JWT_SECRET_OPS` 各生成一份独立的随机密钥，每份至少 32 字节。三项也可通过 `[jwt.console]` 下的 `secret_dev`、`secret_tenant`、`secret_ops` 设置，或通过 `APP__JWT__CONSOLE__SECRET_*` 覆盖。任一已配置组出现缺项、长度不足或两面重复时，进程在监听前退出，错误只列配置项名称。

分发凭据和限流的默认环境配置如下。对应 TOML 字段见默认配置的 `[dist]` 节。扁平环境变量覆盖 TOML，`APP__DIST__*` 具有更高优先级，例如 `APP__DIST__LAUNCH_CHECK_RPM_PER_DEVICE`。

```dotenv
HOST_SIGN_WINDOW_SECS=300
HOST_SIG_REPLAY_TTL_SECS=600
MANIFEST_TOKEN_TTL_DAYS=30
MANIFEST_TOKEN_OVERLAP_DAYS=7
LAUNCH_TICKET_TTL_HOURS=24
DIST_MANIFEST_RPM_PER_TOKEN=60
DIST_MANIFEST_RPM_PER_IP=1200
DIST_MANIFEST_RPM_PER_HOST=20000
DIST_LAUNCH_CHECK_RPM_PER_DEVICE=30
```

每个分发副本使用相同配置。清单令牌按每 24 小时一天计算，部署设置作用于后续签发和轮换。将重叠期设为 0 会在轮换时使旧令牌到期。已有票据和未轮换清单令牌继续按库内截止时刻校验。滚动更新先应用核心迁移 `0090`，旧进程在切换前使用原有默认值。

本地开发可用 `KMS_BACKEND=local` 和 `KMS_LOCAL_KEY_FILE=/secure/path/development-kms.key` 启用文件 KMS。密钥是恰好 32 字节的原始二进制文件，可用 `umask 077` 和 `openssl rand -out development-kms.key 32` 在仓库外的私有目录生成。保留同一文件以便重启后解开已有密文。配置也接受 `[kms]` 下的 `backend` 与 `local_key_file`，以及优先级更高的 `APP__KMS__BACKEND` 与 `APP__KMS__LOCAL_KEY_FILE`。显式设置的 `RUN_MODE` 和 `--env` 均须为 `development`，否则服务在读取密钥文件和连接依赖前退出。

#### Vault Transit

预发和生产可选择 `KMS_BACKEND=vault`。下面是使用独立密钥的配置示例，`KMS_VAULT_TOKEN` 由部署 Secret 注入。

```dotenv
KMS_BACKEND=vault
KMS_VAULT_ADDR=https://vault.example.internal
KMS_PUSH_CREDENTIAL_WRAP_REF=vault:im-push
KMS_TENANT_KEY_WRAP_REF=vault:im-tenant
IM_JWT_WRAP_KEY_REF=vault:im-jwt
DEVICE_CERT_SIGNING_KEY_REF=vault:im-device-cert#1
```

- 加密密钥预创建为 `aes256-gcm96`，签名密钥为 `ed25519`。控制台令牌需要 `transit/encrypt/im-push` 的 `update` 权限。独立 IM 网关令牌只需要 `transit/decrypt/im-push` 的 `update` 权限。
- Auth 令牌需要解封 IM JWT、加解封租户派生密钥所对应的权限，以及 `transit/keys/im-device-cert` 的 `read` 和 `transit/sign/im-device-cert` 的 `update` 权限。JWT 签发方和独立网关以现有方式分别取得同一份 HS256 密钥。
- 默认挂载为 `transit`。可用 `KMS_VAULT_MOUNT` 和 `KMS_VAULT_NAMESPACE` 指定挂载及企业命名空间。使用私有 CA 时，将 PEM 文件挂载到进程可读路径并设置 `KMS_VAULT_CA_FILE`。发布模式要求 HTTPS。
- Vault 保留密文的密钥版本。已有文件 KMS 密文切换到 Vault 前，需要通过原密钥解封，再通过 Vault 重封装。证书签名固定具体 Ed25519 版本，变更版本时同步更新证书验证方的信任配置。 [Vault Transit 接口](https://developer.hashicorp.com/vault/api-docs/secret/transit)

设备注册使用 `KMS_HOST_KEY_WRAP_REF` 解封宿主签名密钥，并用 `KMS_TENANT_KEY_WRAP_REF` 封装租户派生密钥。开发环境可分别用 `local:host-signing` 和 `local:tenant-derivation`，宿主签发方须用同一个宿主引用。两个字段也支持 `[kms]` 及 `APP__KMS__` 配置层。引用和相应密钥须保留，供服务重启后解封。

宿主推送凭据使用 `KMS_PUSH_CREDENTIAL_WRAP_REF`，也可设置 `[kms]` 的 `push_credential_wrap_ref` 或 `APP__KMS__PUSH_CREDENTIAL_WRAP_REF`。开发环境示例为 `local:push-credential`。缺少 KMS 提供者或引用时，凭据管理返回 1003。

服务通过 `security::kms::KmsEnvelope` 注入 KMS。调用 `kms.wrap("local:host-wrap", &secret).await?` 后持久化返回的密文，读取时调用 `kms.unwrap("local:host-wrap", &ciphertext).await?`。解封要求同一密钥引用，明文缓冲区在释放时清零。开发信封由版本、随机 nonce 和 AES-256-GCM 认证密文组成。

## 11. 升级与回滚

1. CI 产出镜像 digest + `contract_release_id` + 迁移版本（BOM）。
2. `Job mp-migrate`：`mp-migrate check`（lock 门禁）→ `up`（expand-only）→ `roles.sql` → `rls.sql`；失败则停止发布（迁移独立于应用版本，向后兼容旧 pod）。
3. staging 自动部署 → 冒烟（登录、上传、清单、token）→ Playwright 子集。
4. production 金丝雀：`api` 1 个 pod 10% 流量 15 分钟 → 50% 30 分钟 → 100%；判据：5xx 率 ≤ 基线 + 0.1pp、清单与 `launch.check` p95 ≤ SLO、`mp_oauth_token_failures_total` 不增。
5. 回滚：`helm rollback`（≤ 5 分钟）；数据库只回滚应用不回滚 schema（expand-only 保证旧版本可跑）；contract 阶段迁移（删列 / 删表）单独发布，至少隔一个列车。
6. SDK 兼容：发布前 `MIN_SDK_VERSION` 不得跳过兼容窗口（API §8）。
7. 冻结：错误预算耗尽（`nfr` §2）只允许修复发布。

### Casbin 域切换（核心迁移 0080）

升级窗口内先停止旧 API 实例和 `sync_casbin_policies`，再运行核心迁移，随后启动使用 UUID 域的 API 和同步工具。迁移错误会列出有歧义或无法归属的规则 ID、类型和域值。历史启动写入的 `default` 也需要能映射到实际租户。依报错修正租户或规则配置后重新执行迁移。

回到仍按域名读取策略的应用版本时，在恢复旧实例之前执行 0080 的反向迁移。它按租户当前的域名恢复规则。 [数据库规则](../db/schema.md)

## 12. 备份与灾备

| 数据 | 方式 | RPO（默认值） | RTO（默认值） |
|---|---|---|---|
| PG（全部 `mp_*` schema） | 连续 WAL 归档（pgBackRest / WAL-G）+ 每日全量快照；保留 35 天；每月 1 份保留 13 个月 | 0（同步副本）/ ≤ 5s（异步） | 30 分钟 |
| S3 `mp-packages` / `mp-files` | 版本化 + 跨区域异步复制（企业版可选） | ≤ 15 分钟 | 4 小时 |
| Typesense / ClickHouse | 不备份；从 PG / `analytics_outbox` 重建 | 可重建 | 24 小时 |
| Redis | 不备份 | 不保证 | 5 分钟（空实例） |
| KMS / 配置 / IaC state | 版本化 + 跨账号复制 | 0 | 1 小时 |

恢复流程（单集群 PITR）：确认时间点 T → 冻结写（ingress 返回 1003）→ 恢复到隔离集群 → 校验（行数、`version_code` 序列连续、`release` 活动槽唯一）→ 重放删除水位（`mp_user.state=deleted`、tombstone、consent 撤销在 T 之后的记录从审计补回）→ 切换连接 → 失效 Redis 清单缓存 → 搜索 / 分析重建 → 复盘记录实测 RPO/RTO。每日自动恢复最新快照到隔离环境跑校验查询；每季度演练一次。

## 13. 事故分级与 runbook 索引

| 级别 | 定义 | 响应 |
|---|---|---|
| SEV1 | 清单 / token 端点大面积失败 > 10 分钟；数据泄露；数据丢失超 RPO | 5 分钟；IC + 后端 + 安全 |
| SEV2 | 单面降级、SLO 快速燃烧、签名失败激增、scrubber 命中 | 15 分钟 |
| SEV3 | outbox 积压、单租户问题 | 工作时间 4h |
| SEV4 | 告警噪声、文档 | 下迭代 |

| Runbook | 触发告警（`ops/observability.md` §6） | 要点 |
|---|---|---|
| RB-01 SLO 快速燃烧 | A-SLO-BURN-FAST | 关联最近发布 BOM → 回滚优先 |
| RB-02 清单 / 启动检查失败激增 | A-MANIFEST-5XX、A-HOST-SIG、A-MANIFEST-TOKEN | 区分清单令牌（批量过期未轮换、误吊销）、Host 签名（key 轮换未同步 / 时钟）、PG、Redis；清单可降级读 PG |
| RB-03 outbox 与审计归档 | A-OUTBOX-LAG、A-AUDIT-ARCHIVE | 按域看 `mp_outbox_lag_seconds{domain}`；死信规则按域（搜索 attempts ≥ 10、webhook 6 次后 `failed`、分析反序列化失败直接标 flushed），不手删。审计归档失败时检查 `mp-exports` 的写入、读取元数据权限和 worker 日志，恢复后由 worker 重试。 |
| RB-04 PG 复制 / 切换 | A-PG-REPL | 同步副本断开降级为异步需 IC 批准；切换后跑校验 |
| RB-05 OAuth 签发失败 | A-OAUTH-FAIL | KMS 解封、JWKS `current` 存在、时钟；紧急轮换走审批 |
| RB-06 Webhook 大量失败 | A-WEBHOOK-FAIL | 单客户端 → disabled 并通知；全局 → 出口网络 |
| RB-07 包校验卡住 | A-VALIDATE-STUCK | worker 存活、S3 可达、超时任务重入队 |
| RB-08 审核超 SLA | A-REVIEW-SLA | 通知租户 / 平台审核负责人 |
| RB-09 日志泄漏 | A-SCRUBBER-HIT | SEV2：定位字段 → 热修分类 → 隔离日志 |
| RB-10 搜索 / 分析不可用 | A-SEARCH-DOWN、A-ANALYTICS-LAG | 降级 ILIKE / daily_snapshot；恢复后 rebuild / backfill |
| RB-11 证书续签失败 | A-ACME-FAIL | DNS / 验证路径 / 速率限制 |
| RB-12 时钟偏差 | A-CLOCK-SKEW | 签名窗口 ±300s 受影响；修 NTP，不回拨 |
| RB-13 凭据撤销 | 设备会话仍有效、撤销任务积压或 IM 断连迟滞 | 按任务原因核对作用域、完成时间和通知。 [撤销手册](#rb-13-凭据撤销) |

演练：PITR 每月（staging）/ 每季度（prod 隔离副本）；Redis 全失 + PG 切换 每大版本前；密钥轮换 每季度；SEV1 桌面推演 每半年。

### RB-13 凭据撤销

| 原因 | 生效点 | 凭据动作与恢复方式 |
|---|---|---|
| R2 用户封禁或删除 | 状态事务提交 | 撤销该用户的 refresh 族、访问令牌、设备会话、宿主会话和授权，清空设备绑定。解封后重新登录和授权。 |
| R4 设备吊销或换钥 | 设备事务提交 | 撤销该设备的 refresh 族、对应访问令牌、设备会话和清单令牌。换钥时通过设备登记返回新清单令牌。 |
| R5 宿主用户退出 | 宿主退出事务提交 | 撤销该用户在当前宿主的宿主会话及相关设备、refresh 族和访问令牌，清空绑定。已有小程序授权继续有效。 |
| R7 租户封禁 | 暂停状态先拦截请求，worker 分批处理存量 | 撤销租户的 refresh 族、用户及客户端访问令牌、设备会话。暂停期间清单返回 3301。恢复后仍有效的原清单令牌沿用到期时间。 |
| R8 宿主封禁 | 暂停状态先拦截请求，worker 分批处理存量 | 撤销该宿主的 refresh 族、对应访问令牌、设备会话和清单令牌。恢复宿主后原清单令牌返回撤销状态。 |
| R1 单项授权撤销 | MVP3 | 撤销该用户对单个小程序的授权和对应凭据。 |
| R3 小程序挂起 | MVP1 | 保留同意记录，撤销该小程序的 refresh 族及访问令牌。 |
| R6 租户禁用 scope | MVP3 | 从同意记录中移除该 scope，撤销包含该 scope 的凭据。 |

用授权只读账号在 `psql` 设置 `tenant_id` 后查看任务。以 PostgreSQL 的任务状态和凭据撤销时间判断是否生效。

```sql
SELECT id, reason, state, created_at, done_at
FROM mp_auth.revocation_job
WHERE tenant_id = :'tenant_id'::uuid
ORDER BY id DESC
LIMIT 20;
```

R7 与 R8 可在多个批次间保持 `pending`。每批最多处理 1,000 个 refresh 族，最后一批写入 `done_at`。任务长时间停在 `pending` 时检查 `oauth_revocation` 租约和 worker 日志。worker 重启后接着处理仍有效的存量族。

Redis 已配置时，在部署命名空间的 `mp:revocation` 订阅可观察完成通知。IM 网关使用同一命名空间的 `mp:im:revoke` 触发复核，并每 30 秒执行一次 PostgreSQL 兜底扫描。通知携带任务 ID 和原因。排查 IM 断连时以任务 ID 对照数据库，再核对客户端是否收到 `SESSION(REVOKED)` 和 WebSocket 1008。账号和令牌检查使用服务正常鉴权入口。 [认证撤销设计](../services/mp-auth.md#10-撤销链)
