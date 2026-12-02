# F3 向 F5 交付设备证书样本

F3 10.4 完成，进度 47/78。独立 IM 工作流在 `418f9cb4` 的 `feature-contracts (im)` 作业通过。真实 PostgreSQL 的证书合同目标为 3 项通过，包含公开 API 验签和对等端注册。四种样本分别验证有效、过期、跨宿主、篡改。当前证书样本、验签器、P2P 授权代码和测试内容与该作业的版本一致。 [CI 作业](https://github.com/bingocatlion/miniApp/actions/runs/46892005246/job/143498321867) [证书文档](../detailed-design/services/mp-auth.md#设备证书编码)

路径门禁的回归先复现修改 `device_certificate.rs` 不触发独立 IM 门禁。补上验签器、共享样本与 PostgreSQL 合同三条路径后，17 项 CI 配置测试通过。全量兼容网关清单、物理双设备及 G4 仍由对应任务验收。
