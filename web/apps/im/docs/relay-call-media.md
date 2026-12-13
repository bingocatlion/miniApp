# 网页设备通话与 TURN 媒体

`BrowserRelayCall` 协调一个已选定设备的通话。它使用当前 `MessagingClient` 的 `openWire2P2pCall` 句柄及 `getWire2TurnGrant`。由宿主提供经过审查的设备加密组件。加密组件需验证通话 ID、双方完整设备坐标及信令类型，返回已认证的 SDP 或 ICE。

浏览器宿主可以向 `createBrowserImRuntime(session, callCipher)` 提供该组件。所有必需导出均存在时，已认证运行时提供 `calls`。调用方通过 `calls.listen` 开启来电订阅和短期端点的续期，用 `listDevices` 发现对端，再通过 `openCall` 创建同一设备的控制器。事件处理函数返回 `true` 表示该邮箱项可确认，尚待处理的邀约应返回 `false`。处理期间通过回调的 `AbortSignal` 检查订阅是否退役，及时返回并由宿主另外维护用户交互。释放订阅会停止轮询、关闭媒体并撤销当前端点。换连接时旧端点和媒体随同退役。

同设备重连确认新连接后，聊天和通话订阅立即切换。原端点由原连接单独注销，最多等待 5 秒后释放浏览器句柄。退出时运行时等待本次会话拥有的连接清理后再释放 Auth 管理器。 [重连与注销回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-call-retirement-reconnect.json)

独立聊天界面会使用运行时的 `calls`，并自行维护订阅。集成宿主可使用 `<App callCipher={createReviewedDeviceCipher} />`，按当前会话创建经过审查的适配器。同一入口也接受现有的 `BrowserCallCipher` 实例。有通话端口时，已选私聊的顶栏显示通话入口。目录仅显示当前应用下该联系人登记的中继设备。设备名称用于界面，信令加密上下文只使用通话 ID、双方应用、账号和设备坐标。

预创建的实例和 `BrowserCallCipherFactory` 都在确认 SDK 通话导出和当前 Auth 绑定后启用。工厂同步接收只读的 `{ appId, userId, deviceRef }`、认证运行时的 `AbortSignal` 和异步 `loadDeviceKey`。退出或撤权会结束加载器及已发放句柄的密钥协商权限。同设备的已确认 Wire2 重连沿用本次适配器。通话初始化期间 Auth 暂不可用、工厂返回空值或创建失败时，本次运行的通话入口保持关闭。聊天仍通过自身的 Auth 核验后才可用。

```tsx
import App from './App';
import type { BrowserCallCipherFactory } from './sdk/browserRelayCall';

const createReviewedDeviceCipher: BrowserCallCipherFactory = (scope, lifetime, loadDeviceKey, directory) =>
  reviewedDeviceKeyStore.createCallCipher({ scope, lifetime, loadDeviceKey, directory });

root.render(<App callCipher={createReviewedDeviceCipher} />);
```

`reviewedDeviceKeyStore` 由集成宿主提供。对于已发布设备公钥的集成，可以将 `createPublishedDeviceCallCipher` 传给 `App`。该实现按当前目录读取发送和接收设备的公钥，并通过 RFC 9180 Auth HPKE 加密 SDP 和 ICE。 [RFC 9180](https://www.rfc-editor.org/rfc/rfc9180.html#section-5.1.3)

独立静态包默认提供 `createStandaloneBrowserCallCipher`。SDK 具备通话和公钥目录导出时，浏览器在登记中继端点和发送信令前确认自己的公钥。证明最多有效 10 分钟，也受 Auth 会话到期时间约束。当前证明剩余 120 秒以内且 Auth 允许延长其有效期时，浏览器生成新的 X25519 密钥并递增证明版本。首次发布和轮换按同一设备跨标签页串行运行。新密钥先写入 IndexedDB，再发布签名证明。发布中断后，其他标签页或刷新后的工作区可以复用同一把待发布密钥。

新信令要求两端公钥的剩余有效期覆盖 60 秒邮箱时限和 5 秒提交余量。发布结果不明时，浏览器回读同一设备的公钥和版本，确认已提交后继续。旧私钥只用于仍有效的精确历史版本，读写本地记录时移除过期项。原格式可能缺少签名期限，第一次轮换时用旧证明的最长 10 分钟补足保留窗口。 [轮换回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-call-key-rotation.json)

`loadDeviceKey()` 懒加载当前作用域的包装密钥记录，返回 X25519 公钥副本和 `deriveBits(peerPublicKey)`。已有签名证明的历史信令用 `loadDeviceKey(verifiedLocalPublicKey)` 加载精确的本端密钥。初次存储通过 Web Crypto 包装私钥，使用不可导出的 AES-GCM 密钥绑定账号、设备及公钥。恢复时解包为不可导出的密钥，已有记录被破坏时拒绝加载。宿主负责核验对端的加密公钥，并通过经审查的信令加密实现使用派生结果。

密钥句柄还提供 `prove(revision, expiresAt)`。它使用本次会话的 Auth Ed25519 签名器证明本地 X25519 公钥、所有者、版本号和 Unix 秒过期时间。版本和时间使用规范十进制字符串，退出后旧句柄也不能签名。带公钥目录导出的 SDK 会提供 `directory`，宿主可用 `directory.publish(proof)` 发布当前设备证明，用 `directory.get(accountId, deviceId, revision)` 读取并验证公钥。省略版本读取当前公钥，指定版本用于离线信令。支持 `getWire2OwnCallKeyRevision` 的 SDK 还提供 `directory.ownRevision()`，首次发布前返回 `'0'`。读取 Auth 会话绝对到期时间可调用 `directory.authorizationExpiresAt()`。目录操作在同设备重连后使用新连接，并丢弃旧连接的结果。 [签名向量](../../../../docs/contracts/fixtures/wire2-call-device-key-proof.json)

密文从一字节版本开始，随后是发送和接收密钥的两个大端 64 位版本号，然后是 HPKE 封装公钥和密文。关联数据认证通话 ID、信令类型、有方向的两端设备坐标和版本。每条信令单独封装。同一通话重投原密文时，控制器沿用既有去重和终态处理规则。

用户选择语音或视频呼出，或在来电界面选择接听、视频接听或拒接。语音仅请求麦克风，视频也请求摄像头。原邀约要等接听或拒接有回执后才能确认。通话结束事件会关闭来电或媒体窗口，并阻止原邀约重新弹出。弹窗支持 Escape、键盘操作和焦点还原。界面根据 WebRTC 的连接状态显示连接中或通话中。

网页先通过当前设备的适配器验证邀约及双方坐标，再显示来电和读取联系人名称。验证失败时释放本地句柄，保留邮箱项的待处理状态。验证期间收到远端结束事件时立即结束等待，随后返回的验证结果无法重新打开来电。接听复用同一份已验证的邀约，用户操作前不请求 TURN 或媒体。

来电尚未提交应答时，采集失败会返回原来电界面，用户可以重新接听、改用语音或拒接。重试沿用原通话句柄及已经验证的邀约和 ICE。原来电的等待时限继续生效。

```ts
const runtime = await createBrowserImRuntime(session, reviewedDeviceCipher);
const stop = runtime.calls?.listen({ onEvent: handleAndConfirmCallEvent, onError: showCallError });
// 宿主退出通话工作区时调用 stop，退出 IM 时调用 runtime.close()。
```

呼出使用 `invite(capture)`，接听使用 `accept(offer, capture)`。宿主在用户操作后传入媒体采集函数。在线订阅及原邮箱批次的应答、ICE 和终态可交给 `receive(event)`。控制器在解密之前检查通话和设备，按到达顺序处理应答与 ICE，等邀约或应答得到发送回执后再提交本地候选。远端轨道通过 `onTrack` 通知界面。

本地挂断调用 `hangup()`，拒接调用 `reject()`。登录态失效以及工作区退出时调用 `close()`。关闭立即释放本地媒体和待处理候选，权限弹窗延后返回的媒体也会释放。已经处理的离线事件仍由调用方用原邮箱批次确认。

邀约或应答已提交但发送请求未取得回执时，控制器先关闭本地媒体，再用原通话句柄尝试挂断。同时将原发送错误交给调用方。 [回执丢失验证](../../../../openspec/changes/standalone-web-im/evidence/local-web-call-description-receipt.json)

```ts
const wire = await messaging.openWire2P2pCall(callId, peer.accountId, peer.deviceId);
const call = new BrowserRelayCall({
  callId, local, remote: peer, wire, cipher,
  getGrant: () => messaging.getWire2TurnGrant(),
  onTrack: showRemoteTrack,
  onError: showCallError,
});
await call.invite(() => navigator.mediaDevices.getUserMedia({ audio: true, video: true }));
```

浏览器验收使用两个独立页面、受控公钥目录和信令端口，以及实际的回环 Coturn。原生 SDK 已连到真实 Auth 和独立网关，验证签名公钥目录、轮换前后的设备邮箱和在线信令，以及 Auth 退出后的隔离。原生用例逐字节比对固定信令。网页 HPKE 与真实 Wire2 的端到端联验需要新版 WASM。 [自动发布回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-call-key-renewal.json) [原生目录回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-native-call-directory.json)

`test:acceptance:docker:calls` 运行正式静态入口，使用受限的回环服务和真实生成 SDK。用例将目标设备的真正 WebSocket 关闭，等邮箱持久化后在同一浏览器上下文恢复页面。验证目标设备收到来电和确认邮箱，同账号另一设备不显示来电。两轮通话分别读取两端实际 RTC 的中继候选和音视频 RTP。双引擎矩阵调度此用例，当前冻结 SDK 在两层通话导出预检处停止。 [正式通话预检回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-browser-wire2-matrix.json)
