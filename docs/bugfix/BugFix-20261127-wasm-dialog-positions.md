# BF-20261127-09 · Web 会话位置和分页元数据

Chrome 回归发现 `next_offset` 为 BigInt，现有入口接收的分页参数是数字。TypeScript 合同也发现，两份声明把实际返回的高位会话位置描述成 `number`。

本地会话页使用与入口相同的 32 位分页类型。会话详情和列表里的 Rust 64 位字段由两份 TypeScript 声明标为 `bigint`，未读数等 32 位字段继续是数字。

Chrome 验证高于 2^53 的顶层、收件和已发位置，以及把返回的下一页 offset 直接传给同一接口。NodeNext 双入口和仓库内类型合同通过。
