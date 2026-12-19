# SDK 版本预检与 Apple 工具链回归

F6 7.9 以 `mp-sdk-core` 的 Cargo 版本为基准。Android 的 AAR 校验与新增的源码预检共用工作区版本读取。Python 回归先验证旧检查放行包版本漂移，再覆盖所有声明路径和绑定 crate，拒绝缺失的绑定 crate 与超出 F 阶段的主版本。

Swift 打包脚本增加 `cargo pkgid` 和带 `out_dir` 的 JSON 构建事件后，SDKROOT 测试的 Cargo 夹具仍只接受 `build --target`。基线在第一个目标之前退出 1。夹具更新后，测试保留对四个目标 SDKROOT 的精确比较和末尾状态码 42 检查。

用 Swift 6.4.2 在临时 Git 仓库验证标签发现。测试依赖声明为 `.package(url: "file://…", exact: "0.1.0")`，库端的两个标签都指向同一提交。

| 标签 | `swift package resolve` | 结果 |
|---|---|---|
| 只有 `ios-v0.1.0` | 1 | 没有可匹配版本 |
| 增加 `0.1.0` | 0 | `Package.resolved` 锁定 `0.1.0` |

本机复验命令如下。

```sh
python3 -m unittest discover -s scripts/ci
CARGO_NET_OFFLINE=true python3 scripts/ci/verify_sdk_versions.py
node --test scripts/ci/static-checks.test.mjs sdk/scripts/toolchain-env.test.mjs
node scripts/ci/sdk-static.mjs
openspec validate f6-sdk-core-and-bindings --strict
```

12 项 Python 检查和 6 项 Node 检查通过，源码版本为 `0.1.0`。SwiftPM 探针使用最小本地包。实际 SwiftPM 二进制发布、JitPack 和 npm 私有 registry 产物，以及真实请求的 `X-SDK-Version` 继续由 F6 7.9 验收。
