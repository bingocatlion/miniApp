# BF-20261205-WEB-167 迟到的状态响应影响关页通知

一个标签页发起订阅状态查询后，另一个标签页可能先成功开启 Web Push。旧响应返回时，原代码把新写入的订阅当成上一个会话的记录，并将本地有效期改为 0，导致 Worker 停止接收。单元回归复现了有效期被改写。

状态查询现在按请求前后的浏览器绑定校验版本和有效期。发现另一标签页已更新绑定时，重新核验有效订阅。旧提示按原版本关闭。Chromium 和 Playwright WebKit 使用真实共享 Cache Storage 和浏览器锁复现双标签时序，并核对新版本有效期。 [订阅状态回执](../../openspec/changes/standalone-web-im/evidence/local-web-push-status-order.json)
