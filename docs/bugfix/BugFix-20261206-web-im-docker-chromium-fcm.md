# 在干净 Linux Docker 中验收 Chromium 原生 FCM 推送

原有 Docker Web Push 验收使用回环 HTTPS 接收端，覆盖加密、503 重试和 410 停用。请求原生 Chromium 关页验收时，新建 Docker 项目的就绪回执缺少 FCM 来源，无法进入原生订阅流程。

新入口只给本轮独立网关配置 FCM，并生成独立的 VAPID 与订阅存储密钥。验收复用实际 Auth、Wire2 和 Service Worker 的关页收件用例，同时核对静态包及镜像摘要。复跑曾观察到 Chromium 在 Docker 清除账号目录后重新生成配置文件。浏览器配置现存放在独立的宿主机临时目录，在浏览器退出后清理。运行密钥、账号文件和 Compose 资源继续由 Docker 入口回收。

已验证 Chromium 原生登记、退订后重新登记、复登后更新订阅版本、无正文关页通知、从通知地址定位原消息和第三账号拒绝。加载通知后的窗口消息由测试触发，系统通知栏点击与原生 Safari 继续跟踪。 [Docker 原生推送回执](../../openspec/changes/standalone-web-im/evidence/local-web-docker-chromium-fcm.json)
