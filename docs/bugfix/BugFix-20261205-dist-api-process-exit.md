# 分发压测实例退出判定

分发满载复验中，服务容器终止了两台 API，k6 仍在运行。原运行器继续等待 k6，若 k6 正常退出便会继续生成该阶段汇总，无法保证整个窗口都由三台 API 承载。

运行器每次轮询 k6 都检查三台 API 的子进程状态，收尾时也执行同样检查。发现退出后，保留最后一条诊断采样和已有原始汇总，记录 API PID 和退出码，停止 k6 并让当前阶段以错误结束。此前已经完成的阶段回执可继续查看。

修复前，模拟 API 退出 `-9` 且 k6 返回 0，阶段仍被接受。修复后包含这两条路径的 10 项诊断测试在 macOS 和 ARM64 Docker 内各通过一次。另在仅允许回环通信的 Docker 夹具启动真实三台 API 和 k6，在 35 秒冷测中终止一台测试 API。运行器以 1 退出，保留 CPU 和内存采样，并报告该 API 退出 `-9`。

```sh
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s perf/k6 -p test_dist_baseline_resources.py -v
```
