# BF-20261210-WEB-266 预览失败时保留下载取消焦点

在图片预览中启动原件下载后，用键盘聚焦「取消读取」。向实际浏览器解码器提供损坏图片，旧版自动把焦点移到尚不可用的下载入口，按 Enter 无法取消本轮读取。

查看器仍释放旧对象地址并显示解码错误。已经聚焦的取消按钮保留焦点，按 Enter 中止本轮下载。取消后焦点回到下载入口，访客可重新按当前授权下载。

Chromium 和 Playwright WebKit 复验实际解码失败、取消和迟到数据丢弃，并逐字节比对重试所得原件。读取由受控 SDK 提供。真实浏览器附件入口仍等待包含所需导出的 WASM 包。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-preview-download-cancel-focus.json)
