# 原生 IM 群聊与频道接口门控

仅启用 `host,im` 时，生成绑定仍包含 `send_feed_media` 等依赖群聊或频道的命令。RED 用例 `real_udl_without_im_group_has_no_im_group_api` 以退出码 101 失败，断言信息为 `direct UDL exposes send_feed_media`。

`mp-sdk-ffi` 的 `im-group` 启用 `im`，并通过生产 UDL 的特性标记导出对应命令。精简宿主仍可通过 `AppSession.im()` 访问私聊。Android、Apple 的默认发行构建和 `legacy-client` 显式启用 `im-group`，保持现有宿主应用的接口兼容性。此处控制 UniFFI 公开面，共享 Rust RPC 仍由现有内核装配。

本机过滤测试 21 项通过，包括全部 128 种组合的管理面反向检查。Cargo 检查通过精简、发行、旧客户端三种配置。使用 Cargo 生成的 UDL 分别生成 Swift 和 Kotlin，核对 50 个受控方法在精简版中缺席、在另外两版中存在。发行、P2P 和旧客户端兼容配置与改动前的过滤 UDL 逐字节一致。

启用 `host,im-group,p2p,animation,rustls-tls` 的 FFI 通过 161 项单元测试和 4 项宿主集成测试。这一轮验证在 macOS 上进行。

## 从构建输出生成绑定

```sh
cargo check --locked -p mp-sdk-ffi --no-default-features --features host,im,rustls-tls
cargo check --locked -p mp-sdk-ffi --no-default-features --features host,im-group,animation,rustls-tls
```

分别使用对应构建的 `OUT_DIR/api.udl` 和仓库的 `sdk/bindings-ffi/uniffi.toml` 生成所需语言。生产加密声明继续由 F6 7.1 跟踪。 [绑定设计](../detailed-design/sdk/bindings.md#21-新增-udl节选)
