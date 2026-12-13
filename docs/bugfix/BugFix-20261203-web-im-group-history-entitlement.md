# 独立网关普通群历史缺少成员区间授权

普通群历史支持规范群引用。读取前在同一 PostgreSQL 快照内核验当前宿主身份、群成员和开放成员区间，用消息群 PTS 排除入群前和离群间隙的内容。重新入群后保留原有授权区间，分页与可见页头沿用完整会话序号。

受限 PostgreSQL 最近页、邻近分页和空页均通过。Noise 装配从群请求 400 修复为有权限时获得完整群消息页，不可用时为 404，最终 61/61。 [本地验收](../../openspec/changes/standalone-web-im/evidence/local-group-envelope-history.json)
