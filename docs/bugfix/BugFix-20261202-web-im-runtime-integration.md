# BF-20261202-WEB-03：独立 Web IM 真实身份运行链路

代理模拟未覆盖 issuer Host、正式迁移版本、Redis 挑战装配和 SDK 凭据固定入口。实际回归依次复现主机不匹配、入口 404、启动迁移拒绝和挑战依赖错误。

身份代理保留授权 issuer Host，提供固定凭据转发及仅返回公开 app ref 的配置。运行夹具采用正式 mp-migrate、显式 Redis、受限服务登录和 WSS；libpq options 使用百分号编码空格。账号种子限定 development，幂等三账号，首次才交付随机凭据。

新 SDK 实例作用域初版将对象序列化为 Map（appId undefined），改用 JSON compatible 序列化和十进制 ID；读取实例字段而非全局诊断。共享 Cargo 二进制曾被其他构建替换，联验改用专用副本和摘要。

验证：宿主 6、种子与 sample-app 5、前端 30；浏览器身份 1、Wire2/实例隔离 2、React 生命周期 1、SDK 基线 2 项通过。回执在 `openspec/changes/standalone-web-im/evidence/local-browser-identity-wire2.json`。

群、附件、多标签协调、完整 Docker 交付和其余登录安全边界继续保持未完成。

## 本机依赖匹配与交互启动

浏览器夹具原本只核对数据库 URL 的 loopback 主机和 Docker 标签，不能证明 URL 指向的端口就是 SQL 初始化/清理所用容器。新合同先以端口不匹配和非本机/非专用绑定 RED，校验 URL 协议、主机、容器标签、所有发布地址及所选端口后 GREEN。该校验用于全部真实浏览器夹具及交互入口。

交互入口沿用 20 GiB 预检，启动控制、凭据白名单、生命周期及失败清理合同通过；本机实际启动因余量不足返回 insufficient_disk_space，未降低门槛或启动服务。原生联验与完整 Docker 交付仍分别记账。

持久化队列补充实测：丢弃真实服务发回发送者的帧，接收者已看到消息而本地仍 queued；刷新复登后原 ID 的条目获得确认，双方历史各一条。另以真实出站帧阻断验证 Alice 队列在退出/登录 Carol 时不被消费，恢复 Alice 后才提交。测试原先漏掉切换账号必须 logout 的合同，修正为正常退出流程，未改变队列隔离断言或 Auth 绑定规则。
