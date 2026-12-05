# F7 11.3 Harmony 下架与断网验收

Harmony 的实际 N-API、Rust SDK 和启动包装在 macOS Node 中连接本机分发服务。设备经 Host Key 签名登记，发布包进入启动包装后，合同核对 `mplt_` 票据、规范入口和 ZIP 的 SHA-256。随后在隔离 Docker PostgreSQL 将同一发布置为下架，实测分发返回 HTTP 200、`delisted/keep` 且无票据，宿主返回 9018。 [验收回执](../gates/evidence/f7-local-harmony-delisted/receipt.json)

保持当前 SDK 时，断网会中断启动检查。释放并重新打开 SDK 后，首次请求变成设备登记。夹具在两条路径都直接断开连接，从而复现实际网络故障。当前 SDK、重开后的别名和规范 App ID 三次启动均返回 9018。拒绝期间未创建新容器、读取清单或发起卸载。已下载的 ZIP 摘要一致，测试结束恢复发布的上架状态。 [复验入口](../../examples/host-demo/harmony/README.md#本机下架与断网验收)

使用 Dimina 1.8.0 的配置类和 `DMPMap`，设备呈现和包操作由宿主边界夹具记录。本次复用了此前构建的同一套 Harmony 本机 Rust 静态库，重新链接测试 N-API。F7 保持 47/67，Harmony NEXT 的实际容器界面验收仍待 11.5。 [OpenSpec 任务](../../openspec/changes/f7-host-integration-harmony/tasks.md)
