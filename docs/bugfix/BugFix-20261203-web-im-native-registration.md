# BF-20261203-WEB-46 原生邮箱注册入口

Auth 目录声明了 `oauth.native.otp` 和 `oauth.native.register`，但现有实现只挂载原生密码登录。受限 PostgreSQL 合同对验证码入口记录了实际 404，同源宿主合同也复现了同样的缺口。

邮箱注册复用原生设备凭据检查和绑定事务。发码将验证码的盐化校验值及邮件任务原子入库。验证码匹配发起设备及注册用途，限额使用租户内的收件地址，注册会一次性消费验证码。已有邮箱返回冲突并保留原账号。新账号的公共用户名仍由 `mp_auth.mp_user` 现有触发器生成。

真实 PostgreSQL 合同 13 项，包含旧登录和设备行为、分钟及 24 小时限额、失败次数、重放、冲突、随机用户名和设备绑定。宿主与浏览器适配器共用现有设备证明流程，Web 测试及静态构建均通过。外部邮件实际送达、短信和登录 OTP 继续实施。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-native-registration.json)
