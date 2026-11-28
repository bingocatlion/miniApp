# BF-20261129-13 · 原生 WebM 缓存清单读取和解码阻塞执行器

## 复现

将已缓存的 PNG 序列清单换成受控 Unix 命名管道。旧实现等待清单期间占用 Tokio 单线程执行器，直到外部写入才返回，触发 `webm_frame_sequence blocked the async executor while waiting for its manifest`。

## 修复

首帧、PNG 序列和 RGBA 序列统一通过原生缓存工作线程执行。缓存读取、FFmpeg 解码、派生文件和清单写入、索引登记均使用同一个缓存访问锁。调用方取消等待后，已开始的解码继续持有锁直至结束。共享缓存锁的调用和维护操作因此按顺序访问派生文件。清单路径、返回结构、帧数和时间间隔规则保持原有行为。

## 验证

命名管道回归覆盖 PNG 和 RGBA 两种已缓存的清单，验证单线程执行器可先允许外部写入，再收到完整清单。

macOS arm64 使用动态链接的 LGPL FFmpeg 5.1.10 与 libvpx 1.15.2 运行 `test_decode_cached_webm_vp9_persists_first_frame_and_sequence`。测试即时编码两帧 VP9，验证探测、首帧 PNG、PNG/RGBA 序列及缓存记录。默认 SDK 360 项通过，`im,p2p` 1,482 项通过，分别有 51 项及 68 项既有忽略。WASM `im,file` 编译通过。
