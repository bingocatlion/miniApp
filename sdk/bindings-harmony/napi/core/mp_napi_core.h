// NAPI-independent core of libmp_sdk_napi.so (f7 tasks 4.4-4.6, design D6).
//
// The NAPI glue (mp_sdk_napi.cpp) only converts napi values and implements JsHost / Waker; all
// bookkeeping lives here so it can be unit-tested on the host against a mock C ABI:
//  - req_id -> deferred table: every C result callback is queued from any thread, then settled
//    on the JS thread exactly once (duplicates are dropped and counted);
//  - sub_id -> callback ref table with idempotent unsubscribe; events queued for a removed sub
//    are dropped, so no event reaches JS after unsubscribe;
//  - Port callbacks: on an SDK (blocking-pool) thread they post to the JS thread with a blocking
//    wake and wait on a std::promise; on the JS thread itself they never wait and return 9030
//    (BD-04), because waiting there would deadlock.
//
// Dependency direction: mp_sdk_napi.cpp -> mp_napi_core -> mp_sdk.h (C ABI). No napi headers here.
#ifndef MP_NAPI_CORE_H
#define MP_NAPI_CORE_H

#include <atomic>
#include <chrono>
#include <cstdint>
#include <deque>
#include <functional>
#include <future>
#include <memory>
#include <mutex>
#include <optional>
#include <string>
#include <thread>
#include <unordered_map>
#include <utility>
#include <vector>

#include "mp_sdk.h"

namespace mp_napi {

/// Error codes shared with the Rust side (mp-sdk-core.md §9).
enum Code : int32_t {
  kOk = 0,
  kGeneral = 1000,
  kInvalidParams = 1001,
  kTimeout = 9002,
  kNotInitialized = 9010,
  kBindingThreadViolation = 9030,
};

/// Function table over the C ABI so the core can run against the real library or a mock.
struct CAbi {
  MpSdkHandle* (*create)(const char*, mp_port_cb, void*, char**);
  void (*free_handle)(MpSdkHandle*);
  void (*bridge_invoke)(MpSdkHandle*, uint64_t, const char*, const char*, const char*, const char*,
                        mp_result_cb, void*);
  uint64_t (*bridge_subscribe)(MpSdkHandle*, const char*, const char*, mp_event_cb, void*);
  void (*unsubscribe)(MpSdkHandle*, uint64_t);
  void (*prepare_launch)(MpSdkHandle*, uint64_t, const char*, mp_result_cb, void*);
  int32_t (*verify_launch_ticket)(MpSdkHandle*, const char*, const char*);
  char* (*ticket_of)(MpSdkHandle*, const char*);
  char* (*readiness_json)(MpSdkHandle*);
  void (*shutdown)(MpSdkHandle*, mp_result_cb, void*);
  void (*free_string)(char*);
  int32_t (*close_launch_ticket)(MpSdkHandle*, const char*, const char*);
  void (*bind_app)(MpSdkHandle*, uint64_t, const char*, const char*, mp_result_cb, void*);
  int32_t (*app_session_json)(MpSdkHandle*, const char*, char**);
  void (*unbind_app)(MpSdkHandle*, uint64_t, const char*, bool, mp_result_cb, void*);
  void (*on_host_logout)(MpSdkHandle*, uint64_t, mp_result_cb, void*);
  void (*app_im_invoke)(MpSdkHandle*, uint64_t, const char*, const char*, mp_result_cb, void*);
  int32_t (*app_im_subscribe)(MpSdkHandle*, const char*, mp_event_cb, void*, uint64_t*);
  void (*app_p2p_invoke)(MpSdkHandle*, uint64_t, const char*, const char*, mp_result_cb, void*);
  int32_t (*app_p2p_subscribe)(MpSdkHandle*, const char*, mp_event_cb, void*, uint64_t*);
  void (*native_account_invoke)(MpSdkHandle*, uint64_t, const char*, mp_result_cb, void*) = nullptr;
  void (*update_host_user_token)(MpSdkHandle*, uint64_t, const char*, mp_result_cb, void*) = nullptr;
};

/// The real C ABI (defined in c_abi_real.cpp; link the Rust staticlib to use it).
CAbi RealCAbi();

using PortReply = std::pair<int32_t, std::optional<std::string>>;
using PortCompletion = std::function<void(PortReply)>;

/// JS-thread side effects. Every method is called on the JS thread only.
class JsHost {
 public:
  virtual ~JsHost() = default;
  /// Resolves (code == 0, json = result) or rejects (json = fail body) a deferred.
  virtual void Settle(void* deferred, int32_t code, const std::string& json) = 0;
  /// Calls a subscription's JS callback with one event JSON.
  virtual void Deliver(void* callback_ref, uint64_t sub_id, const std::string& json) = 0;
  /// Releases a subscription's JS callback reference.
  virtual void ReleaseCallback(void* callback_ref) = 0;
  /// Starts the ArkTS handler and completes immediately or when its Promise settles.
  virtual void CallPort(void* handler_ref, const std::string& port, const std::string& req,
                        PortCompletion complete) = 0;
};

/// Wakes the JS thread so it calls Dispatcher::Drain (a threadsafe function in NAPI).
class Waker {
 public:
  virtual ~Waker() = default;
  /// blocking = true for Port calls (napi_tsfn_blocking), false otherwise (napi_tsfn_nonblocking).
  /// Returns false when the JS thread can no longer be reached.
  virtual bool Wake(bool blocking) = 0;
};

/// Counters exposed for tests and diagnostics.
struct DispatcherStats {
  uint64_t settled = 0;
  uint64_t dropped_results = 0;  // results for unknown / already settled req_ids
  uint64_t delivered_events = 0;
  uint64_t dropped_events = 0;   // events for unknown / removed sub_ids
  uint64_t port_calls = 0;
  uint64_t port_thread_violations = 0;
};

/// User data of a Port callback: which dispatcher, which ArkTS handler.
struct PortContext;

/// Per-JS-environment dispatcher (one threadsafe function + the req_id / sub_id tables).
class Dispatcher {
 public:
  Dispatcher(JsHost* host, Waker* waker, std::thread::id js_thread,
             std::chrono::milliseconds port_timeout = std::chrono::seconds(30));
  ~Dispatcher();
  Dispatcher(const Dispatcher&) = delete;
  Dispatcher& operator=(const Dispatcher&) = delete;

  // ----- JS thread -----
  /// Registers a deferred and returns its new req_id (never 0).
  uint64_t BeginRequest(void* deferred);
  /// Registers a subscription callback reference under sub_id (sub_id != 0).
  void AddSubscription(uint64_t sub_id, void* callback_ref);
  /// Removes a subscription and releases its reference. Idempotent; returns true if it existed.
  bool RemoveSubscription(uint64_t sub_id);
  /// Processes everything queued so far; returns the number of items handled.
  size_t Drain();
  /// Environment teardown: drops pending work, releases references, fails waiting Port calls.
  void Close();
  /// Allocates a Port context owned by the dispatcher (it must outlive late SDK Port calls).
  PortContext* NewPortContext(void* handler_ref);
  /// Cancels this context's waiting calls and releases its handler reference on the JS thread.
  void ClosePortContext(PortContext* ctx);
  /// Releases a JS reference through the host (JS thread).
  void ReleaseRef(void* ref);

  // ----- any thread (C callbacks; user = Dispatcher* or PortContext*) -----
  static void OnResult(uint64_t req_id, int32_t code, const char* json, void* user);
  static void OnEvent(uint64_t sub_id, const char* json, void* user);
  static int32_t OnPort(const char* port, const char* req_json, char** resp_json, void* user);

  size_t PendingRequests() const;
  size_t LiveSubscriptions() const;
  DispatcherStats Stats() const;
  bool IsJsThread() const { return std::this_thread::get_id() == js_thread_; }

 private:
  struct PortCall {
    PortContext* ctx;
    std::string port;
    std::string req;
    std::promise<PortReply> answer;
    std::atomic<bool> finished{false};
    /// Resolves the native waiter at most once, including timeout / teardown races.
    void Complete(PortReply reply);
  };
  struct Item {
    enum Kind { kResult, kEvent, kPort } kind;
    uint64_t id = 0;
    int32_t code = 0;
    std::string json;
    std::shared_ptr<PortCall> port;
  };

  void Enqueue(Item item, bool blocking);
  int32_t PortOnSdkThread(PortContext* ctx, const char* port, const char* req, char** resp);

  JsHost* host_;
  Waker* waker_;
  std::thread::id js_thread_;
  std::chrono::milliseconds port_timeout_;

  mutable std::mutex queue_mu_;
  std::deque<Item> queue_;
  std::atomic<bool> wake_pending_{false};
  std::atomic<bool> closed_{false};

  mutable std::mutex table_mu_;
  uint64_t next_req_id_ = 0;
  std::unordered_map<uint64_t, void*> requests_;
  std::unordered_map<uint64_t, void*> subscriptions_;
  std::deque<std::unique_ptr<PortContext>> port_contexts_;
  std::vector<std::weak_ptr<PortCall>> active_ports_;  // accessed only on the JS thread

  mutable std::mutex stats_mu_;
  DispatcherStats stats_;

  friend struct PortContext;
};

struct PortContext {
  Dispatcher* dispatcher;
  void* handler_ref;  // ArkTS Port handler reference; read / cleared on the JS thread only
};

/// One SDK instance seen from JS: owns the C handle and routes calls through the dispatcher.
class SdkSession {
 public:
  SdkSession(const CAbi& abi, Dispatcher* dispatcher);
  ~SdkSession();
  SdkSession(const SdkSession&) = delete;
  SdkSession& operator=(const SdkSession&) = delete;

  /// Creates the C instance. port_handler_ref may be null (no Ports). On failure returns false
  /// and fills *err_json with the C error body.
  bool Create(const std::string& config_json, void* port_handler_ref, std::string* err_json);
  bool Alive() const { return handle_ != nullptr; }

  /// Async calls: the deferred is settled later on the JS thread (exactly once).
  void BridgeInvoke(void* deferred, const std::string& module, const std::string& event,
                    const std::string& data_json, const std::optional<std::string>& platform_app_id);
  void PrepareLaunch(void* deferred, const std::string& app_id);
  /// Schedules a signed device-account binding for the trusted host.
  void BindApp(void* deferred, const std::string& app_id, const std::string& options_json);
  /// Observes one bound launch, returning either its snapshot JSON or error body.
  std::pair<int32_t, std::string> AppSessionJson(const std::string& session_id);
  /// Ends every binding for the indicated application and applies its storage policy.
  void UnbindApp(void* deferred, const std::string& app_id, bool keep_data);
  /// Clears active application bindings for the host account.
  void OnHostLogout(void* deferred);
  /// Requests native-account operations from the trusted host asynchronously.
  void NativeAccountInvoke(void* deferred, const std::string& request_json);
  void UpdateHostUserToken(void* deferred, const std::string& token);
  /// Schedules an IM operation using an admitted app's session ID.
  void AppImInvoke(void* deferred, const std::string& session_id, const std::string& request_json);
  /// Registers a committed IM message callback scoped to the app session.
  std::pair<int32_t, uint64_t> AppImSubscribe(const std::string& session_id, void* callback_ref);
  /// Schedules an P2P operation using an admitted app's session ID.
  void AppP2pInvoke(void* deferred, const std::string& session_id, const std::string& request_json);
  /// Registers a peer directory callback scoped to the app session.
  std::pair<int32_t, uint64_t> AppP2pSubscribe(const std::string& session_id, void* callback_ref);
  void Shutdown(void* deferred);

  /// Returns sub_id (0 on failure; the caller then still owns callback_ref).
  uint64_t Subscribe(const std::string& module, const std::string& ticket, void* callback_ref);
  /// Idempotent: unknown / repeated ids are ignored.
  void Unsubscribe(uint64_t sub_id);

  int32_t VerifyLaunchTicket(const std::string& ticket, const std::string& app_id);
  /// Revokes the identified launch without affecting other instances of this app.
  int32_t CloseLaunchTicket(const std::string& ticket, const std::string& app_id);
  std::optional<std::string> TicketOf(const std::string& app_id);
  std::optional<std::string> ReadinessJson();
  /// Frees the C handle (idempotent). Subscriptions of this session are removed first.
  void Destroy();

  void* PortHandlerRef() const { return port_ctx_ ? port_ctx_->handler_ref : nullptr; }

 private:
  std::optional<std::string> TakeString(char* s);

  CAbi abi_;
  Dispatcher* dispatcher_;
  MpSdkHandle* handle_ = nullptr;
  PortContext* port_ctx_ = nullptr;  // owned by the dispatcher
  std::unordered_map<uint64_t, bool> my_subs_;
};

}  // namespace mp_napi

#endif  // MP_NAPI_CORE_H
