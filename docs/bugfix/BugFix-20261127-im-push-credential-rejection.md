# BF-20261127-38 · IM 推送凭据拒绝分类

Harmony HTTP 回放连续返回两次 401。在第二次请求结束后，RED 得到 `Unavailable("Harmony Push Kit authentication failed")`，运行时缺少凭据拒绝这一结果。FCM v1 原来按 HTTP 404 清理令牌，无法区分设备未注册与项目不存在。

APNs 403、FCM 服务账号明确认证或授权拒绝、Harmony 刷新后仍拒绝 JWT 均返回 `CredentialRejected`。FCM 用结构化错误判断 `UNREGISTERED`。项目 404、发送方不匹配以及载荷参数错误保留设备令牌。供应商响应正文只用于分类，日志、指标和终态记录使用固定文案。

首次投递与重试写相同的 `terminal:credential_rejected`。`mp_im_push_credential_invalid_total` 仅接收三种供应商标签。设备端点和宿主凭据保留。5.7 继续跟踪暂时失败的持久重试入队及宿主管理员站内信。
