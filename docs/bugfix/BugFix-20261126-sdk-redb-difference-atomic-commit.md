# BF-20261126-40 redb 差量读取会话失败后残留新消息

在 `app_id=91` 的真实 redb 中种入一条无法解码的会话记录。SDK 从 PTS 1 拉取普通差量。写入新消息后，应用器读取损坏的会话并返回解码错误。RED 随后查询到新消息已经存在，旧 PTS 与历史缺口仍保存在数据库。

`RedbUpdatesStorage::try_commit_batch` 使用一个 redb 写事务。应用器的表读取能看到同一批中的写入。独立的读请求仍使用数据库快照。批次执行期间，表操作复用当前写事务，全部完成后执行一次持久提交。线程绑定由 `send_wrapper` 检查，这个依赖只随原生 IM 构建启用。应用器在同一次轮询内完成数据库操作，出错时 redb 释放未提交事务。

回归验证读取损坏的会话后，消息不可见，游标和缺口保持原值。移除测试损坏行后重试并重新打开数据库，同一消息、会话未读数、已关闭的缺口和新游标一起读出。

```sh
cargo test --locked -p mp-sdk-core --features im --lib \
  should_rollback_a_redb_difference_when_a_later_read_fails
```
