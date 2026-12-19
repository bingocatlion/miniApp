# Owl SDK Build Scripts

This directory contains comprehensive build scripts for the Owl SDK multi-platform bindings.

## Overview

The build system supports building for multiple platforms with error handling, validation, and parallel execution:

- **Android** (Kotlin/Java) - ARM64, ARMv7, x86_64, x86
- **iOS** (Swift) - Device and Simulator architectures
- **WASM** (JavaScript/TypeScript) - Web, Node.js, Bundler targets
- **Dart/Flutter** - Cross-platform FFI bindings

## Quick Start

### Build All Platforms
```bash
# Development build
./scripts/build-all.sh

# Production build with optimizations
./scripts/build-all.sh --production

# Parallel build for faster CI/CD
./scripts/build-all.sh --parallel --production
```

### Build Specific Platforms
```bash
# Android only
./scripts/build-all.sh --android

# iOS only (macOS required)
./scripts/build-all.sh --ios

# WASM only
./scripts/build-all.sh --wasm

# Dart only
./scripts/build-all.sh --dart
```

## Build Scripts

### Core Scripts

#### `build-all.sh` - Comprehensive Build System
The main build orchestrator with advanced features:

**Features:**
- ✅ Error handling and validation
- ✅ Parallel building support
- ✅ Production optimizations (LTO, opt-level=3)
- ✅ Artifact verification
- ✅ Comprehensive reporting
- ✅ Clean build support

**Usage:**
```bash
./scripts/build-all.sh [OPTIONS]

Platform Options:
  --android            Build Android bindings (Kotlin/Java)
  --ios                Build iOS bindings (Swift)
  --wasm               Build WASM bindings (JavaScript/TypeScript)
  --dart               Build Dart FFI bindings
  --all                Build all platforms (default)

Build Options:
  --production         Enable production optimizations (LTO, opt-level=3)
  --parallel           Run platform builds in parallel
  --clean              Clean build artifacts before building
  --validate           Validate build artifacts after building

Other Options:
  --core-only          Build only core SDK and FFI bindings
  --skip-ffi           Skip FFI bindings build
```

#### `build-parallel.sh` - Parallel Build Orchestrator
Specialized script for running platform builds in parallel:

**Features:**
- ⚡ Maximum parallelization
- 📊 Real-time progress monitoring
- 📝 Detailed build logs
- 📈 Performance analysis
- 🔄 Automatic job management

**Usage:**
```bash
./scripts/build-parallel.sh [OPTIONS]

Monitoring Options:
  --show-progress      Show real-time build progress
  --show-logs          Display build logs after completion
  --show-all-logs      Show complete logs (not just failures)
  --keep-logs          Preserve build logs after completion
```

#### `validate-build.sh` - Build Validation
Comprehensive validation of build artifacts:

**Features:**
- 🔍 Artifact verification
- 📏 Size analysis
- 🧪 Basic functionality tests
- 📊 Validation reporting
- ✅ Pass/fail determination

**Usage:**
```bash
./scripts/validate-build.sh [OPTIONS]

Options:
  --core-only          Validate only core SDK and FFI bindings
  --android-only       Validate only Android artifacts
  --ios-only           Validate only iOS artifacts
  --wasm-only          Validate only WASM artifacts
  --dart-only          Validate only Dart artifacts
  --skip-tests         Skip basic functionality tests
```

### Platform-Specific Scripts

#### `build-android.sh` - Android Build System
Builds Android bindings with JNI libraries and Kotlin bindings.

**Features:**
- 🤖 Local builds target `arm64-v8a`. Pass `--all-abis` for `arm64-v8a`, `armeabi-v7a` and `x86_64`.
- The build uses `jq` to read Cargo's output and generates Kotlin from the filtered UDL for the Android library.
- 📱 Android NDK integration
- 🔧 Automatic tool installation
- 📦 AAR package preparation
- 🧹 Resource cleanup

#### `build-ios.sh` - iOS Build System
Builds iOS bindings with XCFramework and Swift bindings.

**Features:**
- 🍎 Universal binary support
- 📱 Device and Simulator architectures
- 📦 XCFramework generation
- 🔗 Swift Package Manager support
- 🍫 CocoaPods integration

#### `build-wasm.sh` - WASM Build System
Builds WASM bindings for web and Node.js environments.

`npm run build:all` in `bindings-wasm` uses the complete SDK build. Before
starting the toolchain, the wrapper checks the SDK's scoped history declarations,
the raw history diagnostic default, and the Web IM history adapter. After
packaging, it checks the generated declarations, the copied public
declarations and README, and the existing WASM size limits.

The full build stages all five package outputs on the same filesystem and
keeps the installed packages available during compilation and validation.
Once the checks pass, the wrapper moves the validated outputs into place.
A move failure or handled interruption restores the previous set of packages.
Only one full build can run at a time. If the filesystem prevents restoration,
the wrapper reports the staging directory and retains the previous packages there.

Each target ships the public declaration files from `bindings-wasm/types/`.
Run `node --test sdk/scripts/build-wasm-packaging.test.mjs` from the repository
root to check package layout, failed checks and restoration without compiling WASM.

**Features:**
- 🌐 Multiple target formats (web, nodejs, bundler, no-modules)
- 📏 Size optimization (< 2MB gzipped)
- 📝 TypeScript definitions
- 📦 npm package preparation

#### `build-dart.sh` - Dart FFI Build System
Builds Dart FFI bindings for Flutter applications.

The script uses the repository's `target/` by default. Set `CARGO_TARGET_DIR` to
use a different output directory for building, copying, or `--verify-only`.
Relative paths are resolved from the directory that invokes the script.

**Features:**
- 🎯 Multi-platform support
- 🔗 FFI bindings generation
- 📱 Flutter plugin structure
- 🧪 Automatic testing

### Utility Scripts

#### `build-production.sh` - Production Optimizations
Specialized production build with maximum optimizations.

#### `build-config.sh` - Shared Configuration
Common configuration and utility functions for all build scripts.

#### `run-updates-storage-benchmarks.sh` - Updates Storage Performance Baseline
Runs native Updates storage performance tests and writes an auditable log:
- `batch_write_throughput_reaches_1000_messages_per_second`
- `query_performance_dialog_and_history_under_budget` (ignored test, enabled by default)

Usage:
```bash
bash sdk/scripts/run-updates-storage-benchmarks.sh
# optional:
bash sdk/scripts/run-updates-storage-benchmarks.sh --out /tmp/updates_perf.log
```

Output:
- A single evidence log with per-case status/duration and final `validation_result: PASS|FAIL`.

#### `run-updates-migration-audit.sh` - Updates DB Migration Audit Tool
Runs migration-to-latest on a target SQLite DB (via `updates_migration_audit` binary) and audits:
- schema version (default expect `>= 2`)
- required table existence
- required `app_id` columns for multi-tenant isolation

Usage:
```bash
bash sdk/scripts/run-updates-migration-audit.sh \
  --db /tmp/updates.db \
  --app-id 1001 \
  --report /tmp/updates_migration_report.log
```

Output:
- Command log (`--out`)
- Optional structured report (`--report`) with `validation_result: PASS|FAIL`.

#### `collect-success-criteria-evidence.sh` - 13项成功度量证据快照
Collects an auditable snapshot for current success-criteria closure status:
- runs release closure status
- runs updates storage benchmark
- runs updates migration audit
- runs comprehensive performance tests
- records tool availability (`cargo llvm-cov`) and current DONE/PENDING/EXTERNAL split
- supports reusing an existing coverage log (`--coverage-log`) and auto-detects `FULL` vs `UPDATES_SUBSET`

Usage:
```bash
bash sdk/scripts/collect-success-criteria-evidence.sh
# optional:
bash sdk/scripts/collect-success-criteria-evidence.sh --out /tmp/success_criteria.md
bash sdk/scripts/collect-success-criteria-evidence.sh \
  --skip-internal-checks \
  --coverage-log /tmp/sdk_core_coverage_summary_2026-04-05_r2.log \
  --out /tmp/success_criteria_from_full_cov.md
```

Output:
- Markdown evidence snapshot with all generated evidence file paths.

#### `build-success-criteria-baseline-pack.sh` - 成功度量基线对比包
Builds a normalized baseline comparison pack from existing logs (no heavy test execution):
- current benchmark/comprehensive/coverage normalization
- current SDK core complexity snapshot generation
- optional legacy baseline comparison (benchmark/coverage/complexity)
- explicit mapping to remaining `PENDING_DATA` closure status

Usage:
```bash
bash sdk/scripts/build-success-criteria-baseline-pack.sh
# optional:
bash sdk/scripts/build-success-criteria-baseline-pack.sh \
  --legacy-bench-log /path/to/legacy_bench.log \
  --legacy-coverage-log /path/to/legacy_coverage.log \
  --legacy-complexity /path/to/legacy_complexity.log \
  --out /tmp/success_criteria_baseline_pack.md
```

Output:
- Markdown baseline pack with current/legacy metrics and gaps.
- Current complexity snapshot (key/value + top files by lines).

#### `validate-success-criteria-pending-env.sh` - PENDING_DATA 输入预校验
Validates pending-data env inputs before generating closure evidence:
- default mode: validates baseline delta required fields
- strict mode: validates all 7 `PENDING_DATA` evidence fields
- optional semantic mode: validates content markers for local evidence files

Usage:
```bash
bash sdk/scripts/validate-success-criteria-pending-env.sh \
  --env sdk/docs/evidence/success_criteria_pending_input_template_2026-04-05.env

bash sdk/scripts/validate-success-criteria-pending-env.sh \
  --env /path/to/pending_input.env \
  --strict \
  --semantic-checks
```

Output:
- Validation result with missing/invalid/file-not-found details.

#### `run-success-criteria-pending-from-env.sh` - PENDING_DATA 一键收敛入口
Runs pending-data closure flow from env:
- validates env
- generates baseline pack (with legacy deltas when provided)
- refreshes success snapshot
- writes pending-data input snapshot
- supports optional semantic validation (`--semantic-checks`)

Usage:
```bash
bash sdk/scripts/run-success-criteria-pending-from-env.sh \
  --env /path/to/pending_input.env

bash sdk/scripts/run-success-criteria-pending-from-env.sh \
  --env /path/to/pending_input.env \
  --strict \
  --semantic-checks
```

Template:
- `sdk/docs/evidence/success_criteria_pending_input_template_2026-04-05.env`

#### `check-sdk-closure-status.sh` - SDK闭环统一状态报告
Builds one combined status report for:
- release closure counts
- external closure env validation
- pending-data env validation (default + strict)
- optional strict semantic checks (`--pending-semantic`)

Usage:
```bash
bash sdk/scripts/check-sdk-closure-status.sh
# optional:
bash sdk/scripts/check-sdk-closure-status.sh \
  --external-env sdk/docs/evidence/external_closure_input_template_2026-04-05.env \
  --pending-env sdk/docs/evidence/success_criteria_pending_input_template_2026-04-05.env \
  --pending-semantic \
  --out sdk/docs/evidence/SDK_Closure_Combined_Status_$(date +%Y-%m-%d_%H%M).md
```

Output:
- Markdown combined status report with missing-field counts and validator raw output.

Related doc:
- `sdk/docs/evidence/SDK_Closure_Quickstart_2026-04-05.md`

#### `run-sdk-closure-gate.sh` - SDK闭环闸门判定
Runs closure gates and returns pass/fail:
- release gate: `blocked=0 && open=0`
- external env gate: validation PASS
- pending strict gate: validation PASS (semantic checks enabled by default)
- failure report includes dynamic `Next Action` commands based on failed gates only

Usage:
```bash
bash sdk/scripts/run-sdk-closure-gate.sh
# optional:
bash sdk/scripts/run-sdk-closure-gate.sh \
  --external-env sdk/docs/evidence/external_closure_input_template_2026-04-05.env \
  --pending-env sdk/docs/evidence/success_criteria_pending_input_template_2026-04-05.env \
  --out sdk/docs/evidence/SDK_Closure_Gate_Report_$(date +%Y-%m-%d_%H%M).md \
  --combined-out sdk/docs/evidence/SDK_Closure_Combined_Status_$(date +%Y-%m-%d_%H%M).md

# optional (disable semantic checks in pending strict validator):
bash sdk/scripts/run-sdk-closure-gate.sh --skip-pending-semantic
```

Exit code:
- `0`: gate pass
- `2`: gate fail

#### `run-sdk-internal-closure-gate.sh` - SDK内部闭环闸门
Runs internal closure gate and returns pass/fail (ignores external evidence completeness):
- internal release gate: `open=0`
- pending default gate: validation PASS
- pending strict gate: validation PASS
- external result is still reported as context, but not used as fail condition

Usage:
```bash
bash sdk/scripts/run-sdk-internal-closure-gate.sh
# optional:
bash sdk/scripts/run-sdk-internal-closure-gate.sh \
  --pending-env sdk/docs/evidence/success_criteria_pending_input_template_2026-04-05.env \
  --out /tmp/sdk_internal_closure_gate_report_$(date +%Y-%m-%d_%H%M).md

# optional (disable semantic checks in pending strict validator):
bash sdk/scripts/run-sdk-internal-closure-gate.sh --skip-pending-semantic
```

Exit code:
- `0`: internal gate pass (SDK internal tasks closed)
- `2`: internal gate fail

#### `refresh-sdk-closure-latest.sh` - SDK闭环最新总览刷新
Refreshes a stable `LATEST` overview file and auto-generates:
- latest combined status report
- latest gate report
- latest internal combined status report
- latest internal gate report
- `SDK_Closure_LATEST.md` summary with current counts, missing-field counts, and `closure_focus`
- `SDK_Closure_Action_Items_LATEST.md`
- `SDK_Closure_Responsibility_Map_LATEST.md`
- `SDK_Closure_Owner_Action_Pack_LATEST.md`
- `SDK_Closure_Owner_Progress_LATEST.md`
- `SDK_Closure_Owner_Env_Fragments_LATEST.md`
- `External_Closure_Blockers_LATEST.md`
- `External_Closure_Field_Checklist_LATEST.md`
- timestamped `Remaining_Tasks_Snapshot_YYYY-MM-DD_HHMM.md`
- `Remaining_Tasks_Snapshot_LATEST.md` (if remaining snapshot files exist)

Usage:
```bash
bash sdk/scripts/refresh-sdk-closure-latest.sh
```

Output:
- `sdk/docs/evidence/SDK_Closure_LATEST.md`
- `sdk/docs/evidence/SDK_Closure_Combined_Status_LATEST.md`
- `sdk/docs/evidence/SDK_Closure_Gate_Report_LATEST.md`
- `sdk/docs/evidence/SDK_Internal_Closure_Combined_Status_LATEST.md`
- `sdk/docs/evidence/SDK_Internal_Closure_Gate_Report_LATEST.md`
- `sdk/docs/evidence/SDK_Closure_Action_Items_LATEST.md`
- `sdk/docs/evidence/SDK_Closure_Responsibility_Map_LATEST.md`
- `sdk/docs/evidence/SDK_Closure_Owner_Action_Pack_LATEST.md`
- `sdk/docs/evidence/SDK_Closure_Owner_Progress_LATEST.md`
- `sdk/docs/evidence/SDK_Closure_Owner_Env_Fragments_LATEST.md`
- `sdk/docs/evidence/External_Closure_Blockers_LATEST.md`
- `sdk/docs/evidence/External_Closure_Field_Checklist_LATEST.md`
- `sdk/docs/evidence/Remaining_Tasks_Snapshot_YYYY-MM-DD_HHMM.md`
- `sdk/docs/evidence/Remaining_Tasks_Snapshot_LATEST.md`
- Timestamped combined/gate reports under `docs/evidence/`, including internal gate reports.

#### `generate-sdk-closure-responsibility-map.sh` - SDK闭环责任映射
Generates one responsibility map from the latest missing fields:
- reads `SDK_Closure_LATEST.md` + `SDK_Closure_Action_Items_LATEST.md`
- maps each missing field to owner role and required evidence
- outputs stable responsibility doc for cross-team execution
- includes `overall_internal_gate` / `closure_focus` / external blockers shortcut

Usage:
```bash
bash sdk/scripts/generate-sdk-closure-responsibility-map.sh
# optional:
bash sdk/scripts/generate-sdk-closure-responsibility-map.sh \
  --latest sdk/docs/evidence/SDK_Closure_LATEST.md \
  --action-items sdk/docs/evidence/SDK_Closure_Action_Items_LATEST.md \
  --out sdk/docs/evidence/SDK_Closure_Responsibility_Map_LATEST.md
```

Output:
- `sdk/docs/evidence/SDK_Closure_Responsibility_Map_LATEST.md`

#### `generate-sdk-closure-owner-action-pack.sh` - SDK闭环责任执行包
Generates an owner-grouped execution pack from latest missing fields:
- groups missing fields by owner role
- provides direct command entry for each owner group
- serves as handoff-ready execution doc
- includes external blockers shortcut and dynamic final verification commands

Usage:
```bash
bash sdk/scripts/generate-sdk-closure-owner-action-pack.sh
# optional:
bash sdk/scripts/generate-sdk-closure-owner-action-pack.sh \
  --latest sdk/docs/evidence/SDK_Closure_LATEST.md \
  --action-items sdk/docs/evidence/SDK_Closure_Action_Items_LATEST.md \
  --out sdk/docs/evidence/SDK_Closure_Owner_Action_Pack_LATEST.md
```

Output:
- `sdk/docs/evidence/SDK_Closure_Owner_Action_Pack_LATEST.md`

#### `generate-sdk-closure-owner-progress.sh` - SDK闭环责任进度看板
Generates owner progress dashboard from current env templates and validators:
- groups unresolved fields by owner
- marks each field as resolved/unresolved with reason category
- includes current env value snapshot for follow-up
- includes `overall_internal_gate` / `closure_focus` and external blockers shortcut

Usage:
```bash
bash sdk/scripts/generate-sdk-closure-owner-progress.sh
# optional:
bash sdk/scripts/generate-sdk-closure-owner-progress.sh \
  --latest sdk/docs/evidence/SDK_Closure_LATEST.md \
  --action-items sdk/docs/evidence/SDK_Closure_Action_Items_LATEST.md \
  --external-env sdk/docs/evidence/external_closure_input_template_2026-04-05.env \
  --pending-env sdk/docs/evidence/success_criteria_pending_input_template_2026-04-05.env \
  --out sdk/docs/evidence/SDK_Closure_Owner_Progress_LATEST.md
```

Output:
- `sdk/docs/evidence/SDK_Closure_Owner_Progress_LATEST.md`

#### `generate-external-closure-blockers.sh` - External阻塞单页看板
Generates a focused external-closure blockers page:
- unresolved external fields only
- reason summary (`missing_or_placeholder` / `invalid_content` / ...)
- owner grouping and current value snapshot
- one-command hints per owner role

Usage:
```bash
bash sdk/scripts/generate-external-closure-blockers.sh
# optional:
bash sdk/scripts/generate-external-closure-blockers.sh \
  --latest sdk/docs/evidence/SDK_Closure_LATEST.md \
  --external-env sdk/docs/evidence/external_closure_input_template_2026-04-05.env \
  --out sdk/docs/evidence/External_Closure_Blockers_LATEST.md
```

Output:
- `sdk/docs/evidence/External_Closure_Blockers_LATEST.md`

#### `generate-external-closure-field-checklist.sh` - External字段校验清单（LATEST）
Generates a fixed latest checklist page for the 10 external closure fields:
- required fields list
- current validator summary
- per-field status with current env value
- links to external blockers dashboard

Usage:
```bash
bash sdk/scripts/generate-external-closure-field-checklist.sh
# optional:
bash sdk/scripts/generate-external-closure-field-checklist.sh \
  --latest sdk/docs/evidence/SDK_Closure_LATEST.md \
  --external-env sdk/docs/evidence/external_closure_input_template_2026-04-05.env \
  --out sdk/docs/evidence/External_Closure_Field_Checklist_LATEST.md
```

Output:
- `sdk/docs/evidence/External_Closure_Field_Checklist_LATEST.md`

#### `sync-external-env-from-evidence.sh` - 从证据日志回填 external env
Syncs external closure env fields from a post-release evidence log:
- parses announcement links, desktop logs, download metrics, feedback metrics
- updates only placeholder env fields by default
- supports `--overwrite` to replace existing values
- supports `--dry-run` preview and optional post-update validation

Usage:
```bash
bash sdk/scripts/sync-external-env-from-evidence.sh \
  --evidence /tmp/sdk_post_release_evidence_2026-04-05.log \
  --env sdk/docs/evidence/external_closure_input_template_2026-04-05.env \
  --dry-run

bash sdk/scripts/sync-external-env-from-evidence.sh \
  --evidence /tmp/sdk_post_release_evidence_2026-04-05.log \
  --env sdk/docs/evidence/external_closure_input_template_2026-04-05.env \
  --overwrite
```

#### `run-sdk-closure-longhaul.sh` - SDK闭环长程执行器
Runs a long-running closure loop for remaining tasks:
- optional auto-sync from latest evidence log in a directory
- refreshes all `LATEST` closure docs every cycle
- re-validates external env and re-runs final gate every cycle
- writes one stable status file + per-cycle history snapshots
- exits when `overall_gate=PASS` (or when max cycles reached)

Usage:
```bash
# one-cycle probe (safe local check)
bash sdk/scripts/run-sdk-closure-longhaul.sh --once --no-sync

# long-running mode (recommended for cross-team closure window)
bash sdk/scripts/run-sdk-closure-longhaul.sh \
  --external-env sdk/docs/evidence/external_closure_input_template_2026-04-05.env \
  --pending-env sdk/docs/evidence/success_criteria_pending_input_template_2026-04-05.env \
  --evidence-dir /tmp \
  --evidence-glob 'sdk_post_release_evidence_*.log' \
  --poll-seconds 300 \
  --sync \
  --sync-overwrite
```

Outputs:
- `sdk/docs/evidence/SDK_Closure_Longhaul_Status_LATEST.md`
- `sdk/docs/evidence/SDK_Closure_Longhaul_Status_<timestamp>_c<cycle>.md`

#### `generate-sdk-closure-owner-env-fragments.sh` - SDK闭环责任人 env 分片
Generates per-owner env fragments from current missing fields:
- one env fragment per owner role
- only includes fields owned by that role
- plus an index markdown for distribution and tracking

Usage:
```bash
bash sdk/scripts/generate-sdk-closure-owner-env-fragments.sh
# optional:
bash sdk/scripts/generate-sdk-closure-owner-env-fragments.sh \
  --action-items sdk/docs/evidence/SDK_Closure_Action_Items_LATEST.md \
  --external-env sdk/docs/evidence/external_closure_input_template_2026-04-05.env \
  --pending-env sdk/docs/evidence/success_criteria_pending_input_template_2026-04-05.env \
  --out-dir sdk/docs/evidence/owner_env_fragments \
  --out-index sdk/docs/evidence/SDK_Closure_Owner_Env_Fragments_LATEST.md
```

Output:
- `sdk/docs/evidence/SDK_Closure_Owner_Env_Fragments_LATEST.md`
- `sdk/docs/evidence/owner_env_fragments/*.env`

#### `apply-sdk-closure-owner-env-fragments.sh` - 回填责任人 env 分片到主模板
Applies owner env fragment updates back into the main external/pending templates:
- merges all `owner_env_fragments/*.env` updates
- updates both templates in-place
- runs post-merge validators (external + pending strict semantic) by default

Usage:
```bash
bash sdk/scripts/apply-sdk-closure-owner-env-fragments.sh
# optional:
bash sdk/scripts/apply-sdk-closure-owner-env-fragments.sh \
  --external-env sdk/docs/evidence/external_closure_input_template_2026-04-05.env \
  --pending-env sdk/docs/evidence/success_criteria_pending_input_template_2026-04-05.env \
  --fragments-dir sdk/docs/evidence/owner_env_fragments

# dry-run:
bash sdk/scripts/apply-sdk-closure-owner-env-fragments.sh --dry-run
```

#### `refresh-remaining-tasks-latest.sh` - Remaining Tasks 最新快照指针刷新
Refreshes a stable latest pointer for remaining-task snapshots:
- auto-detects latest `Remaining_Tasks_Snapshot_*.md` (or use `--source`)
- writes `Remaining_Tasks_Snapshot_LATEST.md`
- surfaces closure counts + success-criteria counts + unresolved-field counts + shortcut links
- includes fixed `*_LATEST` report shortcuts for gate/combined/internal reports

Usage:
```bash
bash sdk/scripts/refresh-remaining-tasks-latest.sh
# optional:
bash sdk/scripts/refresh-remaining-tasks-latest.sh \
  --source sdk/docs/evidence/Remaining_Tasks_Snapshot_2026-04-05_1939.md \
  --latest sdk/docs/evidence/Remaining_Tasks_Snapshot_LATEST.md
```

Output:
- `sdk/docs/evidence/Remaining_Tasks_Snapshot_LATEST.md`

#### `generate-remaining-tasks-snapshot.sh` - Remaining Tasks 时间戳快照生成
Generates a timestamped remaining-task snapshot from stable sources:
- reads `SDK_Closure_LATEST.md` and `SDK_Closure_Action_Items_LATEST.md`
- reads scorecard summary from `Success_Criteria_Scorecard_2026-04-05.md`
- writes a timestamped `Remaining_Tasks_Snapshot_YYYY-MM-DD_HHMM.md`

Usage:
```bash
bash sdk/scripts/generate-remaining-tasks-snapshot.sh
# optional:
bash sdk/scripts/generate-remaining-tasks-snapshot.sh \
  --latest sdk/docs/evidence/SDK_Closure_LATEST.md \
  --action-items sdk/docs/evidence/SDK_Closure_Action_Items_LATEST.md \
  --scorecard sdk/docs/evidence/Success_Criteria_Scorecard_2026-04-05.md \
  --out sdk/docs/evidence/Remaining_Tasks_Snapshot_$(date +%Y-%m-%d_%H%M).md
```

#### `suggest-sdk-closure-evidence.sh` - 本地候选证据自动发现
Discovers real local evidence candidates (no fabrication) and generates:
- candidate external env
- candidate pending-data env
- candidate report with validation outputs
- template vs candidate missing-item comparison

Notes:
- Desktop logs are auto-filled only when log file contains `validation_result: PASS`
- Non-qualifying desktop logs are listed in the candidate report, not auto-applied

Usage:
```bash
bash sdk/scripts/suggest-sdk-closure-evidence.sh
# optional:
bash sdk/scripts/suggest-sdk-closure-evidence.sh \
  --out-dir sdk/docs/evidence

# optional dry-run seeding (non-production):
bash sdk/scripts/suggest-sdk-closure-evidence.sh \
  --include-local-mock-seeds \
  --mock-external-env /tmp/external_closure_input_2026-04-05_mock_url.env \
  --mock-pending-env /tmp/success_criteria_pending_input_mock_2026-04-05.env
```

Output:
- `sdk/docs/evidence/external_closure_input_candidates_YYYY-MM-DD_HHMM.env`
- `sdk/docs/evidence/success_criteria_pending_input_candidates_YYYY-MM-DD_HHMM.env`
- `sdk/docs/evidence/SDK_Closure_Candidate_Evidence_Report_YYYY-MM-DD_HHMM.md`

#### `setup-wasm-toolchain.sh` - WASM C Toolchain Bootstrap
Auto-detects and exports a clang toolchain with `wasm32-unknown-unknown` target support:
- `CC_wasm32_unknown_unknown`
- `CXX_wasm32_unknown_unknown` (if available)
- `TARGET_CC` / `TARGET_CXX`
- Probes both unversioned `clang` and versioned binaries like `clang-18` / `clang-17` in CI images.

#### `install-llvm-if-missing.sh` - Linux LLVM Bootstrap
Installs `clang` + `lld` on Linux only when missing:
- Checks both `clang` and `ld.lld`
- Uses `apt-get install --no-install-recommends`
- Safe to run repeatedly in CI because it skips installation when LLVM is already available.

#### `check-wasm-strict.sh` - Strict WASM Warning Gate
Runs strict wasm checks with `RUSTFLAGS='-D warnings'`:
- `mp-sdk-core` (`js,indexeddb,sqlite` feature set)
- `mp-sdk-wasm` tests compile (`--no-run`)
- Auto-installs Rust target `wasm32-unknown-unknown` when missing.
- Prints phase timing (`target setup`, `core check`, `wasm test`, total).
- Optionally exports timing values to `WASM_STRICT_TIMING_FILE` for wrapper scripts.
- Export fields:
  - `TARGET_STATUS`, `TARGET_SETUP_DURATION`
  - `CORE_CHECK_STATUS`, `CORE_CHECK_DURATION`
  - `WASM_TEST_STATUS`, `WASM_TEST_DURATION`
- `STRICT_TOTAL_DURATION`, `STRICT_EXIT_CODE`

#### `verify-feature-matrix.sh` - Feature Matrix Validation

Runs the SDK's native, mobile and Web feature matrix. The Web host release has explicit build rows with and without IM. The script verifies that non-IM release graphs exclude `mp-im-protocol`, native defaults exclude console management features, and prohibited configurations fail with the expected diagnostic.

Use `MATRIX_ONLY=bindings-wasm/host- bash sdk/scripts/verify-feature-matrix.sh` to run the Web host rows. The script reports skipped rows when a target or platform toolchain is missing. [Supported feature combinations](../../docs/detailed-design/migration/sdk-fork-plan.md#5-编译矩阵)

#### `run-wasm-preflight.sh` - Unified WASM Preflight Gate
Runs the full wasm CI preflight sequence through one entry:
- Installs LLVM (`clang` + `lld`) on Linux only when missing.
- Runs strict wasm warning checks via `check-wasm-strict.sh`.
- Provides a single reusable command for CI and local validation.
- Prints elapsed timing for LLVM bootstrap, strict gate, and total preflight.
- Includes detailed strict timing breakdown (target setup, core check, wasm test compile).
- When `GITHUB_STEP_SUMMARY` is set, appends a markdown summary for CI visibility.
- Supports optional threshold checks (warn by default, fail when enforced):
  - `WASM_PREFLIGHT_MAX_TOTAL_SEC`
  - `WASM_PREFLIGHT_MAX_LLVM_SEC`
  - `WASM_PREFLIGHT_MAX_STRICT_SEC`
  - `WASM_PREFLIGHT_MAX_TARGET_SETUP_SEC`
  - `WASM_PREFLIGHT_MAX_CORE_CHECK_SEC`
  - `WASM_PREFLIGHT_MAX_WASM_TEST_SEC`
  - `WASM_PREFLIGHT_ENFORCE_THRESHOLDS=1` to fail when threshold is exceeded.
- Optionally exports aggregate metrics to `WASM_PREFLIGHT_TIMING_FILE`.
- Optionally appends per-run CSV history samples to `WASM_PREFLIGHT_HISTORY_FILE`.
- In CI, recommend storing `WASM_PREFLIGHT_HISTORY_FILE` under workspace (for example `.ci-metrics/*.csv`) and uploading it as workflow artifacts.

#### `recommend-wasm-thresholds.sh` - Threshold Baseline Suggestion
Generates threshold recommendations from successful preflight timing samples:
- Accepts one or more files/directories:
  - key=value files exported by `WASM_PREFLIGHT_TIMING_FILE`
  - CSV history file exported by `WASM_PREFLIGHT_HISTORY_FILE`
  - Directories (recursively scans `*.csv` history files)
- Computes p95 + buffer recommendations for:
  - total/llvm/strict/target/core/wasm-test durations
- Outputs ready-to-use env lines (`WASM_PREFLIGHT_MAX_*`) for CI configuration.

**Usage:**
```bash
# Use history file from preflight runs
WASM_PREFLIGHT_HISTORY_FILE=/tmp/wasm-preflight-history.csv \
  ./scripts/recommend-wasm-thresholds.sh

# Or pass explicit sample files
./scripts/recommend-wasm-thresholds.sh /tmp/preflight-run-1.env /tmp/preflight-run-2.env

# Use downloaded CI history artifacts directly
./scripts/recommend-wasm-thresholds.sh .ci-metrics/*.csv

# Or pass an artifact root directory directly
./scripts/recommend-wasm-thresholds.sh .ci-metrics
```

#### `wasm-preflight-thresholds.env` - Shared Threshold Profile
Centralized threshold baseline consumed by CI workflows before running preflight:
- Contains `WASM_PREFLIGHT_MAX_*` defaults.
- Keeps `WASM_PREFLIGHT_ENFORCE_THRESHOLDS=0` by default (warn mode).
- Stage keys control per-workflow enforcement:
  - `WASM_PREFLIGHT_ENFORCE_IN_NIGHTLY`
  - `WASM_PREFLIGHT_ENFORCE_IN_RELEASE`
  - `WASM_PREFLIGHT_ENFORCE_IN_CI`
  - `WASM_PREFLIGHT_ENFORCE_IN_DEPENDENCY_UPDATE`

**Usage:**
```bash
set -a
source ./scripts/wasm-preflight-thresholds.env
set +a
./scripts/run-wasm-preflight.sh
```

#### `calibrate-wasm-thresholds.sh` - Threshold Calibration Writer
Calibrates and writes `wasm-preflight-thresholds.env` from collected samples:
- Uses `recommend-wasm-thresholds.sh` as calculator backend.
- Requires minimum successful sample size by default (`20`).
- Prevents accidental early overwrite when samples are insufficient.
- Supports provisional override with `--allow-small-sample`.
- Accepts files or directories (directories are scanned recursively for `*.csv`).
- If no inputs are passed:
  - Uses `WASM_PREFLIGHT_HISTORY_FILE` when set (file or directory).
  - Otherwise recursively scans `.ci-metrics` (or `WASM_PREFLIGHT_METRICS_DIR`).

**Usage:**
```bash
# Preferred: enough CI samples in artifact directory
./scripts/calibrate-wasm-thresholds.sh --min-samples 20 .ci-metrics

# Provisional calibration (small sample override)
./scripts/calibrate-wasm-thresholds.sh --allow-small-sample .ci-metrics

# Write to a temporary file for preview
./scripts/calibrate-wasm-thresholds.sh --allow-small-sample --output /tmp/wasm-thresholds.env .ci-metrics

# Auto-discovery from custom metrics root (no positional inputs)
WASM_PREFLIGHT_METRICS_DIR=.ci-metrics/artifacts \
  ./scripts/calibrate-wasm-thresholds.sh --min-samples 20
```

#### `calibrate-wasm-thresholds-from-artifacts.sh` - One-Shot Artifact Calibrator
Prepares mixed artifact sources and runs recommendation + calibration in one step:
- Accepts directories, csv files, and archive bundles (`.zip`, `.tar`, `.tar.gz`, `.tgz`).
- Automatically extracts archive bundles and forwards normalized sources to:
  - `recommend-wasm-thresholds.sh`
  - `calibrate-wasm-thresholds.sh`
- Supports default artifact root auto-discovery:
  - `WASM_PREFLIGHT_ARTIFACT_DIR` when set
  - otherwise `sdk/.ci-metrics`
- Supports recommendation-only mode for dry-run review.

**Usage:**
```bash
# One-shot formal calibration from downloaded artifacts
./scripts/calibrate-wasm-thresholds-from-artifacts.sh --min-samples 20 .ci-metrics

# Mixed sources: artifact zip + extracted directory
./scripts/calibrate-wasm-thresholds-from-artifacts.sh \
  wasm-preflight-metrics-ci.zip .ci-metrics/nightly

# Recommend only (do not write threshold env)
./scripts/calibrate-wasm-thresholds-from-artifacts.sh --recommend-only .ci-metrics

# Auto-discover root directory (no positional inputs)
WASM_PREFLIGHT_ARTIFACT_DIR=.ci-metrics/downloaded \
  ./scripts/calibrate-wasm-thresholds-from-artifacts.sh --min-samples 20
```

#### `evaluate-wasm-threshold-rollout.sh` - Rollout Readiness Evaluator
Evaluates historical samples against current threshold baseline and outputs
rollout suggestions for enforcement expansion:
- Accepts CSV/timing files, directories, and artifact archives (`.zip/.tar/.tar.gz/.tgz`).
- Loads thresholds from `wasm-preflight-thresholds.env` by default.
- Reports per-metric violation counts and overall violation rate.
- Produces stage suggestions (nightly-only vs release canary vs wider rollout).
- Supports `--report-file` to export machine-readable key=value metrics.

**Usage:**
```bash
# Evaluate downloaded artifact samples against current thresholds
./scripts/evaluate-wasm-threshold-rollout.sh .ci-metrics

# Explicit threshold file and sample floor
./scripts/evaluate-wasm-threshold-rollout.sh \
  --threshold-file ./scripts/wasm-preflight-thresholds.env \
  --min-samples 20 \
  .ci-metrics

# Auto-discovery mode (uses WASM_PREFLIGHT_HISTORY_FILE or .ci-metrics)
./scripts/evaluate-wasm-threshold-rollout.sh

# Export machine-readable report
./scripts/evaluate-wasm-threshold-rollout.sh \
  --report-file /tmp/wasm-rollout-report.env \
  .ci-metrics
```

#### `promote-wasm-thresholds.sh` - Guarded Threshold Promotion
Runs calibration and rollout evaluation as one guarded promotion step:
- Uses `calibrate-wasm-thresholds-from-artifacts.sh` to generate candidate thresholds.
- Uses `evaluate-wasm-threshold-rollout.sh` to compute ANY violation rate.
- Promotes (writes output) only if rate <= `--max-any-rate` (default `2.00%`).
- Supports `--dry-run` and explicit override `--allow-high-violation`.
- Supports split source sets via `--calib-source` and `--eval-source` for more realistic gating.
- Supports `--auto-split-windows` to invoke `split-wasm-artifact-windows.sh` internally.
- Auto-split mode consumes generated `*-sources.txt` file lists to avoid symlink scan gaps.
- Uses evaluator `--report-file` output for robust machine parsing in promotion gate.

**Usage:**
```bash
# Guarded promotion from downloaded artifact samples
./scripts/promote-wasm-thresholds.sh --min-samples 20 --max-any-rate 2.00 .ci-metrics/downloaded

# Use separate calibration/evaluation sample windows
./scripts/promote-wasm-thresholds.sh \
  --min-samples 20 \
  --max-any-rate 2.00 \
  --calib-source .ci-metrics/baseline \
  --eval-source .ci-metrics/recent

# One-command auto split + guarded promotion
./scripts/promote-wasm-thresholds.sh \
  --auto-split-windows \
  --split-input-dir .ci-metrics/downloaded \
  --split-output-root .ci-metrics/windows \
  --split-recent-count 20 \
  --split-baseline-count 20 \
  --min-samples 20 \
  --max-any-rate 2.00

# Preview only (no write)
./scripts/promote-wasm-thresholds.sh --dry-run --min-samples 20 .ci-metrics/downloaded

# Manual override when intentionally accepting higher violation rate
./scripts/promote-wasm-thresholds.sh --allow-high-violation --min-samples 20 .ci-metrics/downloaded
```

#### `promote-wasm-thresholds-from-github.sh` - One-Command Download + Promote
Orchestrates the full real-sample promotion pipeline:
- Downloads artifacts from GitHub (`download-wasm-preflight-artifacts.sh`) unless `--skip-download`.
- Runs guarded promotion with auto split windows (`promote-wasm-thresholds.sh --auto-split-windows`).
- Generates final recent-window rollout report (`evaluate-wasm-threshold-rollout.sh --report-file`).

**Usage:**
```bash
# End-to-end pipeline from GitHub artifacts
./scripts/promote-wasm-thresholds-from-github.sh \
  --repo OWNER/REPO \
  --token "$GITHUB_TOKEN" \
  --since 2026-03-01 \
  --recent-count 20 \
  --baseline-count 20 \
  --min-samples 20 \
  --max-any-rate 2.00

# Use existing local artifacts (skip download)
./scripts/promote-wasm-thresholds-from-github.sh \
  --skip-download \
  --download-dir .ci-metrics/downloaded \
  --windows-dir .ci-metrics/windows \
  --recent-count 20 \
  --baseline-count 20 \
  --min-samples 20 \
  --max-any-rate 2.00
```

#### GitHub Workflow: `wasm-threshold-promotion.yml`
Manual workflow for CI-side threshold promotion (`Actions -> WASM Threshold Promotion -> Run workflow`):
- Invokes `promote-wasm-thresholds-from-github.sh` in GitHub Actions.
- Supports workflow inputs for download filters, split windows, and gate thresholds.
- Uploads promotion logs, split metadata, report env, and threshold file as artifacts.

#### `rollout-wasm-threshold-enforcement.sh` - Enforcement Stage Rollout Applier
Applies staged enforcement toggles to `wasm-preflight-thresholds.env` from rollout report:
- Reads `SUCCESS_SAMPLES` / `ANY_THRESHOLD_VIOLATION_RATE` / `ROLLOUT_SUGGESTION_KEY`.
- Auto-maps suggestion to stage when `--target-stage` is omitted:
  - `nightly` / `release` / `ci`
- Updates workflow stage keys:
  - `WASM_PREFLIGHT_ENFORCE_IN_NIGHTLY`
  - `WASM_PREFLIGHT_ENFORCE_IN_RELEASE`
  - `WASM_PREFLIGHT_ENFORCE_IN_CI`
  - `WASM_PREFLIGHT_ENFORCE_IN_DEPENDENCY_UPDATE`
- Refuses risky expansion by default; supports `--allow-risky` override.

**Usage:**
```bash
# Apply stage automatically from evaluation report
./scripts/rollout-wasm-threshold-enforcement.sh \
  --report-file .ci-metrics/windows/recent-rollout-report.env

# Force a specific stage (fails by default if report does not support it)
./scripts/rollout-wasm-threshold-enforcement.sh \
  --report-file .ci-metrics/windows/recent-rollout-report.env \
  --target-stage release

# Emergency rollback to warn-only mode
./scripts/rollout-wasm-threshold-enforcement.sh --target-stage warn-only --allow-risky
```

#### `test-wasm-threshold-promotion-pipeline.sh` - Local Regression Smoke Tests
Runs synthetic end-to-end regression checks for the threshold promotion chain:
- split windows
- promote auto-split success/reject
- promote-from-github (`--skip-download`) success/reject
- evaluate from symlinked recent window directory
- staged enforcement rollout applier success/reject

**Usage:**
```bash
./scripts/test-wasm-threshold-promotion-pipeline.sh
```

#### `download-wasm-preflight-artifacts.sh` - Artifact Downloader (No gh Required)
Downloads GitHub Actions `wasm-preflight-metrics-*` artifacts with `curl`:
- Works without `gh` CLI.
- Uses GitHub REST API (`actions/artifacts`) with token auth.
- Supports prefix/date filters and pagination limits.
- Writes downloaded zip files plus an index file for traceability.

**Usage:**
```bash
# Download recent wasm preflight artifacts
./scripts/download-wasm-preflight-artifacts.sh \
  --repo OWNER/REPO \
  --token "$GITHUB_TOKEN" \
  --output-dir .ci-metrics/downloaded

# Dry-run listing only
./scripts/download-wasm-preflight-artifacts.sh \
  --repo OWNER/REPO \
  --token "$GITHUB_TOKEN" \
  --dry-run

# Pull artifacts since a date and cap amount
./scripts/download-wasm-preflight-artifacts.sh \
  --repo OWNER/REPO \
  --token "$GITHUB_TOKEN" \
  --since 2026-03-01 \
  --max-artifacts 30
```

#### `split-wasm-artifact-windows.sh` - Baseline/Recent Window Splitter
Splits downloaded artifacts into disjoint windows for calibrated promotion:
- Prefers `artifact-index.tsv` timestamps (fallback to file mtime scan).
- Sorts newest -> oldest and splits into two non-overlapping sets:
  - `recent`: evaluation window (`--eval-source`)
  - `baseline`: calibration window (`--calib-source`)
- Supports symlink mode (default) or copy mode (`--copy`).
- Emits `window-selection.tsv` plus source list files for auditing.

**Usage:**
```bash
# Split newest 20 as recent, next 20 as baseline
./scripts/split-wasm-artifact-windows.sh \
  --input-dir .ci-metrics/downloaded \
  --recent-count 20 \
  --baseline-count 20 \
  --output-root .ci-metrics/windows

# Allow smaller windows when artifact count is limited
./scripts/split-wasm-artifact-windows.sh \
  --allow-small-window \
  --recent-count 10 \
  --baseline-count 10

# Export helper env file
./scripts/split-wasm-artifact-windows.sh \
  --export-env .ci-metrics/windows/window.env
```

**Recommended flow:**
```bash
# 1) Download artifacts
./scripts/download-wasm-preflight-artifacts.sh --repo OWNER/REPO --token "$GITHUB_TOKEN" --output-dir .ci-metrics/downloaded

# 2) Split artifact windows (older baseline + newest recent)
./scripts/split-wasm-artifact-windows.sh \
  --input-dir .ci-metrics/downloaded \
  --recent-count 20 \
  --baseline-count 20 \
  --output-root .ci-metrics/windows

# 3) Guarded promotion with split windows
./scripts/promote-wasm-thresholds.sh \
  --min-samples 20 \
  --max-any-rate 2.00 \
  --calib-source .ci-metrics/windows/baseline \
  --eval-source .ci-metrics/windows/recent

# 4) Optional extra evaluation report on recent window
./scripts/evaluate-wasm-threshold-rollout.sh \
  --report-file .ci-metrics/windows/recent-rollout-report.env \
  .ci-metrics/windows/recent

# Alternative: step 2+3 in one command
./scripts/promote-wasm-thresholds.sh \
  --auto-split-windows \
  --split-input-dir .ci-metrics/downloaded \
  --split-output-root .ci-metrics/windows \
  --split-recent-count 20 \
  --split-baseline-count 20 \
  --min-samples 20 \
  --max-any-rate 2.00

# Alternative: step 1+2+3+4 in one command
./scripts/promote-wasm-thresholds-from-github.sh \
  --repo OWNER/REPO \
  --token "$GITHUB_TOKEN" \
  --since 2026-03-01 \
  --recent-count 20 \
  --baseline-count 20 \
  --min-samples 20 \
  --max-any-rate 2.00

# 5) Apply stage rollout toggles from report (nightly/release/ci)
./scripts/rollout-wasm-threshold-enforcement.sh \
  --report-file .ci-metrics/windows/recent-rollout-report.env
```

#### `clean.sh` - Build Cleanup
Comprehensive cleanup of all build artifacts.

## Build Configuration

### Environment Variables

```bash
# Build parallelism
export CARGO_BUILD_JOBS=8

# Android NDK
export ANDROID_NDK_HOME=/path/to/android-ndk

# iOS deployment targets
export IPHONEOS_DEPLOYMENT_TARGET=12.0
export WATCHOS_DEPLOYMENT_TARGET=5.0
export TVOS_DEPLOYMENT_TARGET=12.0

# WASM C compiler for sqlite-wasm-rs and other C deps
source ./scripts/setup-wasm-toolchain.sh
setup_wasm_toolchain

# Additional Rust flags
export RUSTFLAGS="-C target-cpu=native"
```

### Production Optimizations

When using `--production` flag, the following optimizations are enabled:

- **LTO (Link Time Optimization)**: `true`
- **Optimization Level**: `3` (speed) or `z` (size for WASM)
- **Codegen Units**: `1` (better optimization)
- **Panic Strategy**: `abort` (smaller binaries)
- **Strip Symbols**: `symbols` (reduced size)

## CI/CD Integration

### GitHub Actions Example

```yaml
name: Build Multi-Platform SDK

on: [push, pull_request]

jobs:
  build:
    runs-on: ${{ matrix.os }}
    strategy:
      matrix:
        os: [ubuntu-latest, macos-latest, windows-latest]
    
    steps:
    - uses: actions/checkout@v3
    
    - name: Setup Rust
      uses: actions-rs/toolchain@v1
      with:
        toolchain: stable
        override: true
    
    - name: Build SDK
      run: |
        cd sdk
        source ./scripts/setup-wasm-toolchain.sh
        setup_wasm_toolchain
        ./scripts/build-all.sh --production --parallel --validate
    
    - name: Upload Artifacts
      uses: actions/upload-artifact@v3
      with:
        name: sdk-${{ matrix.os }}
        path: |
          sdk/platforms/
          sdk/bindings-*/pkg*/
```

### Performance Optimization

For fastest CI/CD builds:

1. **Use Parallel Builds**: `--parallel` flag
2. **Enable Caching**: Cache `target/` and tool installations
3. **Optimize Resources**: Allocate sufficient CPU cores
4. **Use Production Mode**: `--production` for release builds

## Troubleshooting

### Common Issues

#### Android Build Fails
```bash
# Install Android NDK
./scripts/setup-android-dev.sh

# Or set NDK path manually
export ANDROID_NDK_HOME=/path/to/ndk
```

#### iOS Build Fails (macOS only)
```bash
# Install Xcode command line tools
xcode-select --install

# Add iOS targets
rustup target add aarch64-apple-ios x86_64-apple-ios
```

#### WASM Build Fails
```bash
# Install wasm-pack
curl https://rustwasm.github.io/wasm-pack/installer/init.sh -sSf | sh

# Add WASM target
rustup target add wasm32-unknown-unknown

# Linux only: install LLVM if clang/lld is missing
./scripts/install-llvm-if-missing.sh

# Configure clang with wasm target support
source ./scripts/setup-wasm-toolchain.sh
setup_wasm_toolchain

# Or run full preflight in one command (CI parity)
./scripts/run-wasm-preflight.sh
```

#### Dart Build Fails
```bash
# Install Dart SDK
# See: https://dart.dev/get-dart

# Install ffigen
dart pub global activate ffigen
```

### Build Validation

Always validate builds after completion:

```bash
./scripts/validate-build.sh
./scripts/check-wasm-strict.sh
./scripts/run-wasm-preflight.sh
```

This checks:
- ✅ All required artifacts exist
- ✅ File sizes are reasonable
- ✅ Basic functionality works
- ✅ Platform-specific requirements met

### Performance Monitoring

Monitor build performance:

```bash
# Show detailed timing
./scripts/build-all.sh --parallel --show-progress

# Keep build logs for analysis
./scripts/build-parallel.sh --keep-logs --show-all-logs
```

## Build Reports

The build system generates comprehensive reports:

- **BUILD_REPORT.md** - Overall build status and artifacts
- **PARALLEL_BUILD_REPORT.md** - Parallel build performance analysis
- **VALIDATION_REPORT.md** - Artifact validation results
- **PRODUCTION_BUILD_REPORT.md** - Production optimization details

## Best Practices

### Development Workflow
1. Use `./scripts/build-all.sh --android` for rapid Android iteration
2. Use `./scripts/build-all.sh --parallel` for full platform testing
3. Use `./scripts/validate-build.sh` before committing

### Production Releases
1. Always use `--production` flag for releases
2. Enable `--parallel` for faster CI/CD
3. Run `--validate` to ensure quality
4. Keep build logs for debugging

### Performance Tips
1. Use parallel builds on multi-core systems
2. Enable build caching in CI/CD
3. Monitor resource usage during builds
4. Consider incremental builds for development

## Support

For build system issues:

1. Check the validation report: `./scripts/validate-build.sh`
2. Review build logs in temporary directories
3. Ensure all prerequisites are installed
4. Check platform-specific requirements

The build system is designed to be robust and provide clear error messages to help diagnose issues quickly.
