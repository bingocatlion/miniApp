// NAPI module libmp_sdk_napi.so (bindings.md §6, f7 tasks 4.4-4.6).
//
// ArkTS surface (types in ets/libmp_sdk_napi.d.ts):
//   create(configJson: string, portHandler?: PortHandler): NativeSdk
//   NativeSdk.bridgeInvoke(module, event, dataJson, platformAppId?) : Promise<string>
//   NativeSdk.prepareLaunch(appId) : Promise<string>
//   NativeSdk.shutdown() : Promise<string>
//   NativeSdk.bridgeSubscribe(module, ticket, cb: (json: string) => void) : number (0 = refused)
//   NativeSdk.unsubscribe(subId) / verifyLaunchTicket(ticket, appId) / ticketOf(appId)
//   NativeSdk.readinessJson() / free()
//
// Threading: one threadsafe function per environment wakes the ArkTS thread, which drains the
// dispatcher queue (results, events, Port calls). napi values are touched on the ArkTS thread only.
// Async methods return a Promise immediately; rejections carry {code, failJson}.
#include <memory>
#include <optional>
#include <string>
#include <thread>
#include <utility>

#include "core/mp_napi_core.h"
#include "core/mp_napi_log.h"
#include "napi/native_api.h"

namespace {

using mp_napi::Dispatcher;
using mp_napi::SdkSession;

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

bool GetString(napi_env env, napi_value v, std::string* out) {
  napi_valuetype t;
  if (napi_typeof(env, v, &t) != napi_ok || t != napi_string) return false;
  size_t len = 0;
  if (napi_get_value_string_utf8(env, v, nullptr, 0, &len) != napi_ok) return false;
  out->assign(len, '\0');
  size_t written = 0;
  if (napi_get_value_string_utf8(env, v, out->data(), len + 1, &written) != napi_ok) return false;
  out->resize(written);
  return true;
}

/// Reads a string that can cross the NUL-terminated C ABI without losing bytes.
bool GetHostString(napi_env env, napi_value v, std::string* out) {
  return GetString(env, v, out) && out->find('\0') == std::string::npos;
}

/// undefined / null -> nullopt; string -> value; anything else -> false.
bool GetOptString(napi_env env, napi_value v, std::optional<std::string>* out) {
  napi_valuetype t;
  if (napi_typeof(env, v, &t) != napi_ok) return false;
  if (t == napi_undefined || t == napi_null) {
    out->reset();
    return true;
  }
  std::string s;
  if (!GetString(env, v, &s)) return false;
  *out = std::move(s);
  return true;
}

napi_value MakeString(napi_env env, const std::string& s) {
  napi_value v = nullptr;
  napi_create_string_utf8(env, s.c_str(), s.size(), &v);
  return v;
}

napi_value Undefined(napi_env env) {
  napi_value v = nullptr;
  napi_get_undefined(env, &v);
  return v;
}

/// Error object carrying numeric `code` and the SDK `failJson`.
napi_value MakeSdkError(napi_env env, int32_t code, const std::string& fail_json) {
  napi_value msg = MakeString(env, "mp_sdk call failed: " + std::to_string(code));
  napi_value err = nullptr;
  napi_create_error(env, nullptr, msg, &err);
  napi_value code_v = nullptr;
  napi_create_int32(env, code, &code_v);
  napi_set_named_property(env, err, "code", code_v);
  napi_set_named_property(env, err, "failJson", MakeString(env, fail_json));
  return err;
}

napi_value ThrowInvalid(napi_env env, const char* what) {
  napi_throw_type_error(env, "1001", what);
  return nullptr;
}

/// Raises a structured synchronous host error with the same shape as Promise rejections.
napi_value ThrowHostError(napi_env env, int32_t code, const std::string& body) {
  napi_throw(env, MakeSdkError(env, code, body));
  return nullptr;
}

/// Converts a fulfilled host Port to the original C response shape.
mp_napi::PortReply PortValue(napi_env env, napi_value value) {
  std::optional<std::string> response;
  if (!GetOptString(env, value, &response)) return {mp_napi::kInvalidParams, std::nullopt};
  return {mp_napi::kOk, std::move(response)};
}

/// Preserves a numeric code from a synchronous throw or a rejected Promise.
int32_t PortErrorCode(napi_env env, napi_value error) {
  napi_value code = nullptr;
  int32_t value = 0;
  if (error != nullptr && napi_get_named_property(env, error, "code", &code) == napi_ok &&
      napi_get_value_int32(env, code, &value) == napi_ok && value != 0) {
    return value;
  }
  napi_value ignored = nullptr;
  napi_get_and_clear_last_exception(env, &ignored);
  return mp_napi::kGeneral;
}

struct PortContinuation {
  mp_napi::PortCompletion complete;
  bool rejected;
};

/// Runs on the JS thread when the host's Port Promise settles.
napi_value CompletePortPromise(napi_env env, napi_callback_info info) {
  void* data = nullptr;
  size_t argc = 1;
  napi_value value = Undefined(env);
  if (napi_get_cb_info(env, info, &argc, &value, nullptr, &data) != napi_ok || data == nullptr) {
    return Undefined(env);
  }
  auto* continuation = static_cast<PortContinuation*>(data);
  if (argc == 0) value = Undefined(env);
  if (continuation->rejected) {
    continuation->complete({PortErrorCode(env, value), std::nullopt});
  } else {
    continuation->complete(PortValue(env, value));
  }
  return Undefined(env);
}

/// Releases the continuation even if the host never settles its Promise.
void DeletePortContinuation(napi_env /*env*/, void* data, void* /*hint*/) {
  delete static_cast<PortContinuation*>(data);
}

/// Creates a JS-owned continuation without retaining the dispatcher or expired native requests.
bool MakePortContinuation(napi_env env, const mp_napi::PortCompletion& complete, bool rejected,
                          napi_value* out) {
  auto data = std::make_unique<PortContinuation>(PortContinuation{complete, rejected});
  const char* name = rejected ? "rejectPort" : "resolvePort";
  if (napi_create_function(env, name, NAPI_AUTO_LENGTH, CompletePortPromise, data.get(), out) != napi_ok ||
      napi_add_finalizer(env, *out, data.get(), DeletePortContinuation, nullptr, nullptr) != napi_ok) {
    return false;
  }
  data.release();
  return true;
}

/// Registers settlement handlers without waiting on the ArkTS event loop.
bool AttachPortPromise(napi_env env, napi_value promise, const mp_napi::PortCompletion& complete) {
  napi_value then = nullptr;
  napi_value callbacks[2] = {nullptr, nullptr};
  return napi_get_named_property(env, promise, "then", &then) == napi_ok &&
         MakePortContinuation(env, complete, false, &callbacks[0]) &&
         MakePortContinuation(env, complete, true, &callbacks[1]) &&
         napi_call_function(env, promise, then, 2, callbacks, nullptr) == napi_ok;
}

// ---------------------------------------------------------------------------------------------
// JsHost / Waker over napi
// ---------------------------------------------------------------------------------------------

class NapiHost : public mp_napi::JsHost {
 public:
  explicit NapiHost(napi_env env) : env_(env) {}

  void Settle(void* deferred, int32_t code, const std::string& json) override {
    napi_handle_scope scope = nullptr;
    napi_open_handle_scope(env_, &scope);
    auto d = static_cast<napi_deferred>(deferred);
    if (code == mp_napi::kOk) {
      napi_resolve_deferred(env_, d, MakeString(env_, json));
    } else {
      napi_reject_deferred(env_, d, MakeSdkError(env_, code, json));
    }
    napi_close_handle_scope(env_, scope);
  }

  void Deliver(void* callback_ref, uint64_t /*sub_id*/, const std::string& json) override {
    napi_handle_scope scope = nullptr;
    napi_open_handle_scope(env_, &scope);
    napi_value fn = nullptr;
    if (napi_get_reference_value(env_, static_cast<napi_ref>(callback_ref), &fn) == napi_ok &&
        fn != nullptr) {
      napi_value arg = MakeString(env_, json);
      napi_value result = nullptr;
      if (napi_call_function(env_, Undefined(env_), fn, 1, &arg, &result) != napi_ok) {
        napi_value exc = nullptr;
        napi_get_and_clear_last_exception(env_, &exc);  // a throwing listener must not break the loop
        MP_NAPI_ERROR("event listener threw");
      }
    }
    napi_close_handle_scope(env_, scope);
  }

  void ReleaseCallback(void* ref) override {
    if (ref != nullptr) napi_delete_reference(env_, static_cast<napi_ref>(ref));
  }

  void CallPort(void* handler_ref, const std::string& port, const std::string& req,
                mp_napi::PortCompletion complete) override {
    napi_handle_scope scope = nullptr;
    if (napi_open_handle_scope(env_, &scope) != napi_ok) {
      complete({mp_napi::kGeneral, std::nullopt});
      return;
    }
    napi_value fn = nullptr;
    bool dispatched = false;
    if (napi_get_reference_value(env_, static_cast<napi_ref>(handler_ref), &fn) == napi_ok &&
        fn != nullptr) {
      napi_value args[2] = {MakeString(env_, port), MakeString(env_, req)};
      napi_value result = nullptr;
      if (napi_call_function(env_, Undefined(env_), fn, 2, args, &result) == napi_ok) {
        bool promise = false;
        if (napi_is_promise(env_, result, &promise) == napi_ok) {
          if (promise) {
            dispatched = AttachPortPromise(env_, result, complete);
          } else {
            complete(PortValue(env_, result));
            dispatched = true;
          }
        }
      }
    }
    if (!dispatched) {
      napi_value error = nullptr;
      napi_get_and_clear_last_exception(env_, &error);
      complete({PortErrorCode(env_, error), std::nullopt});
    }
    napi_close_handle_scope(env_, scope);
  }

 private:
  napi_env env_;
};

class TsfnWaker : public mp_napi::Waker {
 public:
  void Set(napi_threadsafe_function tsfn) { tsfn_ = tsfn; }
  bool Wake(bool blocking) override {
    if (tsfn_ == nullptr) return false;
    return napi_call_threadsafe_function(
               tsfn_, nullptr, blocking ? napi_tsfn_blocking : napi_tsfn_nonblocking) == napi_ok;
  }

 private:
  napi_threadsafe_function tsfn_ = nullptr;
};

/// Per-environment state. Intentionally never deleted: SDK threads may still call the C
/// callbacks (which point at the dispatcher) after the environment is torn down; Close() makes
/// those calls no-ops.
struct EnvState {
  explicit EnvState(napi_env env)
      : host(env), dispatcher(&host, &waker, std::this_thread::get_id()) {}
  NapiHost host;
  TsfnWaker waker;
  Dispatcher dispatcher;
  napi_threadsafe_function tsfn = nullptr;
};

void CallJs(napi_env /*env*/, napi_value /*js_cb*/, void* context, void* /*data*/) {
  static_cast<EnvState*>(context)->dispatcher.Drain();
}

void Cleanup(void* arg) {
  auto* state = static_cast<EnvState*>(arg);
  state->waker.Set(nullptr);
  state->dispatcher.Close();
  if (state->tsfn != nullptr) {
    napi_release_threadsafe_function(state->tsfn, napi_tsfn_abort);
    state->tsfn = nullptr;
  }
  MP_NAPI_INFO("environment cleaned up");
}

EnvState* StateOf(napi_env env) {
  void* data = nullptr;
  napi_get_instance_data(env, &data);
  return static_cast<EnvState*>(data);
}

// ---------------------------------------------------------------------------------------------
// NativeSdk methods
// ---------------------------------------------------------------------------------------------

struct CallInfo {
  napi_value self = nullptr;
  napi_value argv[4] = {nullptr, nullptr, nullptr, nullptr};
  size_t argc = 4;
  SdkSession* session = nullptr;
};

bool Unpack(napi_env env, napi_callback_info info, CallInfo* ci) {
  if (napi_get_cb_info(env, info, &ci->argc, ci->argv, &ci->self, nullptr) != napi_ok) return false;
  for (size_t i = ci->argc; i < 4; ++i) ci->argv[i] = Undefined(env);
  void* p = nullptr;
  if (napi_unwrap(env, ci->self, &p) != napi_ok || p == nullptr) return false;
  ci->session = static_cast<SdkSession*>(p);
  return true;
}

napi_value NewPromise(napi_env env, napi_deferred* deferred) {
  napi_value promise = nullptr;
  napi_create_promise(env, deferred, &promise);
  return promise;
}

napi_value BridgeInvoke(napi_env env, napi_callback_info info) {
  CallInfo ci;
  std::string module, event, data;
  std::optional<std::string> platform_app_id;
  if (!Unpack(env, info, &ci) || !GetString(env, ci.argv[0], &module) ||
      !GetString(env, ci.argv[1], &event) || !GetString(env, ci.argv[2], &data) ||
      !GetOptString(env, ci.argv[3], &platform_app_id)) {
    return ThrowInvalid(env, "bridgeInvoke(module, event, dataJson, platformAppId?)");
  }
  napi_deferred deferred = nullptr;
  napi_value promise = NewPromise(env, &deferred);
  ci.session->BridgeInvoke(deferred, module, event, data, platform_app_id);
  return promise;
}

napi_value PrepareLaunch(napi_env env, napi_callback_info info) {
  CallInfo ci;
  std::string app_id;
  if (!Unpack(env, info, &ci) || !GetString(env, ci.argv[0], &app_id)) {
    return ThrowInvalid(env, "prepareLaunch(appId)");
  }
  napi_deferred deferred = nullptr;
  napi_value promise = NewPromise(env, &deferred);
  ci.session->PrepareLaunch(deferred, app_id);
  return promise;
}

/// Submits trusted host account admission as an asynchronous SDK request.
napi_value BindApp(napi_env env, napi_callback_info info) {
  CallInfo ci;
  std::string app_id, options;
  if (!Unpack(env, info, &ci) || !GetHostString(env, ci.argv[0], &app_id) ||
      !GetHostString(env, ci.argv[1], &options)) {
    return ThrowHostError(env, mp_napi::kInvalidParams, R"({"code":1001})");
  }
  napi_deferred deferred = nullptr;
  napi_value promise = NewPromise(env, &deferred);
  ci.session->BindApp(deferred, app_id, options);
  return promise;
}

/// Reads a locally held account-bound session without performing network work.
napi_value AppSessionJson(napi_env env, napi_callback_info info) {
  CallInfo ci;
  std::string id;
  if (!Unpack(env, info, &ci) || !GetHostString(env, ci.argv[0], &id)) {
    return ThrowHostError(env, mp_napi::kInvalidParams, R"({"code":1001})");
  }
  auto [code, json] = ci.session->AppSessionJson(id);
  return code == mp_napi::kOk ? MakeString(env, json) : ThrowHostError(env, code, json);
}

/// Schedules a trusted host operation on the bound application's IM runtime.
napi_value AppImInvoke(napi_env env, napi_callback_info info) {
  CallInfo ci;
  std::string id, request;
  if (!Unpack(env, info, &ci) || !GetHostString(env, ci.argv[0], &id) ||
      !GetHostString(env, ci.argv[1], &request)) {
    return ThrowHostError(env, mp_napi::kInvalidParams, R"({"code":1001})");
  }
  napi_deferred deferred = nullptr;
  napi_value promise = NewPromise(env, &deferred);
  ci.session->AppImInvoke(deferred, id, request);
  return promise;
}

/// Opens the bound app's committed-message stream for the ArkTS host.
napi_value AppImSubscribe(napi_env env, napi_callback_info info) {
  CallInfo ci;
  std::string id;
  napi_valuetype type = napi_undefined;
  if (!Unpack(env, info, &ci) || !GetHostString(env, ci.argv[0], &id) ||
      napi_typeof(env, ci.argv[1], &type) != napi_ok || type != napi_function) {
    return ThrowHostError(env, mp_napi::kInvalidParams, R"({"code":1001})");
  }
  napi_ref ref = nullptr;
  if (napi_create_reference(env, ci.argv[1], 1, &ref) != napi_ok) {
    return ThrowHostError(env, mp_napi::kGeneral, R"({"code":1000})");
  }
  auto [code, sub] = ci.session->AppImSubscribe(id, ref);
  if (code != mp_napi::kOk || sub == 0) {
    napi_delete_reference(env, ref);
    if (code == mp_napi::kOk) code = mp_napi::kGeneral;
    return ThrowHostError(env, code, "{\"code\":" + std::to_string(code) + "}");
  }
  napi_value out = nullptr;
  napi_create_int64(env, static_cast<int64_t>(sub), &out);
  return out;
}

/// Schedules a trusted host operation on the bound application's P2P runtime.
napi_value AppP2pInvoke(napi_env env, napi_callback_info info) {
  CallInfo ci;
  std::string id, request;
  if (!Unpack(env, info, &ci) || !GetHostString(env, ci.argv[0], &id) ||
      !GetHostString(env, ci.argv[1], &request)) {
    return ThrowHostError(env, mp_napi::kInvalidParams, R"({"code":1001})");
  }
  napi_deferred deferred = nullptr;
  napi_value promise = NewPromise(env, &deferred);
  ci.session->AppP2pInvoke(deferred, id, request);
  return promise;
}

/// Opens the bound app's peer directory stream for the ArkTS host.
napi_value AppP2pSubscribe(napi_env env, napi_callback_info info) {
  CallInfo ci;
  std::string id;
  napi_valuetype type = napi_undefined;
  if (!Unpack(env, info, &ci) || !GetHostString(env, ci.argv[0], &id) ||
      napi_typeof(env, ci.argv[1], &type) != napi_ok || type != napi_function) {
    return ThrowHostError(env, mp_napi::kInvalidParams, R"({"code":1001})");
  }
  napi_ref ref = nullptr;
  if (napi_create_reference(env, ci.argv[1], 1, &ref) != napi_ok) {
    return ThrowHostError(env, mp_napi::kGeneral, R"({"code":1000})");
  }
  auto [code, sub] = ci.session->AppP2pSubscribe(id, ref);
  if (code != mp_napi::kOk || sub == 0) {
    napi_delete_reference(env, ref);
    if (code == mp_napi::kOk) code = mp_napi::kGeneral;
    return ThrowHostError(env, code, "{\"code\":" + std::to_string(code) + "}");
  }
  napi_value out = nullptr;
  napi_create_int64(env, static_cast<int64_t>(sub), &out);
  return out;
}

/// Removes all of the indicated application's bindings and applies its data retention policy.
napi_value UnbindApp(napi_env env, napi_callback_info info) {
  CallInfo ci;
  std::string app_id;
  bool keep_data = false;
  if (!Unpack(env, info, &ci) || !GetHostString(env, ci.argv[0], &app_id) ||
      napi_get_value_bool(env, ci.argv[1], &keep_data) != napi_ok) {
    return ThrowHostError(env, mp_napi::kInvalidParams, R"({"code":1001})");
  }
  napi_deferred deferred = nullptr;
  napi_value promise = NewPromise(env, &deferred);
  ci.session->UnbindApp(deferred, app_id, keep_data);
  return promise;
}

/// Retires the current host account's launches and application handles asynchronously.
napi_value OnHostLogout(napi_env env, napi_callback_info info) {
  CallInfo ci;
  if (!Unpack(env, info, &ci)) {
    return ThrowHostError(env, mp_napi::kInvalidParams, R"({"code":1001})");
  }
  napi_deferred deferred = nullptr;
  napi_value promise = NewPromise(env, &deferred);
  ci.session->OnHostLogout(deferred);
  return promise;
}

/// Dispatches the trusted host's native account JSON without routing it through MPAuth.
napi_value NativeAccountInvoke(napi_env env, napi_callback_info info) {
  CallInfo ci;
  std::string request;
  if (!Unpack(env, info, &ci) || !GetString(env, ci.argv[0], &request)) {
    return ThrowInvalid(env, "nativeAccountInvoke(requestJson)");
  }
  napi_deferred deferred = nullptr;
  napi_value promise = NewPromise(env, &deferred);
  ci.session->NativeAccountInvoke(deferred, request);
  return promise;
}

/// Forwards a refreshed host credential through the trusted asynchronous API.
napi_value UpdateHostUserToken(napi_env env, napi_callback_info info) {
  CallInfo ci;
  std::string token;
  if (!Unpack(env, info, &ci) || !GetString(env, ci.argv[0], &token)) {
    return ThrowInvalid(env, "updateHostUserToken(token)");
  }
  napi_deferred deferred = nullptr;
  napi_value promise = NewPromise(env, &deferred);
  ci.session->UpdateHostUserToken(deferred, token);
  return promise;
}

napi_value Shutdown(napi_env env, napi_callback_info info) {
  CallInfo ci;
  if (!Unpack(env, info, &ci)) return ThrowInvalid(env, "shutdown()");
  napi_deferred deferred = nullptr;
  napi_value promise = NewPromise(env, &deferred);
  ci.session->Shutdown(deferred);
  return promise;
}

napi_value BridgeSubscribe(napi_env env, napi_callback_info info) {
  CallInfo ci;
  std::string module, ticket;
  napi_valuetype t = napi_undefined;
  if (!Unpack(env, info, &ci) || !GetString(env, ci.argv[0], &module) ||
      !GetString(env, ci.argv[1], &ticket) || napi_typeof(env, ci.argv[2], &t) != napi_ok ||
      t != napi_function) {
    return ThrowInvalid(env, "bridgeSubscribe(module, ticket, callback)");
  }
  napi_ref ref = nullptr;
  napi_create_reference(env, ci.argv[2], 1, &ref);
  uint64_t sub_id = ci.session->Subscribe(module, ticket, ref);
  if (sub_id == 0) napi_delete_reference(env, ref);
  napi_value out = nullptr;
  napi_create_int64(env, static_cast<int64_t>(sub_id), &out);
  return out;
}

napi_value Unsubscribe(napi_env env, napi_callback_info info) {
  CallInfo ci;
  int64_t sub_id = 0;
  if (!Unpack(env, info, &ci) || napi_get_value_int64(env, ci.argv[0], &sub_id) != napi_ok) {
    return ThrowInvalid(env, "unsubscribe(subId)");
  }
  if (sub_id > 0) ci.session->Unsubscribe(static_cast<uint64_t>(sub_id));
  return Undefined(env);
}

napi_value VerifyLaunchTicket(napi_env env, napi_callback_info info) {
  CallInfo ci;
  std::string ticket, app_id;
  if (!Unpack(env, info, &ci) || !GetString(env, ci.argv[0], &ticket) ||
      !GetString(env, ci.argv[1], &app_id)) {
    return ThrowInvalid(env, "verifyLaunchTicket(ticket, appId)");
  }
  napi_value out = nullptr;
  napi_create_int32(env, ci.session->VerifyLaunchTicket(ticket, app_id), &out);
  return out;
}

/// Revokes an exact launch ticket and returns the numeric SDK result.
napi_value CloseLaunchTicket(napi_env env, napi_callback_info info) {
  CallInfo ci;
  std::string ticket, app_id;
  if (!Unpack(env, info, &ci) || !GetHostString(env, ci.argv[0], &ticket) ||
      !GetHostString(env, ci.argv[1], &app_id)) {
    return ThrowHostError(env, mp_napi::kInvalidParams, R"({"code":1001})");
  }
  napi_value out = nullptr;
  napi_create_int32(env, ci.session->CloseLaunchTicket(ticket, app_id), &out);
  return out;
}

napi_value TicketOf(napi_env env, napi_callback_info info) {
  CallInfo ci;
  std::string app_id;
  if (!Unpack(env, info, &ci) || !GetString(env, ci.argv[0], &app_id)) {
    return ThrowInvalid(env, "ticketOf(appId)");
  }
  auto ticket = ci.session->TicketOf(app_id);
  return ticket ? MakeString(env, *ticket) : Undefined(env);
}

napi_value ReadinessJson(napi_env env, napi_callback_info info) {
  CallInfo ci;
  if (!Unpack(env, info, &ci)) return ThrowInvalid(env, "readinessJson()");
  auto json = ci.session->ReadinessJson();
  if (!json) {
    napi_throw_error(env, "9010", "sdk not initialized");
    return nullptr;
  }
  return MakeString(env, *json);
}

napi_value Free(napi_env env, napi_callback_info info) {
  CallInfo ci;
  if (Unpack(env, info, &ci)) ci.session->Destroy();
  return Undefined(env);
}

void FinalizeSession(napi_env /*env*/, void* data, void* /*hint*/) {
  delete static_cast<SdkSession*>(data);  // ~SdkSession -> Destroy (idempotent)
}

// create(configJson, portHandler?) -> NativeSdk
napi_value Create(napi_env env, napi_callback_info info) {
  size_t argc = 2;
  napi_value argv[2] = {nullptr, nullptr};
  napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
  std::string config;
  if (argc < 1 || !GetString(env, argv[0], &config)) {
    return ThrowInvalid(env, "create(configJson, portHandler?)");
  }
  EnvState* state = StateOf(env);
  if (state == nullptr) {
    napi_throw_error(env, "9010", "module not initialized");
    return nullptr;
  }
  napi_ref port_ref = nullptr;
  if (argc >= 2) {
    napi_valuetype t = napi_undefined;
    napi_typeof(env, argv[1], &t);
    if (t == napi_function) {
      napi_create_reference(env, argv[1], 1, &port_ref);
    } else if (t != napi_undefined && t != napi_null) {
      return ThrowInvalid(env, "portHandler must be a function");
    }
  }
  auto session = std::make_unique<SdkSession>(mp_napi::RealCAbi(), &state->dispatcher);
  std::string err;
  if (!session->Create(config, port_ref, &err)) {
    napi_throw(env, MakeSdkError(env, mp_napi::kInvalidParams, err));
    return nullptr;
  }
  napi_value obj = nullptr;
  napi_create_object(env, &obj);
  napi_property_descriptor methods[] = {
      {"bridgeInvoke", nullptr, BridgeInvoke, nullptr, nullptr, nullptr, napi_default, nullptr},
      {"prepareLaunch", nullptr, PrepareLaunch, nullptr, nullptr, nullptr, napi_default, nullptr},
      {"bindApp", nullptr, BindApp, nullptr, nullptr, nullptr, napi_default, nullptr},
      {"appSessionJson", nullptr, AppSessionJson, nullptr, nullptr, nullptr, napi_default, nullptr},
      {"appImInvoke", nullptr, AppImInvoke, nullptr, nullptr, nullptr, napi_default, nullptr},
      {"appP2pInvoke", nullptr, AppP2pInvoke, nullptr, nullptr, nullptr, napi_default, nullptr},
      {"appImSubscribe", nullptr, AppImSubscribe, nullptr, nullptr, nullptr, napi_default, nullptr},
      {"appP2pSubscribe", nullptr, AppP2pSubscribe, nullptr, nullptr, nullptr, napi_default, nullptr},
      {"unbindApp", nullptr, UnbindApp, nullptr, nullptr, nullptr, napi_default, nullptr},
      {"onHostLogout", nullptr, OnHostLogout, nullptr, nullptr, nullptr, napi_default, nullptr},
      {"nativeAccountInvoke", nullptr, NativeAccountInvoke, nullptr, nullptr, nullptr, napi_default, nullptr},
      {"updateHostUserToken", nullptr, UpdateHostUserToken, nullptr, nullptr, nullptr, napi_default, nullptr},
      {"shutdown", nullptr, Shutdown, nullptr, nullptr, nullptr, napi_default, nullptr},
      {"bridgeSubscribe", nullptr, BridgeSubscribe, nullptr, nullptr, nullptr, napi_default, nullptr},
      {"unsubscribe", nullptr, Unsubscribe, nullptr, nullptr, nullptr, napi_default, nullptr},
      {"verifyLaunchTicket", nullptr, VerifyLaunchTicket, nullptr, nullptr, nullptr, napi_default,
       nullptr},
      {"closeLaunchTicket", nullptr, CloseLaunchTicket, nullptr, nullptr, nullptr, napi_default,
       nullptr},
      {"ticketOf", nullptr, TicketOf, nullptr, nullptr, nullptr, napi_default, nullptr},
      {"readinessJson", nullptr, ReadinessJson, nullptr, nullptr, nullptr, napi_default, nullptr},
      {"free", nullptr, Free, nullptr, nullptr, nullptr, napi_default, nullptr},
  };
  napi_define_properties(env, obj, sizeof(methods) / sizeof(methods[0]), methods);
  SdkSession* raw = session.release();
  if (napi_wrap(env, obj, raw, FinalizeSession, nullptr, nullptr) != napi_ok) {
    delete raw;
    napi_throw_error(env, "1000", "wrap failed");
    return nullptr;
  }
  return obj;
}

// ---------------------------------------------------------------------------------------------
// Module registration
// ---------------------------------------------------------------------------------------------

napi_value Init(napi_env env, napi_value exports) {
  auto* state = new EnvState(env);
  napi_value name = MakeString(env, "mp_sdk_napi");
  napi_status st = napi_create_threadsafe_function(env, nullptr, nullptr, name, 0, 1, nullptr,
                                                   nullptr, state, CallJs, &state->tsfn);
  if (st != napi_ok) {
    MP_NAPI_ERROR("threadsafe function creation failed");
    napi_throw_error(env, "1000", "threadsafe function creation failed");
    return nullptr;
  }
  napi_unref_threadsafe_function(env, state->tsfn);  // do not keep the event loop alive
  state->waker.Set(state->tsfn);
  napi_set_instance_data(env, state, nullptr, nullptr);
  napi_add_env_cleanup_hook(env, Cleanup, state);
  napi_property_descriptor desc[] = {
      {"create", nullptr, Create, nullptr, nullptr, nullptr, napi_default, nullptr},
  };
  napi_define_properties(env, exports, 1, desc);
  MP_NAPI_INFO("module initialized");
  return exports;
}

napi_module g_module = {
    .nm_version = 1,
    .nm_flags = 0,
    .nm_filename = nullptr,
    .nm_register_func = Init,
    .nm_modname = "mp_sdk_napi",
    .nm_priv = nullptr,
    .reserved = {0},
};

}  // namespace

// Runs when the loader maps libmp_sdk_napi.so (`import native from 'libmp_sdk_napi.so'`). Kept
// visible so tooling (llvm-nm -D) can confirm the module registration entry point.
extern "C" __attribute__((constructor, visibility("default"))) void RegisterMpSdkNapiModule(void) {
  napi_module_register(&g_module);
}
