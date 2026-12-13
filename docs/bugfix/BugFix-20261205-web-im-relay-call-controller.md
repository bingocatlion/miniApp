# 网页通话信令与媒体协调

WebRTC 媒体层和设备信令原先分别验收。浏览器在写入本地描述时可能提前产生 ICE，此时网关还未确认邀约或应答。换设备或挂断时，也需要让异步协商立即退出。

每通通话使用自己的双方设备、网关句柄和媒体实例。控制器校验入站信令，引导宿主加密或解密，并把提前到达的 ICE 交给对应队列。收到远端终态立即关闭本地会话。晚于挂断的采集结果由媒体层停止轨道。

单测覆盖提前 ICE、跨设备事件和权限提示期间结束。Chromium 与 Playwright WebKit 通过受控加密信令及真实 Coturn 验证音视频 RTP、选中双中继及挂断回收。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-relay-call-controller.json)
