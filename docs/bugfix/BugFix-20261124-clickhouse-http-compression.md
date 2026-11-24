# BF-20261124-10 · ClickHouse 默认压缩与 Rust 客户端不兼容

在隔离的 ClickHouse 26.12.1.363 实例中，建表命令成功，读取目录的 RowBinary 查询报 `Decompression("incorrect magic number")`。抓取同一个只读查询的 HTTP 响应确认，服务端默认压缩块标识为 `0x90`（ZSTD）。显式指定 `network_compression_method=LZ4` 后，返回客户端解码器期望的 `0x82`。

分析存储在初始化客户端时设置 LZ4。健康检查解码真实查询结果，覆盖客户端和服务器的压缩协商。实库合同同时检查目录和两个物化视图。
