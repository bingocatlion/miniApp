# Bridge v1 fixtures

`catalog.json` defines the 80 qualified events in bridge protocol §2 and §6. Each event contains its request parameters, a canonical success example, and references to named failure examples. The shared `envelope` supplies `__mp` for one-shot calls. The test that starts a container supplies its issued ticket when calling `materializeFixture`. For `onEvent`, the request is `null` because dimina does not pass subscription arguments. Stream errors use `type: error` and the subscription ID.

`implemented` describes the handlers available in the Rust bridge today. Success examples for pending events document the intended wire contract. Module-level feature and capability apply in addition to any event-specific requirement. [Bridge protocol](../../../docs/detailed-design/sdk/ext-bridge-protocol.md)

```sh
node sdk/tests/bridge-fixtures/validate.mjs
node --test sdk/tests/bridge-fixtures/validate.test.mjs
node sdk/tests/bridge-fixtures/gen.mjs
node sdk/tests/bridge-fixtures/gen.mjs --check
```

Run the generator after editing the catalog. It writes the Rust, Kotlin, Swift, ArkTS, and TypeScript event lists. The `sdk-bridge-fixtures` workflow job validates the JSON Schema, checks the event names against the protocol tables, and rejects generated files that differ from the catalog.
