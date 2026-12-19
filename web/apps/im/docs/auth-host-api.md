# Web IM 身份宿主接口

Web 页面通过同源 `/api/im-auth` 调用身份宿主。宿主在服务端保管 Host Key，以 `X-Host-Key`、`X-Host-Ts`、`X-Host-Sign` 按仓库 `HostSignature` 合同签名设备注册、挑战和设备会话请求。浏览器只生成 Ed25519/X25519 私钥，并把设备签名交给宿主；Host Key、`mpdv_` 和用户密码不会写入静态产物或服务日志。

同源宿主为每条发往 Auth 或 Dist 的设备签名请求生成独立的 `request_id`，将其加入上游 URL 和规范签名串。同一秒内内容相同的设备请求各有自己的签名，原有重放检查仍拒绝重复提交的签名。

## 浏览器 API

Auth 的 `surfaces::native_login` 已挂入 `mount_all`，受限角色 PostgreSQL/HTTP 合同验证正确密码绑定设备与当前会话。真实 Chromium 回归覆盖三账号 Auth/Wire2、登录拒绝、首次及在线撤销、登出复登、多标签和跨账号私聊缓存隔离。 [浏览器身份验收回执](../../../../openspec/changes/standalone-web-im/evidence/local-browser-identity-acceptance.json)

错误密码返回 401/1100。五次错误后正确密码需要验证码，同源宿主保留 401/1104。邮箱账号会在当前设备租约和已证明的设备会话上进入验证码登录。输入验证码成功后重置失败计数。十次失败锁定十五分钟并返回 429/1005，验证码也受同一锁定约束。短信渠道仍待接入。

设备名额按当前租户套餐执行，无显式套餐时采用默认十台。首次绑定会在用户行锁下统计活跃设备，超限返回 1206；已绑定设备可复登。两个新设备竞争最后一个名额时只允许一个绑定成功。当前会话已绑定 A 时，B 的密码无法直接切换其用户，返回 403/1103；应先调用 logout，完成新一轮设备证明和会话签发，再登录 B。原令牌保持撤销状态，设备公钥保留。

| 页面请求 | 宿主调用的现有 Auth/Dist 合同 | 页面响应 |
|---|---|---|
| `POST /devices` `{publicKey, device:{id,platform,sdkVersion}}` | `POST /v1/dist/device:register` | `{deviceKeyRef}` |
| `POST /devices/{deviceKeyRef}/challenge` `{}` | `POST /oauth2/device:challenge` | `{challenge,issuer}` |
| `POST /sessions` `{deviceKeyRef,challenge,signature}` | `POST /oauth2/device:session` | `{deviceSession,expiresIn,boundToUser}` |
| `POST /sessions/native-login` `{deviceSession,loginId,password}` 或 `{deviceSession,loginId,otp}` | `POST /oauth2/native:login`，`Authorization: Device …` | `{userRef}` |
| `POST /sessions/native-otp` `{deviceSession,loginId,purpose}`，用途为 `register` 或 `login` | `POST /oauth2/native:otp`，`Authorization: Device …` | `{queued,expiresIn}` |
| `POST /sessions/native-register` `{deviceSession,loginId,loginIdKind:"email",password,otp}` | `POST /oauth2/native:register`，`Authorization: Device …` | `{userRef,username}` |
| `POST /sessions/logout` `{deviceSession}` | `POST /oauth2/session:logout`，`Authorization: Device …` | `{}` |
| `POST /sessions/inspect` `{deviceSession}` | `GET /oauth2/session`，`Authorization: Device …`，无请求体 | `{deviceKeyRef,userRef?,expiresAt}` |

Auth/Dist 成功回执使用标准 `data` envelope；宿主解包并转换 snake_case 到浏览器 camelCase。设备注册返回的 manifest token 不用于 IM，宿主不向浏览器转发。Auth challenge 的签名输入为 base64url challenge 解码后的 32 字节，紧接原样 Auth issuer UTF-8 字节。新登记的设备先取得未绑定凭据，再由 `oauth.native.login` 绑定账号。`boundToUser` 表示本次设备凭据签发时是否已有账号绑定，页面登录仍以完整的账号登录回执为准。

每个浏览器 Auth 请求各有 10 秒时限，涵盖连接、响应头和完整 JSON 正文。超时后浏览器显示「身份服务响应超时，请重试」。已进入验证码步骤时，用户可在同一租约内重新获取验证码，或返回登录释放租约。密码和验证码只在用户提交时发送。若服务端已提交注册但浏览器未收到结果，用户可以用已注册账号登录。

首次认证失败通常会释放设备租约。签发时明确未绑定的凭据如果收到密码登录的成功响应头，但浏览器无法读取有效账号回执，页面保持聊天关闭，并用本轮原凭据退出 Auth。Auth 确认原凭据已撤销后，设备租约才释放。撤销无法确认时，页面提供「重试结束登录」，用户只需重试退出，退出完成后可主动提交新登录。

同源宿主先用密码登录请求携带的原凭据调用 `GET /oauth2/session`，读取 Auth 确认的设备和绑定状态。自动结束登录仅适用于该进程最近一次签发给该设备的未绑定凭据，且签发时间距请求不足 60 秒。宿主用有容量上限的内存摘要核对凭据。宿主直接发现下游连接提前关闭，随后又收到上游有效的登录成功回执时，使用本轮凭据调用已有 Auth 退出接口。

同一进程串行处理该设备的会话签发和密码登录。原请求或退出仍在处理时，同设备请求可收到 HTTP 409，用户可重试。退出回执不明且原凭据仍有效时，下次设备签发先重试退出，确认后才签发新凭据。会话检查的 401 只确认原凭据已经失效，凭据过期后设备绑定可能仍存在。代理已经收完宿主响应、跨进程、以及上游提交结果未知的情况仍待验收。

登录页的「注册账号」在同一个设备租约内请求验证码、重发和完成绑定。`queued` 表示 Notify 邮件任务已提交。收到邮件后，在第二步输入六位验证码和密码。错误验证码可以在当前设备会话内重试。「返回登录」会释放租约并清除页面持有的待注册凭据。注册后使用新账号打开 IM，会话页中的「我的用户名」可以直接分享给联系人。

注册和登录邮件由配置了 `MAIL_TRANSPORT=smtp` 的 `MP_ROLE=worker` 进程派发。worker 使用 `SMTP_URL` 和 `MAIL_FROM_DOMAIN`，这些配置由服务端持有。验证码登录的公开请求回执也适用于未找到账号的邮箱，页面按同一流程提示查收。浏览器验收使用隔离 Notify 队列，邮件派发合同另以回环 SMTP 验收。 [邮件配置](../../../../docs/detailed-design/services/mp-notify.md#8-配置)

```ts
const registered = await owner.authenticate(identity.deviceId, async () => {
  const pending = await beginNativeRegistration(host, identity, {
    loginId: registrationEmail,
    device: { id: identity.deviceId, platform: 'web', sdkVersion: '0.1.0' },
  });
  const otp = await readCodeFromForm(pending.otpExpiresIn);
  return completeNativeRegistration(host, pending, { otp, password });
});
```

```ts
const initial = await owner.authenticate(identity.deviceId, () => attemptNativePasswordLogin(host, identity, input));
if ('kind' in initial) {
  const pending = await owner.continueAuthentication(() => sendNativeLoginOtp(host, initial));
  const otp = await readCodeFromForm(pending.otpExpiresIn);
  const recovered = await owner.continueAuthentication(() => completeNativeOtpLogin(host, pending, { otp }));
  openImSession(recovered);
}
```

所有页面调用使用 JSON POST、`mode: same-origin`、`credentials: same-origin` 和 `cache: no-store`。浏览器可跟随同源重定向，跨源重定向会在发送请求前被拒绝。`VITE_IM_AUTH_HOST_PATH` 接受以单个 `/` 开头的同源路径前缀，禁止路径中出现反斜杠、控制字符、查询串或片段。宿主校验精确 `Origin`、限制请求体、固定 Auth/Dist 上游和速率。生产环境由同源 HTTPS 反向代理提供 `/api/im-auth`。本地 Vite 代理默认转发到 `127.0.0.1:4180`。 [同源回归](../../../../openspec/changes/standalone-web-im/evidence/local-web-tweb-release-boundary.json)

### 当前设备授权

`inspect` 只读取当前授权，不签发或续期令牌。上游合同为 `GET /oauth2/session`。设备尚未绑定用户时合法回执不含 `userRef`。浏览器在登录、重连和手动检查时同时核对 `userRef` 与本轮登记的 `deviceKeyRef`。任一不匹配或收到 401 时清除本轮已认证视图。401 收到后即按失效处理，并取消尚未完成的正文读取。当前设备面板只接收 `expiresAt`。

Wire2 确认作用域后，页面先查询一次 Auth，确认仍绑定同一原生账号，再打开聊天。401、绑定清除或账号变化触发失效；初次查询遇到 403、429、5xx、网络错误或畸形回执时关闭待发布的 SDK，保留登录并显示连接重试。连接就绪后每 15 秒检查一次，同一实例不重叠请求，临时探测错误保持当前会话。

身份宿主以连接对端地址为单位，在每个 60 秒窗口分别限制请求。设备注册、证明、登录和验证码等准入操作合计允许 30 次。公开运行配置、IM 凭据和退出合计允许 30 次。设备状态复核允许 120 次。超过对应额度返回 HTTP 429，Auth 上游继续执行账号和验证码的业务限流。

确认授权失效后立即移除聊天端口，停止检查并关闭 SDK。页面清空 Noise 副本和设备令牌，等 SDK 清理完成再释放标签租约，显示重新登录提示。待查询期间退出或切换账号会让旧结果失效。已持久化的服务端历史在重新认证后仍可读取，未发送的页面草稿销毁。

后台标签的计时器可能由浏览器节流。前台 Auth 检查周期为 15 秒，网关仍在服务端验证授权。断线重连通过 `getConfirmedImScope` 观察 Wire2 作用域；需要替换链路时通过同一 Auth 设备连接，在同步后复核账号和设备。 [私聊重连回执](../../../../openspec/changes/standalone-web-im/evidence/local-private-reconnect.json)

### Web Push 订阅

同源 `POST /api/im-auth/web-push/subscription` 复用已连接浏览器的 `deviceSession`。宿主从部署设置确定 `wireAppRef`，只向固定的独立网关转发订阅字段和 `Authorization: Device …`。网关以原始会话对应的浏览器设备和账号作为所有者。查询只返回 `{publicKey, version, enabled}`，VAPID 公钥采用 base64url。新会话的 `version` 可以为空。响应禁止缓存。

| `action` | 附加请求字段 |
| --- | --- |
| `status` | 无 |
| `enable` | `endpoint`、`p256dh`、`auth`、新的 UUID `version`、查询得到的 `previous` 或 `null` |
| `disable` | 查询或浏览器待退订记录中的 UUID `version` |

同一浏览器重新登录后，状态查询可能返回 `version: null`，但旧会话的订阅仍有效。用户重新启用时，先正常提交。收到 409 后可带原浏览器缓存的版本作为 `previous` 重试，沿用本次的新版本。网关确认应用、账号和设备相同，且当前 Auth 会话的签发时间更新，才转移订阅。打开新会话时，客户端先让旧版本停止显示通知，等收到新版本回执后再启用。

退订失败或回执丢失时，浏览器按应用、账号和设备密钥保留原 UUID。用户复登后可用新 Auth 会话重试同一版本。网关只允许订阅所属会话或同范围内较新的 Auth 会话退订。退订成功和同版本重放均返回 `enabled: false` 及原版本。停用记录归入完成退订的会话，旧会话无法凭原版本重新登记。收到回执后，浏览器释放原 PushManager 订阅并清除待退订记录。若旧版本已被替换，则返回 409。

例如已经连接的页面可读取当前订阅状态。

```ts
const response = await fetch('/api/im-auth/web-push/subscription', {
  method: 'POST',
  credentials: 'same-origin',
  cache: 'no-store',
  headers: { 'content-type': 'application/json' },
  body: JSON.stringify({ action: 'status', deviceSession: authenticated.deviceSession }),
});
```

`401` 表示设备授权不可用。`409` 表示请求与当前订阅版本或其所有者冲突，或尝试用已停用的版本重新登记。重试同一次操作时沿用原 UUID。浏览器订阅密钥仅用于登记，服务端加密保存。

宿主设置 `IM_WEB_PUSH_GATEWAY_ORIGIN` 后，公开配置增加 `browserPush` 标记。对应网关配置 `IM_WEB_PUSH_VAPID_KEY_FILE`（P-256 PKCS#8 DER）、`IM_WEB_PUSH_STORAGE_KEY_FILE`（32 字节原始密钥）、`IM_WEB_PUSH_SUBJECT` 和逗号分隔的精确 HTTPS `IM_WEB_PUSH_ORIGINS`。多个网关节点使用同一套密钥。

私有推送服务需要额外信任证书时，可为网关设置 `IM_WEB_PUSH_CA_FILE` 指向 PEM 文件。该证书只用于推送服务的 HTTPS 校验，网关仍按配置的精确来源发送。 `pnpm --filter @mp/im-web test:acceptance:push-subscription` 在隔离浏览器和本地可信 HTTPS 推送服务上验收订阅接口、离线派发和重试。

已连接且支持闭页通知的浏览器先查询订阅状态。用户点击「开启消息通知」后，浏览器注册 Worker 并调用 PushManager，以网关返回的 VAPID 公钥登记。Worker 的本地绑定只保存订阅版本与 Auth 到期时间，关闭通知或退出时清除。Worker 显示通用提醒，通知地址的消息序号放在 URL 片段。页面按当前账号的会话列表重新解析不透明会话地址，再读取已授权的消息历史。

通知点击时，Worker 优先把地址和订阅版本交给同源 IM 标签页。页面校验 Worker 来源和地址格式，在订阅绑定锁内核对本地版本与有效期，再沿用现有会话授权流程。绑定不匹配时页面明确拒绝，Worker 停止处理该点击。明确的 IM 标签页在 1.5 秒内未响应时，Worker 复核当前版本与有效期，再导航该标签页。首页和公用登录页只在接受 IM 地址后复用。没有可复用的标签页时，Worker 打开消息地址。 [订阅版本回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-push-version-page.json)

本地运行栈就绪后，可用临时 Chrome 配置、原生 PushManager 和 FCM 复跑退订回执丢失及关页收件。退订用例在网关提交后丢弃浏览器回执，核对复登后释放旧订阅，再开启通知并关闭聊天页。关页用例读取实际 Worker 展示的通知，随后从真实 Worker 向已打开的网页交付地址。旧版本应被拒绝，当前版本应聚焦原消息，重复交付应保留原历史记录。夹具最后关闭通知并取消本轮订阅。系统通知中心的点击行为单独验收。 [当前 FCM 回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-push-version-native-fcm.json)

```sh
MP_TEST_WEB_PUSH_VENDOR=chromium node --test \
  --test-name-pattern='recover a committed push opt-out|should enroll from the notification toggle' \
  web/apps/im/scripts/browser-push-subscription.integration.test.mjs
```

## 本机启动

身份宿主仅监听 loopback；Host Key 只从服务进程环境读取：

```sh
IM_WEB_ORIGIN=http://127.0.0.1:4173 \
IM_AUTH_ORIGIN=http://127.0.0.1:8080 \
IM_DIST_ORIGIN=http://127.0.0.1:8080 \
IM_AUTH_ISSUER=https://127.0.0.1 \
IM_HOST_KEY_ID=hk_local \
IM_WIRE_APP_REF="$IM_WIRE_APP_REF" \
IM_HOST_SIGNING_KEY_HEX="$IM_HOST_SIGNING_KEY_HEX" \
pnpm --filter @mp/im-web start:host
```

先由本机安全配置提供 `IM_HOST_SIGNING_KEY_HEX`，再启动服务；不要把密钥写进命令历史或 `VITE_*` 变量。另一个终端运行 `pnpm --filter @mp/im-web dev`。设置只适用于本地开发；测试和正式环境必须由受信配置提供可验证的 Auth issuer、有效 Host Key 与用户登录策略。

启用单对象预签名直传时，在 Web Auth 宿主配置 `IM_ATTACHMENT_UPLOAD_ORIGIN`。同源 `POST /api/im-auth/config` 增加公开的 `attachmentUploadOrigin`，例如 `https://uploads.example.test`。该值必须为无路径的 HTTPS 源，并与网关签发地址的源一致。本地验收也接受环回 HTTP 源。浏览器按这个值校验网关签发的暂存地址。对象存储的签名密钥留在网关。

关闭直传时先撤下宿主的 `IM_ATTACHMENT_UPLOAD_ORIGIN`，确认公开配置省略该字段，并让已打开的网页刷新后获取新配置。继续保留同源 Auth 会话配置与原附件私有桶。完整操作见 [独立部署与回退](../README.md#独立部署与回退)。

宿主验收：`pnpm --filter @mp/im-web test:host`。签名合同回归使用 `docs/contracts/fixtures/host-sign-vectors.json` 中的共享向量。UI 侧合同由 `src/auth/identityHost.test.ts`、`src/auth/httpAuthDeviceSessionHost.test.ts` 和 `src/auth/LoginScreen.test.tsx` 覆盖。

## 浏览器设备保存

登录页通过 `getOrCreateBrowserDeviceKeys()` 读取当前网页 origin 的 `mp-im-browser-device-v1` IndexedDB。数据库只保存设备 UUID、不可导出的 Ed25519 CryptoKey pair 和独立 Noise 私钥，不保存账号密码、`mpdv_` 或 IM JWT。密钥生成和保存持有同名 Web Lock，两个标签首次登录会复用同一个设备；只有事务提交后才允许注册设备。存储不可读、密钥损坏或缺少 Web Locks 时返回明确错误，不偷偷换一个设备重试。

账号会话仍只存在内存。成功退出覆盖当前会话的 Noise 字节副本，持久化设备身份保留，供重新登录使用。该持久化方案依赖受信同源脚本环境，不保证抵御同源脚本已被攻破的情形；清除网站数据会丢失设备身份。账号缓存隔离的其余边界仍须验收；单活动标签的连接拥有关系由下述独立机制验证，不能由设备密钥共享测试代替。

真实 Chrome 回归：`pnpm --filter @mp/im-web test:device`，覆盖刷新后的签名、公钥/设备号/Noise 一致、私钥导出拒绝、存储损坏拒绝和双标签首次初始化。

消息会话另由 `BrowserSessionOwner` 在 Auth 请求前取得持久设备租约，避免两个标签同时操作该设备。占用时第二页不发起注册或挑战，原页退出或关闭后可以重试。正常退出依次关闭 IM、撤销 Auth、释放租约。当前设备退出和 Auth 复核各有 10 秒时限，覆盖响应正文。退出请求报错后，客户端使用原凭据调用 `/sessions/inspect`，收到 401 后完成退出。原会话仍有效或检查失败时保留设备租约，并在已关闭的工作区之外提供重试入口。 [标签协调](browser-session-coordination.md)

## 独立 Web IM 的 WASM 候选包

当前阶段使用已生成并通过导出检查的 `pkg-web`，Rust WASM 构建已恢复。恢复构建后，先通过 `pnpm --filter @mp/im-web preflight`，再从完整仓库根目录用 Bash 生成独立候选包。群聊、附件和会话操作使用 `im`，生产通话另需显式启用 `p2p`。

```sh
source sdk/scripts/setup-wasm-toolchain.sh
setup_wasm_toolchain
CARGO_BUILD_JOBS=2 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 \
  wasm-pack build sdk/bindings-wasm --dev --target web --out-dir pkg-web-candidate \
  --no-default-features --features im,indexeddb,js,client-storage-indexeddb,p2p --locked
pnpm --filter @mp/im-web verify:sdk:standalone "$PWD/sdk/bindings-wasm/pkg-web-candidate"
```

`verify:sdk:standalone` 检查候选目录中 39 个 `MessagingClient` 的 JavaScript 方法及对应 WASM 函数导出。检查包括平台连接、已确认身份、更新订阅、联系人搜索、资料验证、发件箱回执、已读和断线。附件检查覆盖范围读取及分片直传取消，通话检查包括公钥操作。预检用候选包的浏览器默认入口在本地初始化已检查的 WASM，核对实际导出。候选包与当前运行使用的 `pkg-web` 分开保存。装配候选包后，还需用 `test:sdk` 检查 SDK 平台入口，运行真实 Auth、Wire2、附件和生产设备加密通话验收，再核对发布体积、源码与许可材料。

macOS 必须使用 LLVM C 编译器和归档工具。若曾以 Apple `ar` 生成错误 ring 缓存，参照 [编译工具链记录](../../../../docs/bugfix/BugFix-20261128-wasm-host-browser.md)。

## IM 运行时配置与凭据

`POST /api/im-auth/config` 返回 `{wireAppRef}`，缺少配置返回 503；不返回 Host Key 或签名密钥。浏览器按 `VITE_IM_AUTH_HOST_PATH` 拼接 `/config`，读取完整响应的时限为 10 秒。失败后可用当前设备会话重试连接。SDK 使用当前网页 origin 调用固定 `POST /oauth2/im:credentials`，身份宿主仅转发 Device/Bearer 及 SDK/设备证明所需头，并保留 Auth 的标准 envelope 和 HTTP 状态。Vite 开发代理已覆盖默认前缀及固定凭据路径；自定义前缀由同源反向代理映射至现有 Auth 宿主入口。

`IM_AUTH_ORIGIN` 是服务端传输地址，`IM_AUTH_ISSUER` 是租户授权的 HTTPS 主机标识。真实 Auth 只接受该主机或 443 端口，不应把随机 HTTP 监听端口放入签名 issuer。代理在回环传输时保留配置的 issuer Host，采用有界 Node HTTP 传输；生产 HTTPS 仍按系统 CA 验证。示例的 `127.0.0.1` issuer 必须由本地种子创建的授权域支持。

登录成功后 React 调用 `createBrowserImRuntime`，通过公开 WASM 平台入口配置连接，再读取实例级 `getConfirmedImScope()`。会话服务以现有的 Auth 查询验证当前原生账号绑定，通过后显示在线。退出先关闭 SDK 实例再撤销原生设备会话。密码和短期令牌均不持久化。

`pnpm --filter @mp/im-web test:browser:compat` 包含初始授权检查，复用 Chromium 与 WebKit 的真实页面和设备密钥流程，在 Auth HTTP 及 Wire2 SDK 边界使用夹具，验证查询未返回时保持连接中、401 后清理实例及显式复登。
