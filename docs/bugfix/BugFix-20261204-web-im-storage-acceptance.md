# 窄屏复登与独立附件存储验收

浏览器从私聊链接复登后已经恢复聊天，但窄屏隐藏了侧栏。旧验收夹具因此在等待「已连接」时超时。现在夹具也读取窄屏的连接状态，媒体测试直接断言原地址与四类附件历史已恢复。

真实独立网关还复核了双引擎预签名直传、已提交文件的范围读取、匿名读拒绝和回收后保留。受限 PostgreSQL 测试覆盖跨宿主与租户、当前群资格和历史可见范围。 [附件存储结项回执](../../openspec/changes/standalone-web-im/evidence/local-attachment-storage-acceptance.json)
