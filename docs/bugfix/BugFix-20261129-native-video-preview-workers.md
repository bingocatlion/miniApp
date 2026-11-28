# BF-20261129-14 · 原生视频探测和缩略图占用异步执行器

## 复现

通过 Unix 命名管道向 SDK 提供 VP9。旧探测在首次异步轮询期间一直等待 FFmpeg 完成读取，直到备用线程释放数据，测试记录 `probe blocked the executor until the VP9 read finished`。

## 修复

视频探测及首帧读取、解码和编码运行在阻塞线程。缩略图直接从 RGBA 准备 PNG 或 JPEG，然后由缓存工作线程检查取消状态，经同目录的临时文件发布输出并更新索引。取消发生在读取或准备阶段时，调用方原有目标文件保留。并发取消与任务完成通过同一任务快照锁发布，已经取消的快照不会被迟到的完成结果覆盖。

## 验证

真实管道验证探测可读取 VP9 流信息，PNG 和 JPEG 均产出有效的 8×8 图片并完成缓存登记。读取尚未完成时取消缩略图，任务返回 `Cancelled`，原目标字节保持一致。

测试资源 `sdk/core/tests/fixtures/media/preview-vp9.webm` 由 LGPL FFmpeg 5.1.10 和 libvpx 1.15.2 合成，包含两帧测试图案。

```sh
ffmpeg -hide_banner -loglevel error -f lavfi -i 'testsrc2=size=8x8:rate=2:duration=1' \
  -frames:v 2 -c:v libvpx-vp9 -pix_fmt yuva420p preview-vp9.webm
```

默认 SDK 360 项通过、51 项既有忽略，`im,p2p` 1,482 项通过、68 项既有忽略。真实 VP9 预览与 WebM 派生测试均通过，FFmpeg 模块单测 9 项通过，WASM `im,file` 编译通过。依赖外接卷 MOV 素材的用例本轮未运行。
