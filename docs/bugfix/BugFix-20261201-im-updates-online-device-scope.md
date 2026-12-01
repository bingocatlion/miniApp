# 兼容 Updates 通过 Wire2 连接目录查询在线设备

兼容 `UpdatesCallbackProvider::user_device_ids` 从协议存储读取全部设备记录，只按账号筛选。记录保留绑定和握手密钥，缺少应用及在线连接状态。回归夹具存入已关联账号的设备 1337，未注册任何连接。修复前断言失败，实际返回 `[1337]`，预期为空。

`mp_im::push::device_presence::online_update_device_ids` 从本机在线目录按应用和账号查询可接收实时更新的 Wire2 连接，并按设备去重。兼容宿主初始化时注入正在使用的目录，回调按设备 ID 排序。构造回调时若暂未接入在线目录，设备列表为空。未读数继续使用原仓储回调，跨节点设备发现继续由 Redis 对等节点查询处理。 [共享查询](../../crates/mp-im/src/push/device_presence.rs) [兼容网关装配](../../crates/mp-server/src/messaging/integration.rs)

宿主合同检查无连接的持久设备、正确应用的在线设备及另一应用的同号账号。共享合同覆盖同一设备多连接、文件传输连接、无效应用及最后一条连接注销。G2 的共享和宿主单元测试都运行相应合同。 [共享合同](../../crates/mp-im/tests/notice_broadcast_contract.rs) [G2 配置](../../.github/workflows/im-g2.yml)
