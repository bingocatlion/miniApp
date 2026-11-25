# BF-20261125-37 P2P ICE 配置有效期溢出

`P2P_CALL_ICE_TTL_SECONDS` 可读入大整数。原 `p2p.callGetIceServers` 直接乘以 1,000 后加上签发时间。回归测试将有效期设为 `i64::MAX`，在真实 RPC 请求上复现 `attempt to multiply with overflow`。

计算先检查换算和相加能否用 64 位整数表示。异常 TTL 回退到 600 秒。地址为空时继续清空 TURN 用户名及凭据。

```sh
cargo test --locked -p mp-server --features im --test p2p_call_handler_test
```
