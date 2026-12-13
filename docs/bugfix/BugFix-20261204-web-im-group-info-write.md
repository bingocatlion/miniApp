# Web IM 普通群资料编辑

成员面板原先只读。群主通过既有标题 RPC 提交合法名称时，独立网关返回 `1005 Invalid constructor ID: 1937260541`。网页测例也无法定位「编辑群名称」控件。

独立网关沿用群名册写入的授权、租户事务和提交后发布边界，在同一事务内更新一个资料字段及当前成员的账户快照。群标题采用与建群相同的规范化规则。群简介去除首尾空白，最多 512 个 Unicode 字符，空值清除简介。相同值返回成功且不新分配 SEQ。管理员需要已存储的 `change_info` 权限。

实测使用三个已认证账号验证在线接收、离线补收、普通成员及缺权限管理员拒绝、跨应用拒绝、移除后拒绝和资料版本独立推进。浏览器交互经 Chromium 与 Playwright WebKit 受控测试。真实浏览器写入等待新版 WASM。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-group-info.json)
