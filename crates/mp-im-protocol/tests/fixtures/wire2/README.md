# wire2 test fixtures

The catalog, field lock, protobuf text, and golden vectors are copied from
zymi-windows commit `a352bf1` under `docs/protocol/wire/`. The catalog verifies
pending authentication, the field lock and protobuf text verify control frames,
and the vectors check byte-for-byte encoding and decoding.

Run `cargo test -p mp-im-protocol --features client,server --lib wire2::`.
