# 迟到的附件预览会打断聊天输入

编号 `BF-20261206-WEB-182`。影响私聊与群聊的附件查看。

点「预览」后回到输入框时，原先的读取完成即打开弹窗，导致正在写草稿的用户失去焦点。Chromium 复现时，迟到的图片弹窗在继续编辑后出现。

预览开始时聚焦发起按钮。在卡片内仍可切到「取消读取」。离开卡片会中止这次预览并丢弃返回数据，打开前也会核对当前焦点。重新预览正常解码，Escape 关闭后回到发起按钮。普通下载可在切回输入框后继续保存原字节。

浏览器回归覆盖 Chromium 和 Playwright WebKit 的晚到结果、草稿与输入焦点、再次预览和原生音视频播放。 [预览焦点回执](../../openspec/changes/standalone-web-im/evidence/local-web-attachment-preview-focus.json)
