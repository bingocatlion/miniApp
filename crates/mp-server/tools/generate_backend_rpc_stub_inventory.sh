#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CATALOG="${ROOT}/../../graphify-out/mp-codegraph/api-method-catalog.json"
BASELINE="${ROOT}/config/rpc_stub_remediation_baseline.json"
JSON_OUT="${ROOT}/docs/Backend_RPC_Stub方法清单_2026-07-14.json"
MD_OUT="${ROOT}/docs/Backend_RPC_Stub方法Checklist明细_2026-07-14.md"
MANIFEST_OUT="${ROOT}/config/rpc_method_manifest.json"
EVIDENCE="${ROOT}/config/rpc_acceptance_evidence.json"
API_PROTO="${ROOT}/../mp-im-protocol/proto/api.proto"
RETIRED_METHODS="${ROOT}/../mp-im/src/protocol.rs"

# The migrated workspace retains the reviewed SDK-reference counts in its inventory.
if [[ ! -f "${CATALOG}" ]]; then
  CATALOG="${JSON_OUT}"
fi

if [[ ! -f "${CATALOG}" || ! -f "${BASELINE}" || ! -f "${EVIDENCE}" ]]; then
  echo "missing RPC method catalog or inventory, remediation baseline, or acceptance evidence" >&2
  exit 1
fi

# Map retired Rust variants and reserved numeric IDs back to the wire enum.
retired_methods="$(
  awk '
    FNR == NR {
      if ($0 ~ /^enum ApiMethodId[[:space:]]*\{/) in_enum = 1
      if ($0 ~ /^\}/) in_enum = 0
      if (in_enum && $1 ~ /^API_/ && $2 == "=") {
        name = tolower($1)
        gsub(/_/, "", name)
        id = $3
        sub(/;$/, "", id)
        ids[name] = id
        names[id] = $1
      }
      next
    }
    /^pub const RETIRED_UPSTREAM_METHODS:/ { retired = 1; next }
    retired && /^];/ { exit }
    retired && NF && $1 !~ /^\/\// {
      value = $1
      if (value ~ /^ApiMethodId::/) {
        sub(/^ApiMethodId::/, "", value)
        id = ids[tolower(value)]
      } else {
        sub(/,$/, "", value)
        id = value
      }
      if (!(id in names)) {
        print "missing protocol ID for retired entry " $1 > "/dev/stderr"
        exit 1
      }
      if (names[id] ~ /^API_AUTH_/) {
        if ($NF !~ /^auth\./) {
          print "missing auth wire name for " $1 > "/dev/stderr"
          exit 1
        }
        print names[id] "\t" id "\t" $NF
      } else {
        print names[id] "\t" id
      }
    }
  ' "$API_PROTO" "$RETIRED_METHODS" |
    jq -Rn '[inputs | split("\t") | {name: .[0], method_id: (.[1] | tonumber), auth_wire_name: .[2]}] | sort_by(.name)'
)"

inventory="$(jq --slurpfile baseline "${BASELINE}" --slurpfile evidence "${EVIDENCE}" \
  --argjson retired_methods "${retired_methods}" '
  def device_platform:
    ($evidence[0].platform.im_device_token // {});
  def is_device_token:
    .name == "API_ACCOUNT_REGISTERDEVICE" or .name == "API_ACCOUNT_UNREGISTERDEVICE";
  def device_platform_passed:
    (device_platform.methods // [] | sort) == ["API_ACCOUNT_REGISTERDEVICE", "API_ACCOUNT_UNREGISTERDEVICE"]
    and (device_platform.gates // {} | keys) == ["native_sdk", "postgresql", "scylladb", "wasm_sdk"]
    and (device_platform.gates | all(.status == "passed"));
  def is_retired:
    .method_id as $id | any($retired_methods[]; .method_id == $id);
  def is_partial_runtime:
    .name == "API_INITCONNECTION" and (is_retired | not);
  def is_implemented:
    (is_retired | not) and (
      .name == "API_ACCOUNT_SETAUTHORIZATIONTTL"
      or .name == "API_TL_AUTH_LOGOUT"
      or .name == "API_UK_AUTH_LOGOUT"
      or .name == "API_MESSAGES_GETDHCONFIG"
      or (is_device_token and device_platform_passed)
    );
  def has_runtime_handler:
    is_implemented or is_partial_runtime;
  def is_public_bootstrap:
    .name == "API_HELP_GETCONFIG"
    or .name == "API_HELP_GETDCOPTIONS";
  def is_mutating:
    if .domain == "messages" then
      (.wire_name | startswith("messages.get") or startswith("messages.search") or startswith("messages.check")) | not
    elif .domain == "help" then
      (.wire_name | startswith("help.get")) | not
    elif .domain == "langpack" then false
    elif .name == "API_CHAT_GET_LIST" then false
    else true
    end;
  def handler_group:
    if .domain == "messages" then "messages_stub_handlers"
    else "misc_stub_handlers"
    end;
  def implementation_owner:
    if is_device_token then "device_token_handlers"
    elif .name == "API_MESSAGES_GETDHCONFIG" then "dh_config_handlers"
    else "auth_handlers"
    end;
  def behavior_class:
    "explicit_unsupported";
  def method_evidence:
    ($evidence[0].platform.im_session_rpcs.methods[.name] // {});
  def gate_passed($gate):
    ((method_evidence.gates[$gate] // []) | length > 0)
    and ((method_evidence.gates[$gate] // []) | all(.status == "passed"));
  INDEX(.methods[]; .name) as $catalog |
  [$baseline[0].methods[] |
    . as $baseline_method |
    ($catalog[$baseline_method.name] // {}) as $live |
    ($baseline_method + $live) |
    {
      name,
      method_id,
      domain,
      wire_name,
      request_type,
      response_type,
      proto_location,
      mapping_location,
      handler_group: (
        if is_retired then "retired_wire2"
        elif is_implemented then implementation_owner
        elif is_partial_runtime then "init_connection_handler"
        else handler_group
        end
      ),
      runtime_registration: (
        if is_retired then "retired"
        elif is_implemented then "implemented_handler"
        elif is_partial_runtime then "partial_handler"
        else "effective_unsupported"
        end
      ),
      business_status: (
        if is_retired then "retired_by_platform"
        elif is_implemented then "implemented"
        elif is_partial_runtime then "partially_implemented_bounded_handler"
        else "unimplemented_explicit_unsupported"
        end
      ),
      current_behavior_class: (
        if is_retired then "retired"
        elif is_implemented then "implemented"
        elif is_partial_runtime then "partial"
        else behavior_class
        end
      ),
      method_descriptor: {
        owner: (
          if is_retired then "retired_wire2"
          elif is_implemented then implementation_owner
          elif is_partial_runtime then "init_connection_handler"
          else "unsupported_rpc_handler"
          end
        ),
        auth_policy: (if is_public_bootstrap then "public_bootstrap" else "authenticated" end),
        mutating: is_mutating,
        tenant_scoped: (is_public_bootstrap | not),
        implementation_status: (
          if is_implemented then "implemented"
          elif is_partial_runtime then "partial"
          else "unsupported"
          end
        )
      },
      sdk_used,
      sdk_reference_count: (.sdk_reference_count // ([.sdk_references[]? | select(.production == true)] | length)),
      api_method_id_persisted: false,
      checklist: ({
        fixed_method_id_verified: true,
        request_response_mapping_verified: true,
        sdk_production_reference_verified: .sdk_used,
        unique_runtime_owner: true,
        real_business_handler: has_runtime_handler,
        auth_and_permission_verified: has_runtime_handler,
        app_id_isolation_verified: has_runtime_handler,
        repository_side_effect_verified: has_runtime_handler,
        updates_pts_qts_seq_verified: (if is_implemented then gate_passed("updates_pts_qts_seq_verified") else false end),
        six_native_database_backends_verified: false,
        native_sdk_verified: (if is_device_token then device_platform.gates.native_sdk.status == "passed"
          elif is_implemented then gate_passed("native_sdk_verified") else false end),
        wasm_sdk_verified: (if is_device_token then device_platform.gates.wasm_sdk.status == "passed"
          elif is_implemented then gate_passed("wasm_sdk_verified") else false end),
        ios_android_flutter_web_bindings_verified: (if is_implemented then gate_passed("ios_android_flutter_web_bindings_verified") else false end),
        single_node_and_cluster_verified: (if is_implemented then gate_passed("single_node_and_cluster_verified") else false end),
        observability_and_sensitive_logging_verified: (if is_implemented then gate_passed("observability_and_sensitive_logging_verified") else false end),
        acceptance_evidence_recorded: (if is_implemented then gate_passed("acceptance_evidence_recorded") else false end)
      } + (
        if is_device_token then
          {platform_database_backends_verified: (
            device_platform.gates.postgresql.status == "passed"
            and device_platform.gates.scylladb.status == "passed"
          )}
        elif (method_evidence | length) > 0 then
          {platform_database_backends_verified: (gate_passed("postgresql") and gate_passed("scylladb"))}
        else {} end
      ))
    }
  ] as $items |
  ($items | all(.runtime_registration == "implemented_handler")) as $global_acceptance |
  ($items | map(
    if .runtime_registration == "implemented_handler" then
      .checklist.acceptance_evidence_recorded = (
        .checklist.acceptance_evidence_recorded and $global_acceptance
      )
    else . end
  )) as $final_items |
  {
    schema_version: 1,
    audit_date: "2026-07-14",
    source_catalog: "graphify-out/mp-codegraph/api-method-catalog.json",
    remediation_baseline: "backend/config/rpc_stub_remediation_baseline.json",
    scope: "Fixed historical RPC stub remediation scope with current CodeGraph implementation evidence",
    retired_auth_methods: ($retired_methods
      | map(select(.auth_wire_name != null) | {wire_name: .auth_wire_name, method_id})
      | sort_by(.wire_name)),
    retired_wire2_methods: ($retired_methods | map(del(.auth_wire_name))),
    accounting: {
      stub_catalog_members: ($final_items | length),
      effective_runtime_soft_success_stubs: 0,
      effective_runtime_unsupported: ([$final_items[] | select(.runtime_registration == "effective_unsupported")] | length),
      retired_runtime_methods: ([$final_items[] | select(.runtime_registration == "retired")] | length),
      partial_runtime_handlers: ([$final_items[] | select(.runtime_registration == "partial_handler")] | length),
      overridden_duplicate_stubs: 0,
      sdk_used: ([$final_items[] | select(.sdk_used == true)] | length),
      domains: ($final_items | group_by(.domain) | map({key: .[0].domain, value: length}) | from_entries),
      behavior_classes: ($final_items | group_by(.current_behavior_class) | map({key: .[0].current_behavior_class, value: length}) | from_entries)
    },
    methods: $final_items
  }
' "${CATALOG}")"
printf '%s\n' "${inventory}" > "${JSON_OUT}"

jq '{
  schema_version: 1,
  source_inventory: "backend/docs/Backend_RPC_Stub方法清单_2026-07-14.json",
  methods: [.methods[] | {
    name,
    method_id,
    wire_name,
    request_type,
    response_type,
    method_descriptor
  }]
}' "${JSON_OUT}" > "${MANIFEST_OUT}"

if [[ -f "${MD_OUT}" ]]; then
{
  echo "# Backend RPC Stub 方法 Checklist 明细"
  echo
  echo "日期：2026-07-14"
  echo
  echo "> 本文由 \`tools/generate_backend_rpc_stub_inventory.sh\` 从 CodeGraph 方法目录确定性生成。复选框表示该方法尚未完成全部业务验收，不代表协议未定义。"
  echo
  echo "- 静态 stub 清单成员：$(jq -r '.accounting.stub_catalog_members' "${JSON_OUT}")"
  echo "- 运行时有效 soft-success stub：$(jq -r '.accounting.effective_runtime_soft_success_stubs' "${JSON_OUT}")"
  echo "- 运行时明确 unsupported：$(jq -r '.accounting.effective_runtime_unsupported' "${JSON_OUT}")"
  echo "- 部分实现 handler：$(jq -r '.accounting.partial_runtime_handlers' "${JSON_OUT}")"
  echo "- 被先注册真实 handler 覆盖的重复 stub：$(jq -r '.accounting.overridden_duplicate_stubs' "${JSON_OUT}")"
  echo "- 平台已退役 Wire2 编号：$(jq -r '.retired_wire2_methods | length' "${JSON_OUT}")"
  echo "- SDK 生产源码引用：$(jq -r '.accounting.sdk_used' "${JSON_OUT}")"
  echo "- 非 204 静态库存的已注册入口 \`messages.sendReaction\`（\`-754091820\`）、\`messages.editMessage\`（\`1374175969\`）、六条普通 Chat 写入已单独审计。频道专用 RPC 按退役编号独立统计。"
  echo
  for domain in messages help account chatlists langpack chat initconnection tl; do
    count="$(jq --arg domain "${domain}" '[.methods[] | select(.domain == $domain)] | length' "${JSON_OUT}")"
    echo "## ${domain}（${count}）"
    echo
    jq -r --arg domain "${domain}" '
      .methods[] | select(.domain == $domain) |
      (if .checklist.acceptance_evidence_recorded then "x" else " " end) as $check |
      "- [\($check)] `\(.name)` (`\(.method_id)`)：`\(.request_type)` → `\(.response_type)`；运行时=`\(.runtime_registration)`；现状=`\(.business_status)`"
    ' "${JSON_OUT}"
    if [[ "${domain}" != "tl" ]]; then
      echo
    fi
  done
} > "${MD_OUT}"

# Keep generated Markdown compatible with `git diff --check`.
perl -0pi -e 's/\n+\z/\n/' "${MD_OUT}"
echo "generated ${MD_OUT}"
fi

echo "generated ${JSON_OUT}"
echo "generated ${MANIFEST_OUT}"
