# API 兼容检查误报未变化的可空字段

编号 `BF-20261205-CATALOG-NULLABLE-TYPE-01`

发布接口的契约生成后，与提交前目录比较时，兼容检查将分发搜索的 `category`、`icon_url` 和 `next_cursor` 误报为 `string,null → string,null`。检查脚本按 JavaScript 数组身份比较类型。之前的测试把同一份已解析数据同时作为基线和待比较目录，漏掉了命令行独立读取两份 JSON 的行为。

兼容检查现在按类型成员比较 JSON Schema 类型数组。回归测试覆盖复制后的同一目录、顺序不同的等价类型、改变类型成员和移除 `null`。使用 Git 中的上一提交输出作为基线，重新运行 `scripts/contract/breaking-diff.mjs` 确认发布契约的变化通过检查。
