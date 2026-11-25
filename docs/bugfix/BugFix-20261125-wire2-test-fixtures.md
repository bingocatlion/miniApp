# BF-20261125-35 wire2 测试夹具

迁入协议 crate 后，方法清单、字段锁、控制帧 proto 和四组 wire2 报文向量仍从上游文档路径读取。miniApp 中该目录缺失，协议库测试的 17 例在读文件时报错。

从 zymi-windows `a352bf1` 的 `docs/protocol/wire` 取回验证所用的七份原始文件，随 crate 放置在 `tests/fixtures/wire2`。沿用旧断言覆盖认证前白名单、字段编号、握手、分帧、记录层和消息体。

复跑 `cargo test --locked -p mp-im-protocol --features client,server --lib`。仅运行 wire2 合同可追加 `wire2::` 过滤条件。
