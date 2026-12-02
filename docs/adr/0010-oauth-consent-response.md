---
status: accepted
date: 2026-12-02
contracts: [api/catalog.md]
changes: [f7-host-integration-harmony]
---
# ADR-0010 OAuth 同意结果与授权码范围

## 背景

Auth 服务设计允许用户拒绝，并只返回 `{"status":"denied"}`。原生成契约要求每个响应都带授权码和有效期。桥接还需要读取授权码实际覆盖的 scope，才能准确处理部分同意。

## 决定

- 同意请求的 `decision` 可取 `approve` 或 `deny`。批准返回 `status="code"`、授权码、有效期和该码包含的 `granted_scopes`。拒绝仅返回 `status="denied"`。
- `consent_ref` 是有时限的一次性引用。生成的日志字段表将其标为 D，禁止记录明文。

## 后果

生成的 Rust、TypeScript 和 OpenAPI 契约均可表达两个结果。该方法此前尚未挂载，服务端运行路径与宿主 UI 仍由 F7 9.3 联调验收。现有公用 SDK 子客户端的静默授权契约保持兼容。

## 影响的契约文件

[API 单源](../detailed-design/api/catalog.md) · [Auth 服务设计](../detailed-design/services/mp-auth.md) · [桥接验收任务](../../openspec/changes/f7-host-integration-harmony/tasks.md)
