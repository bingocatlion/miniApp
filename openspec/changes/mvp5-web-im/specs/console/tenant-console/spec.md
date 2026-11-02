# Spec Delta

## Purpose

定义 Owl 租户管理后台（`apps/tenant`）各页面对租户人员可观察的行为：每个角色看到的页面与按钮、调用的方法、错误码处理与页面状态；本 delta 追加宿主推送凭据页签。

## ADDED Requirements

### Requirement: 推送凭据页签的显示
`host-apps_detail` 的推送凭据页签（`?tab=push`）MUST 只在当前用户 `buttons[]` 含 `tenant.host_apps.push_credentials.put` 或 `tenant.host_apps.push_credentials.delete` 时显示，与 `VITE_MP_REALTIME` 无关；页签按 mp-im 列出的三种推送通道（APNs、FCM、Harmony）各显示一行操作区。

#### Scenario: 无推送凭据权限
- **WHEN** `buttons[]` 不含任何 `tenant.host_apps.push_credentials.*` 的用户打开宿主详情
- **THEN** 不渲染推送凭据页签；直接访问 `?tab=push` 时回落到默认页签

#### Scenario: HostAdmin 在本人宿主
- **WHEN** TenantHostAdmin 打开本人负责宿主的详情
- **THEN** 显示推送凭据页签，三种通道各有“上传 / 替换”与“删除”操作

### Requirement: 推送凭据上传与替换
点击某通道的“上传 / 替换”MUST 打开表单弹窗，提交时调用 `tenant.host_apps.push_credentials.put`（路径含宿主与通道）。成功后弹窗关闭并提示“已保存”，表单中的凭据内容 SHALL 立即清空；页面在任何时候 SHALL NOT 显示、回填或在本地持久化凭据明文。`1001` 时按 `details.fields[]` 回填字段错误。

#### Scenario: 上传成功
- **WHEN** TenantHostAdmin 为 APNs 通道提交凭据并成功
- **THEN** 弹窗关闭，提示已保存；再次打开该通道的表单时凭据字段为空

#### Scenario: 字段校验失败
- **WHEN** 服务端返回 `1001` 且 `details.fields` 指向某个凭据字段
- **THEN** 该字段标红显示错误，弹窗保持打开

### Requirement: 推送凭据删除
“删除”按钮属于危险动作：当前用户 `buttons[]` 不含 `tenant.host_apps.push_credentials.delete` 时 MUST 可见但禁用并显示原因。删除前 SHALL 弹出确认框说明删除后该通道的离线推送将停止，确认后调用 `tenant.host_apps.push_credentials.delete`，成功后提示已删除。

#### Scenario: 删除 FCM 凭据
- **WHEN** TenantAdmin 删除 FCM 通道凭据并确认
- **THEN** 发出 `tenant.host_apps.push_credentials.delete`，成功后提示已删除

### Requirement: 推送凭据错误处理
推送凭据的写操作 MUST 遵循 §11 状态：`1103` 显示无权限提示且不改变页面；`1005` 显示倒计时并禁用触发按钮；离线时禁用全部写按钮；`1003` 显示可重试错误并保留表单输入与 `request_id`。

#### Scenario: 他人宿主
- **WHEN** TenantHostAdmin 对非本人负责的宿主提交推送凭据，服务端返回 `1103`
- **THEN** 显示无权限提示，弹窗中的输入保留，不显示成功
