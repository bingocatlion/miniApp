# BF-20261205-WEB-144 WASM SDK 历史与发布检查

## 现象

SDK 分叉保留了两处发布检查调用，但对应脚本缺失。打包回归通过正常入口复现 `Required WASM release check is missing or unreadable`，且 npm 的多目标构建另走四个单目标入口，无法准备默认 `pkg`。

两个本地上游副本中的检查脚本内容一致。其检查范围包括带联系人作用域的历史接口、原始历史诊断须显式启用、发布声明和体积预算。原前端路径已随分叉调整，当前产品由独立 Web IM 的 `MessagingClient.getHistory` 读取会话历史。

## 修复

- 编译前检查 SDK 文档和两套公开类型、原始历史的默认关闭及拒绝条件，并检查 Web IM 的历史适配器使用规范会话接口。
- 打包后检查四种目标与默认包的 README、JS、WASM 和完整声明。生成声明继续支持兼容的可选参数形态，公开声明要求传入联系人，Rust 在缺少联系人时返回空历史。
- `npm run build:all` 复用完整打包流程，npm 发布生命周期继续运行原有完整测试和体积检查。

## 验证

```sh
bash sdk/scripts/check-wasm-history-api-docs.sh
node --test sdk/scripts/build-wasm-packaging.test.mjs
```

夹具覆盖完整打包、缺少门禁脚本、公开声明或生成声明缺少作用域、诊断默认开启、超预算和空 WASM。当前冻结 Web WASM 的原始体积为 28,903,038 字节，gzip 为 6,922,584 字节。原始体积上限为 16,777,216 字节，gzip 预算为 2,097,152 字节。只读分析中除名称段后的体积仍大于原始上限。真实生成包的体积和全目标发布仍待核验。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-wasm-release-gates.json)
