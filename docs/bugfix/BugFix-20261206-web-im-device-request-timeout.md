# 远程退出和设备名单的等待上限

远程退出请求挂起时，浏览器持续禁用设备操作。后续 Auth 设备名单请求挂起时也会一直加载。

两条请求分别使用 10 秒浏览器等待上限。到期中止等待，退出结果按当前名单核对，名单读取失败时允许手动刷新。已收到响应头但正文未完成时，仍会报告超时。 [Fetch 标准](https://fetch.spec.whatwg.org/) [DOM AbortController 标准](https://dom.spec.whatwg.org/#interface-abortcontroller)

两个浏览器验证了退出和首次名单依次挂起，再经手动刷新恢复。退出请求始终只提交一次。Auth 适配器测试覆盖响应正文超时。 [设备请求超时回执](../../openspec/changes/standalone-web-im/evidence/local-web-device-request-timeout.json)
