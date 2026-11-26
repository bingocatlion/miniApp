# BF-20261126-68 Web 本地会话实例隔离

## 复现与原因

Chrome 使用两个具有独立 SDK API 的 `MessagingClient`。先配置宿主 2026，再配置宿主 2027。首个实例的本地分页返回了第二个实例的 `user` 会话，预期为首个实例置顶的 `chat` 会话。分页、按对端详情和按会话 ID 详情都引用最后设置的全局 SDK API。

## 修复

- 三个接口读取调用实例在配置时保存的 SDK API，并在本地查询期间持有同一运行时绑定。`SdkClient` 的多个代理可继续使用共享绑定。
- 切换或显式关闭运行时先清除旧本地入口。未配置的实例返回 `NotReady`。关闭一个客户端时，另一客户端的本地绑定仍可查询。
- 返回对象和现有类型声明沿用 `SdkDialogPage` 与 `SdkDialogSummary`。会话 ID 仍由 Core 校验宿主，64 位字段用 JavaScript `BigInt`。

## 回归用例

`get_local_dialogs_page_reads_core_dialog_api` 在实际 Chrome 运行。测试配置两套互相独立的本地数据库，检查首个宿主的三种查询、第二个宿主不含首个宿主数据、未配置实例拒绝查询、显式关闭后共享代理收到 `NotReady`，以及第二个宿主保持可用。
