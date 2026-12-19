# Harmony HAR 工程清单版本同步

装配脚本原来在两个 HAR 模块中写入固定版本，并直接复制 NAPI 类型包清单。Cargo 版本夹具为 0.2.3 时，三个输出清单仍为 0.1.0。

装配先从锁定的 Cargo 工作区读取 `mp-sdk-core`、`mp-sdk-c-abi-core` 和 `mp-sdk-harmony`。源版本对齐后，两个 HAR 模块和 NAPI 类型包的输出清单使用同一个 core 版本。版本漂移会在输出工程前报错。现有 NAPI 库继续按 ABI 核对并按原字节复制。

```sh
python3 -m unittest discover -s scripts/ci -p 'test_stage_*.py'
```

用 Dimina 1.8.0 及先前交叉链接的两份原生库验证了工程装配。已检查包名、版本、依赖方向与 ELF 摘要。 [装配回执](../gates/evidence/f7-local-harmony-har-version-20261205/receipt.json)
