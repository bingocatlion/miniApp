# Web IM 群聊验收入口和回环证书

`start:acceptance --group` 原先走私聊入口，启动回执缺少群信息。接入原生探针后，在 Homebrew OpenSSL 4.1.0 优先的环境中，Auth 正常签发凭据，原生 SDK 在建立 WSS 时报 SDK 1000。系统 LibreSSL 下同一套二进制可以连接。检查两个程序生成的证书发现，OpenSSL 默认沿用了 `CA:TRUE`，而系统 LibreSSL 没有启用 CA。

本机网关生成证书时显式声明 `basicConstraints=critical,CA:FALSE`，保留 `127.0.0.1` 的 IP SAN。原生进程继续用本轮生成的证书验证 TLS，Chromium 继续固定本轮 SPKI。`--group` 经真实 Auth 和 Wire2 后才公布群信息，第三个账号也获得独立浏览器窗口。

复验执行 `pnpm --filter @mp/im-web test:acceptance:group`。检测证书的服务器用途和 IP SAN，连续启动两轮，核对测试账号、在线群消息、断线补齐、离群访问和重入历史边界，再核对本轮资源全部回收。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-group-acceptance-entry.json)
