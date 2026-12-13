# BF-20261202-WEB-01：Web IM 刷新和复登会重新生成设备密钥

## 现象与原因

登录页每次提交调用临时 `createBrowserDeviceKeys()`，生成新的设备 UUID、Ed25519 keypair 和 Noise 私钥。刷新和重新登录丢失之前的身份，可能不断登记新设备，无法满足设计要求的同设备复登。

## 实现

新增 `storedDeviceKeys.ts`，用 IndexedDB 结构化克隆保存不可导出的 Ed25519 CryptoKey pair 及独立 Noise 私钥。Web Locks 将跨标签首次创建串行化，只有写事务提交后才把设备提供给登录流程。已有数据不合法时明确拒绝，保留现场，不静默替换设备。页面得到 Noise 字节副本，登出覆盖副本不会破坏数据库中的身份。

数据库只存设备密钥，不存密码或短期 token。设备身份按网页 origin 保存；账号、租户和 SDK 缓存作用域仍由认证和 IM 会话层处理。

## TDD 与回归

真实 Chrome 首次 RED 为 `Error: not implemented`（桩被触发）；实现存储后刷新恢复签名、设备号和 Noise 的用例通过。损坏记录用例先得到 `actual: null`（错误地接受短 Noise 私钥），增加验证后返回明确恢复错误并通过。

`pnpm --filter @mp/im-web test:device` 三项通过：刷新恢复且拒绝私钥导出、拒绝损坏身份、两标签初始化共享同一设备且登出副本清零不改变持久化密钥。单元 25 项、类型检查/构建和生产 Chrome shell 验收通过。设备授权撤销、跨账号缓存和多标签 IM 主连接协调未被这些测试证明，继续由 OpenSpec 2.1 验收。
