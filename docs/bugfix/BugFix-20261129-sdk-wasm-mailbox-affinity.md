# BF-20261129-83 · WASM P2P 邮箱线程

在独立的 `5457d277` 工作树构建 `host,im,p2p`，实例注册表与共享签名源触发四处 E0277。WASM 邮箱存储使用浏览器本地线程类型。

`SdkApi` 在 Web 构建中通过 `SendWrapper` 持有兼容邮箱存储。读写继续在创建该实例的事件循环，原生邮箱类型沿用现有存储接口。

Chrome 运行三项宿主合同，包含验证邮箱仍返回原存储句柄。采用相同 feature 的绑定启动合同向 `MPP2P.discover` 提交批准 P2P 的票据，返回 `9012` 和 `not_compiled`。 [宿主合同](../../sdk/bindings-wasm/tests/host_bridge_test.rs) [绑定合同](../../sdk/core/tests/wasm_app_store.rs)
