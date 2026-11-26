# BF-20261126-31 v2 恢复令牌在另一协议节点不可用

源节点完成 v2 WebSocket 的首次同步并断开后，两个客户端向另一协议节点尝试恢复同一令牌，均得到 `PENDING_AUTH`。原令牌和角色只在源节点内存可读。

- v2 连接脱离时将原角色、推送序列和未确认推送保存到 IM PostgreSQL。令牌存为哈希，写入按服务器验证的租户和宿主隔离。
- 另一节点按令牌、应用和设备三项绑定原子取走记录，然后重新检查授权。有效主连接继续重放，媒体连接保留文件专用角色，新的已投递 QTS 独立计算。
- 每个令牌最多由一个存储兑现。共享存储失败时保留访问令牌登录和差量续拉路径。过期缓存由节点按小时分批清理。

回归使用应用了 core、IM 迁移和角色策略的 PostgreSQL 测试库。

```sh
DATABASE_URL="$TEST_PG_URL" cargo test --locked -p mp-server --features im,redis-cache \
  --lib should_resume_on_another_node_once_with_the_verified_role_and_push_state
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-migrations --features im \
  --test im_resume_live -- --ignored --test-threads=1
```
