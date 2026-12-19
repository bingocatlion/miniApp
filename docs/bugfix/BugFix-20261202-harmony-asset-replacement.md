# Harmony 安全存储替换中断

原实现替换已有条目时先删除，再调用 `addSync`。在写入阶段注入数据库错误后，SDK 收到 9020，下一次读取返回空，原值已经丢失。

现在使用 `addSync` 创建条目。仅在系统返回 `DUPLICATED` 时调用 `updateSync`，按同一别名更新秘密值，原有访问条件和标签留在原条目。OpenHarmony 5.0.1 的更新路径先加密新值，再使用单条 SQL 更新，并将更新错误向上传递。同版本的覆盖路径直接返回回滚结果，回滚成功可能掩盖底层插入失败。 [Asset Store API 声明](https://github.com/openharmony/interface_sdk-js/blob/OpenHarmony-5.0.1-Release/api/%40ohos.security.asset.d.ts#L255-L279) [更新实现](https://github.com/openharmony/security_asset/blob/OpenHarmony-5.0.1-Release/services/core_service/src/operations/operation_update.rs#L103-L128) [数据库更新与覆盖实现](https://github.com/openharmony/security_asset/blob/OpenHarmony-5.0.1-Release/services/db_operator/src/table.rs#L349-L365) [覆盖回滚](https://github.com/openharmony/security_asset/blob/OpenHarmony-5.0.1-Release/services/db_operator/src/table.rs#L490-L497)

同一故障场景在基线重现旧值丢失。修复后，本机六项用例通过，包括初次写入失败、旧值保留、成功重试与隔离删除。用例在 Node 中执行实际包装源码，由 API 12 夹具模拟系统接口。ArkTS/Hvigor 编译及设备上的 Asset Store 待验收。 [验收回执](../gates/evidence/f7-local-harmony-asset-port-c594ffde/receipt.json)
