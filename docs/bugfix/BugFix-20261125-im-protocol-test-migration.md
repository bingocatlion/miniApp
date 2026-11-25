# BF-20261125-36 IM 协议测试迁移

`mp-im-protocol` 的部分测试和示例仍使用旧 Rust crate 名 `im_protocol`。修正导入后，`platform_demo` 的测试仍把 Tokio 包装后的入口作为 future 等待。两个 manifest guard 继续读取迁移之前的目录，实际运行时报文件不存在。

测试和示例使用当前 crate 名。平台示例的可执行程序和测试共享异步演示函数。manifest guard 读取当前协议包及四个实际消费者的 manifest，保留禁止重新启用 AES 的检查。

`cargo test --locked -p mp-im-protocol --features client,server --tests --examples` 在 38 个目标上通过 520 项测试。

Rustdoc 的 crate 引用同步改为 `mp_im_protocol`。`cargo test --locked -p mp-im-protocol --features client,server --doc` 通过 57 项，保留 4 项原有的显式忽略。
