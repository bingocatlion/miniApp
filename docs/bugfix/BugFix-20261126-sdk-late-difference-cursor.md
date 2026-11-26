# BF-20261126-42 在途差量响应覆盖已提交的推送游标

差量请求从 PTS 1 发出后等待响应。两条推送在此期间提交到 PTS 3，随后返回一页只覆盖到 PTS 2 的差量。RED 的 SQLite 断言读到 `left: 2, right: 3`。

`UpdatesSyncManager` 用同一个提交锁检查和提交普通推送与差量。等待 `getDifference` 响应时，实时推送可以取得该锁。收到响应后，SDK 以请求和最新提交的 PTS、QTS、SEQ 比较进度。若新提交的位置会被该响应覆盖成更小的值，或该响应要求 `TooLong` 重建，SDK 在执行局部写入之前改用当前游标重新请求。重试计入配置的差量轮次上限。

两个回归都暂停第一次测试 RPC，等真实 SQLite 写入两条实时消息后再返回旧响应。分别验证晚到的数据页和 `TooLong` 页，请求游标为 `[1, 3]`，最终游标为 3，两条消息各通知一次，缓存中没有发生历史失效或重建。

```sh
cargo test --locked -p mp-sdk-core --features im --lib should_retry_a_late_
```
