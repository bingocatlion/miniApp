---
status: accepted
date: 2026-12-02
contracts: [db/schema.md]
changes: [f3-identity-base, f7-host-integration-harmony]
---
# ADR-0011 设备会话保存 Host Key 签发环境

## 背景

OAuth 设计要求开发者 sandbox 客户端使用由 sandbox Host Key 签发的设备会话。Auth 签名中间件能识别当前 Host Key 的环境，设备会话此前没有持久化这个信息。同一宿主下的设备可能先后使用不同环境的 Host Key。

## 决定

- `oauth.device.session` 在同一事务内保存验签所得的 `host_key_environment`。写入值使用现有 `mp_platform.environment` 域。
- 存量记录保持 `NULL`。只有签发环境明确为 `sandbox` 的会话才能作为 sandbox 授权的环境依据。
- 设备会话查找函数及对外响应保持原有字段。开发者授权在租户事务内从对应会话记录读取签发环境。

## 后果

0057 是可回滚的增量迁移。升级 Auth 前先应用迁移。回滚时先回滚写入新字段的 Auth 版本。回滚迁移保留会话记录，删除其环境来源。

## 影响的契约文件

[数据库单源](../detailed-design/db/schema.md) · [Auth 服务设计](../detailed-design/services/mp-auth.md)
