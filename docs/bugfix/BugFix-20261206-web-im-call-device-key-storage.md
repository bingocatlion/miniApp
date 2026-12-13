# WebKit 通话设备私钥的包装存储

Playwright WebKit 可在内存中执行 X25519 密钥协商。直接将密钥对象写入 IndexedDB 后，页面刷新时读取该对象的请求超时。设备通话改为在 Web Crypto 中通过不可导出的 AES-GCM 密钥包装 X25519 私钥。刷新后以不可导出的方式解包，校验应用、账号、设备及公钥的绑定。

宿主工厂在设备 Auth 核验后取得懒加载接口，可以读取公钥副本及执行设备密钥协商。修改存储记录或跨账号复制会导致解包失败，已有密钥不会被静默替换。会话退出后不能继续加载或使用原句柄。 [浏览器验收](../../openspec/changes/standalone-web-im/evidence/local-web-call-device-key-storage.json)
