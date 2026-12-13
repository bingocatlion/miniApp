# tweb 交付来源和 Web Auth 同源边界

原矩阵核对了校验清单，却允许内容被替换后重算摘要。现在把 `TWEB_SOURCES.md` 和 `LICENSE` 与工作树中受检文件、源码归档中的原始成员逐字节比对，并扫描浏览器实际可加载的资产。受控测试构造了两种来源偏差和一个异常 Worker。

身份宿主适配器将输入路径拼接到登录请求中。浏览器会重新解释部分字符，也会跟随跨源重定向。修复后，适配器拒绝异常路径，Fetch 限制为同源。同源 307 仍保留原 POST。浏览器用虚拟账号复现并确认没有请求到达第二个测试源。

[分发和同源回执](../../openspec/changes/standalone-web-im/evidence/local-web-tweb-release-boundary.json)
