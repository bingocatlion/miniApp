# 通话适配器统一检查 Auth 设备绑定

直接传入已创建的加密实例时，原运行时跳过了工厂路径的 Auth 检查。工厂路径的额外 Auth 请求遇到 503 时，运行时启动直接失败，聊天也无法进入自身的核验步骤。

预创建实例和工厂都需要确认当前设备与原账号的 Auth 绑定。通话核验暂不可用仅使该次通话初始化失败。聊天依旧等待独立 Auth 检查。回归验证旧绑定不会获得通话端口，以及首次通话检查收到 503 后，聊天核验成功仍可入队消息。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-call-authority-bootstrap.json)
