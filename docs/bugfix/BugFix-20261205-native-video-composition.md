# 小程序视频合成的授权素材和任务归属

绑定已签名启动票据的小程序调用 `MPMedia.compose` 曾得到 9012，原因是桥只登记了事件，宿主文件缓存中的合成处理器也不具备读取当前应用文件的授权上下文。 [实库合同](../../crates/mp-server/tests/support/native_account_files.rs)

应用合成接受已发布的 Open API 文件引用，由当前票据的 `file.read` 授权获取签名下载地址。原生回调获得任务目录里的素材路径与分配的输出位置。处理器完成后校验输出位置、MP4 文件头和输入字节，再清理素材。合成、压缩和转码共用视频任务队列、订阅与取消。应用授权的访问令牌在受信发行方返回 1101 时刷新一次。 [小程序协议](../detailed-design/sdk/ext-bridge-protocol.md#mpmedia-cmedia) [宿主绑定](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用视频合成)

回归用例通过实际 Auth、PostgreSQL 与签名对象存储发布源文件。宿主测试处理器核对源文件字节、裁切参数和输出尺寸参数，写入独立 MP4 容器夹具。用例还检查调用方传入本地路径被拒绝，以及成功时任务目录仅留下输出。原生编码器的实际裁切与多轨渲染继续验收。 [阶段快照](../handoff/TASK-SNAPSHOT-2026-12-05-f6-native-video-composition.md)
