# Web 上传跨页面额度

在两个同源 Chrome 页面中打开同一个 IndexedDB，先入队 49 个暂停分派的上传。旧实现同时接受一个直接上传和一个视频资源上传，两个 JavaScript Promise 都返回任务 ID。

直接上传和资源上传的 IndexedDB 快照共用读写事务。事务仅查询快照键范围，按应用统计未完成项，余量存在时才提交快照和请求。取消提交后释放名额，重试申请新名额时校验上一代终态。常规状态更新按持久化代次写入，完成直接上传时在同一事务释放请求正文。

Chrome 双页面合同覆盖混合入队，以及取消后重试与新入队的第二轮竞争。每轮只有一次成功，另一端收到 9017。用例使用现编译的 WASM Web 绑定。

```sh
CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 AR_wasm32_unknown_unknown=llvm-ar \
  cargo build --locked --target wasm32-unknown-unknown -p mp-sdk-wasm
wasm-bindgen --target web --out-dir /tmp/mp-upload-queue-wasm \
  target/wasm32-unknown-unknown/debug/mp_sdk_wasm.wasm
MP_TEST_WASM_IM_PKG=/tmp/mp-upload-queue-wasm \
  node --test sdk/platforms/web/browser/upload-queue-contract.mjs
```
