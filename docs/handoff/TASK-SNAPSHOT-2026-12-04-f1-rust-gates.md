# F1 Rust 门禁本地验收

在不依赖其他 crate 的隔离 Git 仓库中使用 Rust 1.96.0 和 cargo-llvm-cov 0.9.1。新增 10 行可执行 Rust，据真实 Git 差异和 LCOV 计算改动行覆盖率。仅调用第一个函数时覆盖 5/10 行，门禁退出 1 并列出另 5 行。启用第二个函数的测试后，原差异达到 10/10 并通过 90% 门禁。 [覆盖率检查](../../scripts/ci/diff-coverage.mjs)

`cargo fmt --all -- --check` 与 `cargo clippy --workspace --all-targets -- -D warnings` 均在原样例通过。加入一个未使用变量后，Clippy 非零退出并明确报告变量名。验证在本地隔离仓库执行。F1 2.1、2.7 的 GitHub Actions 探针和产物仍待验收。 [Rust 工作流](../../.github/workflows/rust.yml) · [任务清单](../../openspec/changes/f1-engineering-foundation/tasks.md)
