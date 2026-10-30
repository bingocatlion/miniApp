# Uk protocol naming (debrand, code migration S2 + upstream sync 2026-10-27)

Decision sources: user decisions 2026-10-26 (keep the existing numeric constructor/method ids; debrand names,
option Q16-B), the 2026-10-27 user update (UakWeb upstream renamed `TL` -> `UK` itself and is authoritative;
prefix is **Uk / UK / uk_**, not `Uak`), and ADR-0019 "方法号决策变更".

## Rules

1. **Numbers never change.** Constructor ids, `ApiMethodId` values, proto field numbers, enum values and the
   serialization format stay wire-compatible with UakWeb. Only names, comments and file names change
   (guarded by `tests/proto_contract_guard_tests.rs`: `api_method_id_values_are_unique`,
   `proto_schema_uses_uk_prefix_not_legacy_tl_prefix`).
2. **Uk prefix everywhere the legacy schema prefix `Tl` / `TL` / `tl` was used.** Same scheme as upstream:

   | Kind | Scheme | Examples |
   |---|---|---|
   | proto message / Rust type | `Uk<Name>` | `UkUpdate`, `UkUpdates`, `UkMessage`, `UkConstructorId`, `UkNotImplementedHandler` |
   | proto enum value / constant | `UK_<NAME>` | `UK_CONSTRUCTOR_<NAME>` (constructor ids), `API_UK_AUTH_LOGOUT`, `UK_METHODS`, `UK_METHOD_<DOMAIN>_<METHOD>` |
   | proto field / prost oneof module | `uk_<name>` | envelope field `uk_updates = 200`, `uk_update::Kind`, `uk_message::Kind` |
   | Rust module / function / variable | `uk_<name>` / `*_uk_*` | `server::uk_handlers`, `register_all_uk_handlers`, `register_missing_uk_methods`, `send_uk_request_with_response`, `local_user_from_uk_user` |
   | type alias of a generated type | `Uk<Name>` | `MatchmakingSearchRequest as UkMatchmakingSearchRequest`, `UserStatus as UkUserStatus` |
   | comments / log text | `UK` | "UK method {} ({}) not implemented", "UK Updates" |

3. **Generated proto names follow the schema.** Upstream regenerated `types.proto` / `api.proto` / `base.proto`
   with the `Uk` prefix, so the earlier deferral of `TlUpdate` & co. to the wire2 regeneration is resolved.
   The `// UK: <name>#<hex> = <Type>` provenance comments keep the constructor hex ids.
4. **Schema source and generator.** Upstream deleted the textual schema (`api.chat.account.tl`) and the
   `tl_codegen.py` generator; the migrated crate follows (the earlier `uak_api.schema` / `uak_codegen.py`
   renames are removed). `types.proto` + `api.proto` are the source of truth until the wire2 generator
   (AB-P0-03) replaces them.
5. **No third-party brand terms** in `crates/**` (code, comments, docs, test names, file names, package
   metadata). Enforced by `npm run check:brand` (`scripts/migrate/brand-check.mjs`); justified exceptions only
   via `scripts/migrate/brand-allowlist.json`. Neutral wording: "Uk protocol", "updates protocol",
   "request + updates model".
6. **Retired literal kept only as a guard.** `TL_METHOD_` appears once in
   `tests/proto_contract_guard_tests.rs` as the forbidden legacy pattern; no other `Tl`/`TL_`/`tl_` names remain.

## Renames (before -> after)

| Before | After | Origin |
|---|---|---|
| `TlUpdate`, `TlUpdates`, `TlMessage`, `TlConstructorId`, `TlConstructor*` variants | `UkUpdate`, `UkUpdates`, `UkMessage`, `UkConstructorId`, `UkConstructor*` | upstream |
| `TL_CONSTRUCTOR_*` | `UK_CONSTRUCTOR_*` | upstream |
| `API_TL_AUTH_LOGOUT` / `ApiMethodId::ApiTlAuthLogout` (1047706137) | `API_UK_AUTH_LOGOUT` / `ApiMethodId::ApiUkAuthLogout` | upstream |
| `Message.tl_updates = 200`, `message::Payload::TlUpdates` | `Message.uk_updates = 200`, `message::Payload::UkUpdates` | upstream |
| `tl_update::`, `tl_updates::`, `tl_message::` (prost modules) | `uk_update::`, `uk_updates::`, `uk_message::` | upstream |
| `src/{client,server}/tl_handlers.rs` (S2: `uak_handlers.rs`) | `src/{client,server}/uk_handlers.rs` | upstream |
| `register_{all,missing}_tl_{handlers,methods}` (S2: `*_uak_*`) | `register_{all,missing}_uk_{handlers,methods}` | upstream |
| `TL_METHODS`, `TlNotImplementedHandler` | `UK_METHODS`, `UkNotImplementedHandler` | upstream |
| `proto/api.chat.account.tl`, `tools/tl_codegen.py` (S2: `uak_api.schema`, `uak_codegen.py`) | deleted | upstream |
| SDK `send_tl_request[_with_response]`, `local_*_from_tl_*`, `make_tl_*`, `to_tl_*_rights`, `*_from_tl_*`, `auth_log_out_tl` | `send_uk_request[_with_response]`, `local_*_from_uk_*`, `make_uk_*`, `to_uk_*_rights`, `*_from_uk_*`, `auth_log_out_uk` | M-PROTO (same scheme) |
| SDK `TL_METHOD_<DOMAIN>_<METHOD>` constants | `UK_METHOD_<DOMAIN>_<METHOD>` | M-PROTO |
| SDK aliases `TlMatchmaking*`, `TlUserStatus`, `TlChatAdminRights`, `TlChatBannedRights` | `UkMatchmaking*`, `UkUserStatus`, `UkChatAdminRights`, `UkChatBannedRights` | M-PROTO |
| test `api_method_id_enum_does_not_use_tl_method_prefix_anymore` | `api_method_id_enum_does_not_use_legacy_method_prefix_anymore` | M-PROTO |
| `MessageWuKongCtor`, field `message_wu_kong = 4`, `UK_CONSTRUCTOR_MESSAGEWUKONG = 687427331`, SDK `make_wukong_*` | `MessageZymixCtor`, `message_zymix = 4`, `UK_CONSTRUCTOR_MESSAGEZYMIX = 687427331`, `make_zymix_*` | user decision 2026-10-27 (third-party IM name removed; numbers unchanged) |
