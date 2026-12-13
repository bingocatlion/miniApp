# 聊天记录中的附件

规范 Wire2 PLAIN 历史通过现有 `getHistory` 返回媒体内容。独立 Web 适配器将图片、视频、音频和文件投影到 `PrivateMessage.attachment`，保留正式文件 ID、文件名、MIME 和十进制字节数字符串。消息正文保留媒体附言，无附言时，会话摘要和回复引用显示文件名。

页面把文件名按文本显示。卡片显示媒体类别和大小，HTML 等主动内容归类为普通文件。未知消息类别沿用现有提示，单条附件字段不完整时其余历史仍可读取。

```ts
const page = await privateMessaging.getHistory('dm:41:42', { limit: 50 });
for (const message of page.messages) {
  if (message.attachment) {
    console.log(message.attachment.kind, message.attachment.sizeBytes);
  }
}
```

SDK 提供 `MessagingClient.downloadWire2Attachment`。浏览器通过 Auth 为已连接设备建立专用 Wire2 文件连接，每次请求由网关校验当前消息访问权限。每段最多 256 KiB，SDK 对照消息元数据检查返回的范围、总大小、MIME 和字节数。浏览器在用户点击后读取，并在切换会话或取消时放弃请求。

WASM 源码提供 `MessagingClient.downloadWire2AttachmentRange`，网页适配层在生成包暴露该方法时提供 `readAttachmentRange`。起点和终点均为包含在内的十进制字节位置。原生 SDK 将指定区间按 256 KiB 上限分片，每片校验边界、总长、MIME 和字节数。 [范围读取回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-attachment-range-sdk.json)

支持范围读取时，原生播放器使用当前预览分配的随机同源地址。Worker 将单一 HTTP 范围转交给发起请求的窗口。首段最多 256 KiB，后续只在播放器消费响应时继续读取，每次可请求最多 1 MiB。每次 SDK 请求使用一条认证文件连接，按最多 256 KiB 的 Wire2 请求逐片复核授权与元数据。旧页面未声明批量能力时，Worker 按 256 KiB 转交。响应禁止缓存。关闭预览、切换会话或读取权限失效时，页面回收地址并终止待处理的读取。旧 SDK 或 Worker 不可用时，客户端沿用授权的整文件预览。 [Service Workers 规范](https://www.w3.org/TR/service-workers/#dom-fetchevent-clientid)

媒体 Worker 按文档最初加载的地址选择作用域。从 `/im/` 范围加载时，新登记使用 `/im/`，即使根作用域空闲。从 `/im` 或登录页加载时，切换会话只改变地址栏，当前文档仍使用根作用域。所需作用域已由其他应用登记时，查看器直接使用授权的整文件预览。 [作用域验收](../../../../openspec/changes/standalone-web-im/evidence/local-web-media-document-scope.json)

文件网关暂时返回 503 时，播放器对原区间短暂等待后重新授权读取一次。成功时继续使用原播放地址，持续失败时显示播放错误并提供当前可用的下载操作。关闭预览或取消该范围会结束等待。

图片使用安全的媒体类型预览，音视频由浏览器检查格式支持后显示原生播放控件。浏览器报告格式可用但实际解码失败时，弹窗立即释放预览 URL，焦点移到「下载原文件」。下载通过当前会话重新读取，使用 `application/octet-stream` 以原始文件名和字节保存。关闭弹窗会终止未完成的读取并恢复原按钮焦点。没有读取导出的客户端保留附件基本信息，并提示当前版本的限制。 [解码失败的浏览器用例](../scripts/browser-reply-jump.test.mjs)

等待预览期间离开附件卡片会取消读取。迟到的数据不会打开弹窗或移动输入焦点，可重新选择「预览」。留在同一张卡片上选择「下载」时，页面会取消预览，按当前权限读取并保存原文件，焦点留在下载按钮上。单独请求的下载可继续完成。

读取完成或发生可重试错误时，如果焦点仍在即将消失的「取消读取」按钮上，焦点回到发起读取的按钮。已经移到输入框或其他控件的焦点保持原位。

文件网关返回 `404 ATTACHMENT_NOT_AVAILABLE` 后，网页关闭当前文件的预览，释放预览和下载用的对象 URL，并恢复原按钮焦点。存储暂时不可用时保留现有预览，用户可重新请求原文件。普通群权限失效的会话更新会立即移除该会话的附件卡片和预览。

页面更换当前附件的读取端口或字节元数据时，会终止未完成的读取，关闭查看器并释放旧对象 URL。读取能力撤回后，键盘焦点回到保留文件信息的附件卡片。恢复读取后重新预览会走当前端口。 [浏览器验证](../../../../openspec/changes/standalone-web-im/evidence/local-web-attachment-reader-scope.json)

播放器退出时会暂停播放并清空已加载的媒体源。这个行为也适用于读取授权被撤回或解码失败。 [播放结束回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-attachment-playback-release.json)

```ts
const attachment = page.messages.find((message) => message.attachment)?.attachment;
const transfer = new AbortController();
if (attachment && privateMessaging.readAttachment) {
  const bytes = await privateMessaging.readAttachment(attachment, transfer.signal);
  console.log(bytes.byteLength);
}
```

```ts
if (attachment && privateMessaging.readAttachmentRange) {
  const last = BigInt(attachment.sizeBytes) - 1n;
  const end = last < 4095n ? last : 4095n;
  const firstBytes = await privateMessaging.readAttachmentRange(
    attachment, { start: '0', end: String(end) }, transfer.signal,
  );
  console.log(firstBytes.byteLength);
}
```

原生 SDK 的同步投影保留规范媒体消息并继续应用同页的后续 PTS，旧兼容缓存显示媒体附言或文件名。当前生成的 WASM 包可读取已有附件的私聊历史。实时同步、网页授权读取和发送需要包含新导出的 WASM 构建。页面按生成包实际提供的能力显示附件操作。

## 发送附件

输入栏支持选取、粘贴和拖入文件。待发送文件随账号及会话隔离。点击发送附件时，输入栏的文字作为该文件的附言，已确认分片的字节数用于显示进度。上传期间可以取消；上传中断后可修改附言，使用同一个文件操作重试，页面采用本次 SDK 报告的进度。

分片直传失败后，页面保留已确认的检查点。用户在重试读取本地文件期间取消时，网页按原会话及上传句柄请求释放暂存分片，并丢弃迟到的文件读取结果。交给 SDK 后，由 SDK 处理上传中的取消。 [分片重试取消回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-attachment-multipart-preparation.json)

普通上传、代理分片、预签名上传和预签名分片的完成回执可返回 `verified_mime_type`，值来自已确认的服务端附件记录。例如原始字节与回执均为 `audio/webm` 时，SDK 用音频消息发送。旧网关回执省略该字段时，SDK 把 WebM 作为普通文件发送。重试已确认的上传时，网关返回原文件 ID 和原有类型。

剪贴板提供文件列表时按该列表入队。列表为空时读取其中可用的文件项目。浏览器同时提供两种表示时每个文件只入队一次，普通文字走浏览器默认粘贴。 [剪贴板回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-clipboard-filelist.json)

每个附件须大于 0 B 且不超过 32 MiB。一次选择、粘贴或拖入多份文件时，合规文件照常进入当前会话的待发队列。输入区列出被拒绝的文件名，已暂存文件和草稿保留。

文件已确认且消息提交结果未知时，页面显示「附件提交结果待确认」，继续使用原消息标识查询耐久回执。选择「重试附件」会复用已确认的文件引用、原附言及原消息标识。用户切换会话时，各会话的待发项和草稿仍各自保留。 [附件重试与取消回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-attachment-submit-recovery.json)

一条附件回执临时读取失败时，附件维持原状态并在后续核对。同轮已经可读的文本、其他附件和消息修订继续按各自回执更新。 [附件回执隔离](../../../../openspec/changes/standalone-web-im/evidence/local-web-attachment-receipt-isolation.json)

代理存储暂不可用时，文件网关返回 `503 ATTACHMENT_STORAGE_UNAVAILABLE`。文件预留记录保持待校验，文本仍可收发并取得已读。存储恢复后，使用相同上传操作重新读取和校验真实存储字节，才确认原文件 ID。验收将 503 限定于本轮测试桶，浏览器走真实 Auth 和 Wire2 收发文本，原生 SDK 验证附件上传重试。 [存储中断回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-attachment-store-outage.json)

当附件回执查询仍在等待时，后续消息可先结算。每条消息只保留一次进行中的回执查询，附件回执返回后按原消息标识结算。 [附件慢回执验证](../../../../openspec/changes/standalone-web-im/evidence/local-web-attachment-slow-receipt.json)

SDK 使用同一个 UUIDv7 关联上传和发件箱。256 KiB 以内使用认证代理上传，更大的文件默认按 256 KiB 分片，最大 32 MiB。部署启用单对象预签名直传时，大于 256 KiB 的文件通过浏览器 PUT 到配置的 HTTPS 对象存储源。环回 HTTP 仅用于本地联验。上传完成后由网关核对对象大小和 SHA-256，再确认文件引用。消息状态以发件箱回执和同步历史为准。

如果 PUT 已写入对象但客户端未收到回执，同一 UUIDv7 重新申请上传不会覆盖已写入的暂存对象。条件 PUT 返回 412 后由网关读取并核验原对象，确认成功才提交消息。

```ts
const uploads = privateMessaging.attachmentUploads;
if (uploads) {
  const id = privateMessaging.createClientMessageId();
  const controller = new AbortController();
  const confirmed = await uploads.upload('dm:41:42', id, file, controller.signal, showProgress);
  await uploads.queue('dm:41:42', id, confirmed, '文件说明');
}
```

浏览器使用 `uploadWire2Attachment` 和 `queueWire2Attachment`。本地验收覆盖前端文件交互、原生 SDK 对真实 WSS 和 MinIO 的普通上传、分片续传及发件箱重放。单对象预签名路径使用网页实际 PUT 实现与原生 SDK 联验。使用更新后的 WASM 完成全部浏览器上传验收及对象存储分片直传仍待完成。

真实浏览器附件用例在私聊和群聊各发送四类文件。普通文件略大于 5 MiB，测试在第一片成功后拦截第二片，确认网页提供重试。恢复连接后验证第二片与第一片使用同一上传会话，收件人下载字节的 SHA-256 与原文件一致。附件入口和完整 Docker 矩阵均要求两层 SDK 导出包含 `abortWire2MultipartAttachment`。 [分片矩阵回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-browser-multipart-matrix.json)

`native-attachment-transfer.integration.test.mjs` 默认用 Chromium 执行 PUT，设置 `MP_BROWSER_ENGINE=webkit` 可复跑同一条真实 MinIO 合同。两种浏览器均覆盖首次 PUT 成功、回执丢失和原对象的条件重试。

配置实际 Auth、迁移、网关和专用测试依赖，将 `IM_NATIVE_GROUP_PROBE_BIN` 指向已编译的 `group_operations_native`，并构建 Web 静态目录后，可从工作树根目录复跑存储故障。将 `MP_BROWSER_ENGINE` 设为 `webkit` 可切换到 Playwright WebKit。

```sh
MP_BROWSER_ENGINE=chromium node --test \
  --test-name-pattern='should keep private text and read receipts live' \
  web/apps/im/scripts/native-attachment-transfer.integration.test.mjs
```

本地验收运行 `web/apps/im/scripts/browser-received-media.integration.test.mjs`。测试从已有 Chromium、隔离的 Auth、WSS、PostgreSQL 和 MinIO 启动。使用实现媒体联验模式的 `group_operations_native` 作为 `IM_NATIVE_GROUP_PROBE_BIN`。原生客户端向私聊和普通群各发送四种媒体，收件方逐字节校验，群外账号的下载被拒绝。浏览器使用现有生成包打开已提交的私聊历史，再在窄屏复登检查。

`pnpm --filter @mp/im-web test:browser:compat` 通过 SDK 测试接口向页面提供附件字节，验证 Chromium 窄屏下的图片解码和普通文件保存。`native-attachment-transfer.integration.test.mjs` 通过真实 WSS 运行原生范围读取并比较完整字节。

媒体 Worker 使用请求页面的实际来源和 IM 路径校验分段读取。回归覆盖 HEAD、非 IM 路径和跨来源窗口。 [媒体范围回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-push-version-page.json)

WebM 回归通过 Chromium 录制器生成 VP8 视频和 Opus 音频。音频输入为带时间戳的 PCM，播放前检查离线解码结果。Chromium 和 Playwright WebKit 使用各自播放器验收，下载时逐字节核对原件。 [录制回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-webm-pcm-fixture.json)

通过 SDK 预检后，`pnpm --filter @mp/im-web test:acceptance:browser-attachments` 验证私聊及群聊的实际网页收发。收件人打开 32×32 PNG，关闭后确认焦点返回预览按钮且临时地址失效，再下载原件并比对 SHA-256。两种会话使用同一套收件断言。 [图片预览回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-received-image-preview.json)
