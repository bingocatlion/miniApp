# 私聊会话列表无法打开后续页

私聊 UI 在 SDK 缓存页筛掉群和频道时，过去只保留是否有下一页，而且页面没有续页入口。较旧私聊可能在首个私聊结果之前就被挡住。现在用真实 SDK 偏移续页，支持筛选后空页、连续点击合并、已展开窗口的同步刷新以及原位置重试。

回归先观察窄屏页面缺少续页按钮，再观察失败状态没有出现在仍可见的列表内。最终 Web 单测 129/129、Chromium 和 WebKit 各 11/11，静态构建通过。见 [续页验收](../../openspec/changes/standalone-web-im/evidence/local-web-im-dialog-pages.json)。
