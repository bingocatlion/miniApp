# 兼容优化器释放后停止监控

`MessageDeliveryOptimizer::new` 默认启动周期监控。原任务只持有连接池和指标的共享引用，释放优化器后仍继续取新一轮工作。回归先添加连接并观察公开指标更新，再释放优化器并等待任务释放两份状态。旧实现等待超时，报出 `dropping the optimizer should release both monitored resources: Elapsed(())`。

连接池、性能统计以及原模拟投递接口迁入 `mp-im::routing::performance`。优化器持有共享 `PeriodicTask`，最后一个所有者释放后关闭任务信号，任务结束当前本机统计并释放状态。兼容宿主从原模块路径导出同一组类型。 [共享实现与回归](../../crates/mp-im/src/routing/performance.rs)

六项属性测试将异步断言结果传回 Proptest。连接样本按实际登记的账号检查，延迟与结果组成同一条采样记录，95% 判定用整数交叉相乘计算期望。回执仍对应兼容模拟投递，实际端到端延迟按协议压测记录。 [IM 性能基线](../../perf/baseline/im.json)
