# 基础群管理员操作的权限与稳定回执

基础群角色变更复用成员事务。群主提升其他当前成员可授予邀请及移除普通成员权限，撤销会清空该掩码。角色更新和账户快照、回执共用一次提交，重放原升权记录时保留后续的撤权结果。

受限 PostgreSQL 合同先运行占位版本，58 项通过，角色用例触发运行时失败。正式迁移及实现合入工作区后，59 项全部通过。IM 0144 单独验证未知动作约束和有回执时的降级回滚。

检查点见 [本地验收](../../openspec/changes/standalone-web-im/evidence/local-group-admin-storage.json)。

独立网关曾在装配合同中拒绝角色方法 ID。接入共享群写事务后，同一套合同 60 项全过，方法策略 5 项全过。回放、同步基线、缺少稳定键、同键异参以及提交后发布均有覆盖。见 [网关合同](../../openspec/changes/standalone-web-im/evidence/local-group-admin-gateway.json)。
