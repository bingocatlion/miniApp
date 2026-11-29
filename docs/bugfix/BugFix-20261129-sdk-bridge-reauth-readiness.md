# BF-20261129-80 · 宿主桥设备重新认证

## 复现

签名 HTTP 的设备会话接口返回 3414 后，SDK 就绪报告 `ReauthRequired`，但当前有效启动票据仍可调用 `MPUpdate.getLaunchInfo`。授权流也缺少重新认证的状态。

## 修复

桥调用和订阅在校验票据、容器与能力后统一检查账户状态。重新认证期间可调用 `MPAuth`，其他模块若通过前置校验则返回 9011。已有授权流收到 `reauth_required` 和空 scope。重新绑定在成功前维持该状态，成功后恢复其他模块。

## 验证

签名 HTTP 回归覆盖 3414、原授权流的状态更新、其他模块调用及订阅、重试期间的门控和重新绑定恢复。原生默认 32 项和 `im,im-group` 33 项通过，含禁用 IM 的 9012 和票据就绪订阅。WASM host 加 IM 构建及两项本机 Chrome 宿主合同通过。 [签名 HTTP 回归](../../sdk/core/tests/platform_device_session.rs)
