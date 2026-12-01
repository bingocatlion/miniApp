# 迁移嵌入清单支持复用 Cargo 构建缓存

IM 源码包从导出目录移动到新路径时，原工作区同时复用同一个 Cargo 目标目录。原工作区编译在缓存的 `embedded.rs` 中找到旧导出目录，引入 `db/migrations`、锁文件及 RLS 契约时返回 `No such file or directory`。此前的修复已让构建脚本执行时读取当前清单目录，但脚本的生成文件仍含绝对路径。 [此前记录](BugFix-20261130-migrations-build-relocation.md)

生成的 `include_bytes!` 和 `include_str!` 从当前正在编译的包读取 `CARGO_MANIFEST_DIR`，再连接固定的工作区相对路径。Cargo 的变更监听也以包目录为基准。迁移排序、原始字节、角色和 RLS 文件继续参与现有锁定及覆盖检查。 [构建脚本](../../crates/infra/migrations/build.rs)

回归脚本先生成嵌入清单，再移走源码目录。它只用新路径和原生成文件编译并运行探针，核对两套 SQL、锁文件、角色、RLS 策略和豁免文件。旧清单在探针编译阶段引用原目录，回归断言失败。源码迁移包的验收脚本会运行该探针。 [可执行回归](../../scripts/test/migration-embedding-relocation-test.py) [迁移包验收](../../scripts/test/im-host-source-bundle-test.sh)
