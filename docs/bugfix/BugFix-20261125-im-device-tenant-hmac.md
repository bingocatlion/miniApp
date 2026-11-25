# BF-20261125-38 IM 设备号派生规则

F5 D5 的初始实现以 SHA-256 派生设备号。ADR-0001 指定用租户密钥计算 HMAC，用户确认采用 ADR。固定向量先在 PG17 运行失败，旧结果为 `1217413624639483776`，HMAC 参考值为 `2331334919312116945`。

新登记用已认证设备所属租户的 32 字节密钥和 UUID 网络序字节计算 HMAC-SHA256。已有的 `device_key_id` 绑定优先复用。并发插入发生冲突时，读取胜出的同设备绑定。其他设备或旧占位持有该协议 ID 时返回冲突。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features im \
  --test im_platform_device_id_postgres_test
```
