# Bridge v1 fixtures

`catalog.json` defines the 81 qualified events in bridge protocol §2 and §6. Each event contains its request parameters, a canonical success example, and references to named failure examples. The shared `envelope` supplies `__mp` for one-shot calls. The test that starts a container supplies its issued ticket when calling `materializeFixture`. For `onEvent`, the request is `null` because dimina does not pass subscription arguments. Stream errors use `type: error` and the subscription ID.

`implemented` describes the handlers available in the Rust bridge today. Success examples for pending events document the intended wire contract. Module-level feature and capability apply in addition to any event-specific requirement. `native_only` can also be set on an individual event. Web rejects that event with `not_compiled` even when its module is available. [Bridge protocol](../../../docs/detailed-design/sdk/ext-bridge-protocol.md)

```sh
node sdk/tests/bridge-fixtures/validate.mjs
node --test sdk/tests/bridge-fixtures/validate.test.mjs
node sdk/tests/bridge-fixtures/gen.mjs
node sdk/tests/bridge-fixtures/gen.mjs --check
```

Run the generator after editing the catalog. It writes the Rust, Kotlin, Swift, ArkTS, and TypeScript event lists. The `sdk-bridge-fixtures` workflow job validates the JSON Schema, checks the event names against the protocol tables, and rejects generated files that differ from the catalog.

## Desktop runtime contract

```sh
cargo test --locked -p mp-sdk-core --test bridge_fixtures
cargo test --locked -p mp-sdk-core --test bridge_fixtures --features im-group,p2p,animation
```

The test target opens signed launch sessions against loopback distribution and Auth fixtures. It dispatches the catalog's request parameters through the native Rust bridge, checks ticket rejection for every event, and checks the feature gate or pending-handler response for unimplemented routes. It also exercises launch information, authorization snapshots, trust-domain rejection, cancellation, IM credential denial, and subscription recovery. The IM configuration checks the exact `MPIM.onEvent` overflow packet, continuity of a neighboring watch, and the recovered snapshot.

With file, media and P2P features enabled, the same target checks module and launch isolation, repeat cancellation, and one terminal packet per live subscription. The Web fixture with media enabled checks file and media registration and terminal packets in the real Dimina worker.

The catalog specifies `MPAuth.authorize` cancellation and scope failures. Their runtime coverage requires the authorization handler. Its current native fixture exercises the documented pending-handler response.
