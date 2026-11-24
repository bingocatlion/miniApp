# f2 3.5 编译组合

- 修复无 IM 的 Scylla 组合误选 ab_im 租户映射测试。纯 Scylla 和 IM + Scylla 分开运行，分别选 5 与 14 个目标。
- CI 已配置 OpenSpec 所列组合。目标选择 3 个测试通过，脚本通过 bash 语法检查。
- 远端 test-features、test-no-default 与实际 Scylla 作业待验收。相关缺陷见 BF-20261124-01。
