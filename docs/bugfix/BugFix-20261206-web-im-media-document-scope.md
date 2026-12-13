# BF-20261206-WEB-254 按文档入口确定媒体 Worker 作用域

从 `/im/` 加载的页面在首次范围播放时会登记根 Worker。另一条路径从 `/im` 加载，并在打开会话后改变地址栏地址。在根 Worker 已属于其他应用时，旧逻辑会尝试登记无法接管当前文档的精确作用域。

媒体登记现在使用浏览器记录的首次导航地址。`/im/` 内只新增对应作用域，范围外沿用根作用域。当前文档所需作用域已被其他应用占用时，立即使用当前会话的授权整文件路径。

Chromium 和 Playwright WebKit 的探针核对了导航地址、地址栏和实际控制者。回归另检查范围取数、外部登记保留和关闭播放器后的取消行为。 [回执](../../openspec/changes/standalone-web-im/evidence/local-web-media-document-scope.json)
