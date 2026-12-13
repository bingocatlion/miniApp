# BF-20261205-WEB-124 一名历史联系人失权导致私聊列表为空

真实 Auth、Wire2 和 PostgreSQL 的隔离用例准备 53 条私聊，其中首屏的一名历史联系人已停用。此前该资料请求返回 404 后，整页的查询无法发布。Chromium 等待续页按钮超时，同页其他联系人查询已经成功。受控 SDK 测试同时区分资料 404 和临时 503。

适配器只转换资料接口的明确不可访问回执，列表过滤对应条目并保留 SDK 原始偏移。网页仍根据实际会话历史显示草稿、消息和已读。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-private-dialog-pages-live.json)
