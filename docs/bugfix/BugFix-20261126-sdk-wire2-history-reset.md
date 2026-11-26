# BF-20261126-66 Wire2 位置失效后的历史恢复

## 复现与原因

认证设备完成首次同步并缓存一页私聊历史后，服务端用 `updatesDifferenceTooLong` 返回 `pts_too_long`。实际 Noise 回归的 RED 收到 `Serialization("envelope v2 difference is outside the supported plain-message page contract")`。普通差量只接收可直接应用的消息与状态页，缓存也没有可跨会话恢复的失效标记。服务端回退时，`SYNC_POSITION_AHEAD` 的队列明细同样需要进入重建流程。

## 修复

- 仅已认证的 PTS 或 SEQ 过期或超前响应启动规范历史重建。事务按宿主、账号和设备清除历史覆盖、会话进度及 SEQ 条目，递增代次，保存待取基线状态。设备 QTS 保留原值。
- 新基线和待首屏状态同批提交。SDK 按检查点继续差量及 `getDialogs`，首屏提交后恢复历史读取。基线暂不可用时，下次同步或重开数据库继续这一流程。
- 历史请求检查开始时的重建代次，回包写入时在同一事务中再次校验。已经启动的旧代次页会被取消。旧格式的会话进度默认处于就绪状态及第 0 代。

## 回归用例

- `wire2_envelope_sync` 覆盖 PTS 保留窗口耗尽、服务端 SEQ 回退、受影响范围的历史失效，以及 SQLite 在基线请求失败后重开和恢复。夹具确认高位 QTS 沿用本地值。
- `wasm_account_sync_cursor` 重开快照检查基线失败后的待恢复状态，验证同库另一设备的历史和频道位置保留。
- `should_cancel_a_page_from_an_earlier_history_generation` 确认已经收到的旧页无法重新写回失效范围。
