# 本地宿主分发服务

`mock-dist` 在回环地址启动，读取 F3 导出的启动和清单样本。设备登记、清单令牌轮换、启动检查和清单使用 `/v1/dist` 下的正式路由。清单中的 zip 地址、SHA-256、字节数和 Web 资源地址来自当前本地构建。测试令牌在进程内签发。

## 准备运行资源

在仓库根目录构建现有示例小程序，再把同一份 `main/` 内容打包给原生宿主。

```sh
demo_build=$(mktemp -d)
npm exec --yes --package=@dimina/compiler@1.3.3 -- dmcc build \
  -c sdk/platforms/web/browser/fixture -s "$demo_build/web"
(
  cd "$demo_build/web/mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ"
  zip -q -r "$demo_build/demo.zip" main
)
node examples/host-demo/mock-dist/server.mjs \
  --native-package "$demo_build/demo.zip" --web-assets "$demo_build/web" --port 5129
```

启动后输出 HTTP 源，可设置 `--mode online`、`refused`、`uninstall` 或 `offline`。运行中用控制路由切换。

```sh
curl -fsS http://127.0.0.1:5129/__demo/state \
  -H 'Content-Type: application/json' -d '{"mode":"uninstall"}'
```

`refused` 让启动检查返回 `allowed=false` 及 `action=keep`。`uninstall` 使用 F3 的原始下架样本。`offline` 断开分发连接，控制路由仍可切回 `online`。真实签名和 SDK 离线缓存各自使用对应的宿主合约验收。

```sh
node --test examples/host-demo/mock-dist/server.test.mjs
```
