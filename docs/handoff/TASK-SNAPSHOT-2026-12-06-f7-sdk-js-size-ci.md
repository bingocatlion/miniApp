# F7 2.8 小程序 SDK 体积门禁

仓库级 Actions 已启用。恢复单独禁用的 `sdk.yml` 后，提交 `9de73712` 触发 `sdk-miniapp-js`。该作业运行 29 项功能测试、构建产物、CommonJS 入口测试及超限对照，最后在作业摘要输出 gzip 报告。ESM 核心 4,134 字节、全量 15,976 字节，CommonJS 核心 4,270 字节、全量 17,609 字节。全部满足 8,192 和 18,432 字节的门禁。 [GitHub 作业](https://github.com/bingocatlion/miniApp/actions/runs/47586682018/job/145883236764)

F7 2.8 完成后，F7 进度为 48/67。桥 fixture 的远端正常作业通过，F7 1.4 继续跟踪包含刻意生成漂移的 PR。独立的原生 SDK 检查仍按对应任务跟踪。 [机器回执](../gates/evidence/f7-remote-sdk-js-size-20261206/receipt.json)
