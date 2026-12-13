# 已上传附件明确未入队时仍等待未知回执

原流程把上传成功后发生的提交错误统一视为结果未知。SDK 明确还未准备好发件箱时，界面因此等待不存在的回执，并阻止移除附件。

明确未入队的文件可以移除，或者沿用已确认的对象、消息标识和原附言重试。更早的提交仍无明确结果时，后续入队前错误不能解除原回执核对。当前输入框的其他草稿不参与附件重试。

单元回归先复现错误状态，覆盖重试前后两种结果。Chromium 和 Playwright WebKit 使用受控 SDK 验证原件复用、移除及草稿。 [回执](../../openspec/changes/standalone-web-im/evidence/local-web-attachment-submit-not-ready.json)
