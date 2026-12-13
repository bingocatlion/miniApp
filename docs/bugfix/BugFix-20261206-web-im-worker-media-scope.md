# BF-20261206-WEB-260 恢复媒体 Worker 的请求页面校验

Worker 区分 IM 标签页和通用入口之后，媒体请求处理器仍使用原来的路径变量。WebKit 的 Service Worker 正常安装并接管页面，处理媒体 HEAD 请求时抛出 `ReferenceError: appPath is not defined`。播放器随即改为整文件预览。

媒体请求使用两个现有的路径规则判断请求页面。跨来源窗口和其他路径返回 404。会话页面按原方式通过 MessagePort 核对媒体令牌，再读取响应元数据和字节。通知点击仍按明确的 IM 路径选择优先窗口。

Worker 测试覆盖已登记会话和共用入口的 HEAD 响应，以及其他页面无权索取媒体元数据。浏览器用例核对范围读取、播放和关闭后的释放。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-push-version-page.json)
