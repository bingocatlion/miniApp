# OAuth 绑定状态的原子消费

设备挑战先从 Redis 读取设备绑定，再验证签名。原消费步骤会取出当前记录并删除，随后才比较绑定。两次操作之间如果记录被替换，先前的请求也会删掉新记录。

`CacheConnection::delete_if_value` 在单个环境隔离键上原子比较并删除。缺失、过期或值不同返回 `false`。已验签的设备挑战通过该接口消费，拒绝时保留 3411 `challenge_invalid`。Redis ACL 需要允许该键的 `EVAL`、`GET` 和 `DEL`。

```rust,ignore
let consumed = cache.delete_if_value(&logical_key, &verified_record).await?;
```

测试先在签名桩复现未实现，随后 `mp-infra` 的 31 项测试通过，沿用 5 项文档示例忽略。另在回环 Docker Redis 7.4.12 上通过实测，覆盖二进制值、更新后拒绝旧值、两连接并发仅一次成功、缺失与过期，以及命名空间隔离。

最初的 `mp-server` 类型检查在编译依赖时触发磁盘保护线。后续补验 Auth 类型检查和三项签名设备 HTTP 合同通过。真实 Redis 中并发签发仅一次成功，重放继续返回 3411。 [补验记录](BugFix-20261202-developer-oauth-authorize.md)

开发者 OAuth 同意端点的设计采用同一消费语义。F7 9.3 继续跟踪运行路由、开发者授权码兑换和浏览器回传。 [Auth 同意设计](../detailed-design/services/mp-auth.md)
