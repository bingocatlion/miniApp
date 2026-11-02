# Harmony 绑定主机测试：Apple clang ASan 启动卡死；llvm-nm 让 pipefail 脚本失败

- 日期：2026-11-02
- 影响模块：`sdk/bindings-harmony/scripts/{test-host.sh,build-ohos.sh}`（f7 任务 4.3、4.7）
- 性质：环境问题，产品代码没有缺陷。记录的是绕过方法和要避开的坑。

## 现象一：ASan 测试启动即卡死

用 Apple clang 17 以 `-fsanitize=address` 构建 C++ 单测后，进程在启动阶段卡死，不会输出，也不会退出：ASan 运行时的 `get_dyld_hdr` 进入死循环。

### 处理

`test-host.sh --asan` 改为链接 Rust 工具链自带的 compiler-rt ASan 运行时 `librustc-stable_rt.asan.dylib`，并关闭运行时的版本检查。换用之后，14 个 core 单测和 5 个集成用例在 ASan 下都没有报告。

### 仍缺

- macOS 上没有 LeakSanitizer，泄漏检查要在 Linux CI 上跑。
- Rust 侧的 ASan 需要 nightly 工具链（`-Zsanitizer=address`），本机没有安装。

## 现象二：在 `set -o pipefail` 的脚本里 `llvm-nm … | grep` 整体失败

Rust staticlib 里有不含符号的成员，`llvm-nm` 遇到它们会以非零码退出。在 `pipefail` 下，即使 `grep` 找到了符号，整条管道也算失败。

### 处理

`build-ohos.sh` 先把 `llvm-nm` 的输出写入变量，并忽略它的退出码，再用 `grep` 检查 11 个导出符号是否都在。

## 经验

- macOS 上 ASan 卡死时，先换用 Rust 工具链的 ASan 运行时，不要怀疑被测代码。
- 对静态库跑 `llvm-nm` 时，只根据输出内容判断结果，不要依赖它的退出码。
