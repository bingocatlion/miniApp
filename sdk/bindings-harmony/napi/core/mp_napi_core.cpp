// NAPI-independent dispatcher and session (see mp_napi_core.h).
#include "mp_napi_core.h"

#include <algorithm>
#include <cstdlib>
#include <cstring>
#include <utility>
#include <vector>

#include "mp_napi_log.h"

namespace mp_napi {

namespace {

/// Copies a borrowed C string (null -> empty).
std::string Copy(const char* s) { return s ? std::string(s) : std::string(); }

/// Duplicates into malloc'ed memory for the Port response contract (the SDK frees with free()).
char* MallocDup(const std::string& s) {
  char* p = static_cast<char*>(std::malloc(s.size() + 1));
  if (p != nullptr) {
    std::memcpy(p, s.data(), s.size());
    p[s.size()] = '\0';
  }
  return p;
}

/// Fixed req_id carrier for C calls whose callback reports req_id 0 (shutdown).
struct FixedRequest {
  Dispatcher* dispatcher;
  uint64_t req_id;
};

void OnFixedResult(uint64_t /*c_req_id*/, int32_t code, const char* json, void* user) {
  auto* fixed = static_cast<FixedRequest*>(user);
  Dispatcher::OnResult(fixed->req_id, code, json, fixed->dispatcher);
  delete fixed;  // the C ABI fires each result callback exactly once
}

}  // namespace

// ---------------------------------------------------------------------------------------------
// Dispatcher
// ---------------------------------------------------------------------------------------------

Dispatcher::Dispatcher(JsHost* host, Waker* waker, std::thread::id js_thread,
                       std::chrono::milliseconds port_timeout)
    : host_(host), waker_(waker), js_thread_(js_thread), port_timeout_(port_timeout) {}

Dispatcher::~Dispatcher() { Close(); }

uint64_t Dispatcher::BeginRequest(void* deferred) {
  std::lock_guard<std::mutex> lock(table_mu_);
  uint64_t id = ++next_req_id_;
  requests_.emplace(id, deferred);
  MP_NAPI_DEBUG("begin request req_id=%llu", static_cast<unsigned long long>(id));
  return id;
}

void Dispatcher::AddSubscription(uint64_t sub_id, void* callback_ref) {
  std::lock_guard<std::mutex> lock(table_mu_);
  subscriptions_[sub_id] = callback_ref;
  MP_NAPI_DEBUG("add subscription sub_id=%llu", static_cast<unsigned long long>(sub_id));
}

bool Dispatcher::RemoveSubscription(uint64_t sub_id) {
  void* ref = nullptr;
  {
    std::lock_guard<std::mutex> lock(table_mu_);
    auto it = subscriptions_.find(sub_id);
    if (it == subscriptions_.end()) {
      return false;
    }
    ref = it->second;
    subscriptions_.erase(it);
  }
  host_->ReleaseCallback(ref);
  MP_NAPI_DEBUG("remove subscription sub_id=%llu", static_cast<unsigned long long>(sub_id));
  return true;
}

PortContext* Dispatcher::NewPortContext(void* handler_ref) {
  std::lock_guard<std::mutex> lock(table_mu_);
  port_contexts_.push_back(std::make_unique<PortContext>(PortContext{this, handler_ref}));
  return port_contexts_.back().get();
}

void Dispatcher::PortCall::Complete(PortReply reply) {
  if (!finished.exchange(true)) answer.set_value(std::move(reply));
}

void Dispatcher::ClosePortContext(PortContext* ctx) {
  void* ref = std::exchange(ctx->handler_ref, nullptr);
  if (ref == nullptr) return;
  {
    std::lock_guard<std::mutex> lock(queue_mu_);
    for (auto& item : queue_) {
      if (item.kind == Item::kPort && item.port->ctx == ctx) {
        item.port->Complete({kNotInitialized, std::nullopt});
      }
    }
  }
  for (const auto& weak : active_ports_) {
    if (auto call = weak.lock(); call && call->ctx == ctx) {
      call->Complete({kNotInitialized, std::nullopt});
    }
  }
  ReleaseRef(ref);
}

void Dispatcher::ReleaseRef(void* ref) {
  if (ref != nullptr) {
    host_->ReleaseCallback(ref);
  }
}

void Dispatcher::Enqueue(Item item, bool blocking) {
  auto port = item.port;
  {
    std::lock_guard<std::mutex> lock(queue_mu_);
    if (closed_.load()) {
      if (port) port->Complete({kNotInitialized, std::nullopt});
      return;
    }
    queue_.push_back(std::move(item));
  }
  // Coalesce wakes: one pending wake drains everything queued before Drain swaps the queue.
  if (blocking || !wake_pending_.exchange(true)) {
    if (!waker_->Wake(blocking)) {
      MP_NAPI_ERROR("wake failed (js thread unreachable)");
      if (port) port->Complete({kNotInitialized, std::nullopt});
    }
  }
}

size_t Dispatcher::Drain() {
  wake_pending_.store(false);
  std::deque<Item> items;
  {
    std::lock_guard<std::mutex> lock(queue_mu_);
    items.swap(queue_);
  }
  for (Item& item : items) {
    switch (item.kind) {
      case Item::kResult: {
        void* deferred = nullptr;
        {
          std::lock_guard<std::mutex> lock(table_mu_);
          auto it = requests_.find(item.id);
          if (it != requests_.end()) {
            deferred = it->second;
            requests_.erase(it);  // exactly once: the entry is gone after the first settle
          }
        }
        {
          std::lock_guard<std::mutex> stats_lock(stats_mu_);
          ++(deferred ? stats_.settled : stats_.dropped_results);
        }
        if (deferred == nullptr) {
          MP_NAPI_ERROR("drop result for unknown req_id=%llu",
                        static_cast<unsigned long long>(item.id));
          break;
        }
        MP_NAPI_DEBUG("settle req_id=%llu code=%d", static_cast<unsigned long long>(item.id),
                      item.code);
        host_->Settle(deferred, item.code, item.json);
        break;
      }
      case Item::kEvent: {
        void* ref = nullptr;
        {
          std::lock_guard<std::mutex> lock(table_mu_);
          auto it = subscriptions_.find(item.id);
          if (it != subscriptions_.end()) {
            ref = it->second;
          }
        }
        {
          std::lock_guard<std::mutex> stats_lock(stats_mu_);
          ++(ref ? stats_.delivered_events : stats_.dropped_events);
        }
        if (ref != nullptr) {
          host_->Deliver(ref, item.id, item.json);
        }
        break;
      }
      case Item::kPort: {
        PortCall& call = *item.port;
        if (call.finished.load()) break;
        if (call.ctx->handler_ref == nullptr) {
          call.Complete({kNotInitialized, std::nullopt});
          break;
        }
        active_ports_.erase(std::remove_if(active_ports_.begin(), active_ports_.end(),
          [](const auto& active) { return active.expired(); }), active_ports_.end());
        active_ports_.emplace_back(item.port);
        host_->CallPort(call.ctx->handler_ref, call.port, call.req,
          [weak = std::weak_ptr<PortCall>(item.port)](PortReply reply) {
            if (auto pending = weak.lock()) pending->Complete(std::move(reply));
          });
        break;
      }
    }
  }
  return items.size();
}

void Dispatcher::Close() {
  if (closed_.exchange(true)) {
    return;
  }
  std::deque<Item> items;
  {
    std::lock_guard<std::mutex> lock(queue_mu_);
    items.swap(queue_);
  }
  for (Item& item : items) {
    if (item.kind == Item::kPort) {
      item.port->Complete({kNotInitialized, std::nullopt});
    }
  }
  for (const auto& weak : active_ports_) {
    if (auto call = weak.lock()) call->Complete({kNotInitialized, std::nullopt});
  }
  active_ports_.clear();
  std::vector<void*> refs;
  {
    std::lock_guard<std::mutex> lock(table_mu_);
    for (auto& entry : subscriptions_) refs.push_back(entry.second);
    subscriptions_.clear();
    requests_.clear();  // deferreds die with the environment
    for (auto& ctx : port_contexts_) {
      if (ctx->handler_ref != nullptr) refs.push_back(ctx->handler_ref);
      ctx->handler_ref = nullptr;
    }
  }
  for (void* ref : refs) host_->ReleaseCallback(ref);
  MP_NAPI_INFO("dispatcher closed");
}

void Dispatcher::OnResult(uint64_t req_id, int32_t code, const char* json, void* user) {
  auto* self = static_cast<Dispatcher*>(user);
  if (self == nullptr || self->closed_.load()) return;
  Item item{Item::kResult, req_id, code, Copy(json), nullptr};
  self->Enqueue(std::move(item), false);
}

void Dispatcher::OnEvent(uint64_t sub_id, const char* json, void* user) {
  auto* self = static_cast<Dispatcher*>(user);
  if (self == nullptr || self->closed_.load()) return;
  Item item{Item::kEvent, sub_id, 0, Copy(json), nullptr};
  self->Enqueue(std::move(item), false);
}

int32_t Dispatcher::OnPort(const char* port, const char* req_json, char** resp_json, void* user) {
  auto* ctx = static_cast<PortContext*>(user);
  if (ctx == nullptr || ctx->dispatcher == nullptr) return kNotInitialized;
  return ctx->dispatcher->PortOnSdkThread(ctx, port, req_json, resp_json);
}

int32_t Dispatcher::PortOnSdkThread(PortContext* ctx, const char* port, const char* req,
                                    char** resp) {
  {
    std::lock_guard<std::mutex> lock(stats_mu_);
    ++stats_.port_calls;
  }
  if (resp != nullptr) *resp = nullptr;
  if (IsJsThread()) {
    // BD-04: waiting here would block the ArkTS thread that has to answer -> deadlock.
    std::lock_guard<std::mutex> lock(stats_mu_);
    ++stats_.port_thread_violations;
    MP_NAPI_ERROR("port call on the JS thread refused (9030)");
    return kBindingThreadViolation;
  }
  if (closed_.load()) return kNotInitialized;
  auto call = std::make_shared<PortCall>();
  call->ctx = ctx;
  call->port = Copy(port);
  call->req = Copy(req);
  auto answer = call->answer.get_future();
  Item item{Item::kPort, 0, 0, std::string(), call};
  Enqueue(std::move(item), true);
  if (answer.wait_for(port_timeout_) != std::future_status::ready) {
    call->Complete({kTimeout, std::nullopt});
    MP_NAPI_ERROR("port call timed out");
    return kTimeout;
  }
  auto result = answer.get();
  if (result.first == kOk && result.second.has_value() && resp != nullptr) {
    *resp = MallocDup(*result.second);
  }
  return result.first;
}

size_t Dispatcher::PendingRequests() const {
  std::lock_guard<std::mutex> lock(table_mu_);
  return requests_.size();
}

size_t Dispatcher::LiveSubscriptions() const {
  std::lock_guard<std::mutex> lock(table_mu_);
  return subscriptions_.size();
}

DispatcherStats Dispatcher::Stats() const {
  std::lock_guard<std::mutex> lock(stats_mu_);
  return stats_;
}

// ---------------------------------------------------------------------------------------------
// SdkSession
// ---------------------------------------------------------------------------------------------

SdkSession::SdkSession(const CAbi& abi, Dispatcher* dispatcher)
    : abi_(abi), dispatcher_(dispatcher) {}

SdkSession::~SdkSession() { Destroy(); }

std::optional<std::string> SdkSession::TakeString(char* s) {
  if (s == nullptr) return std::nullopt;
  std::string out(s);
  abi_.free_string(s);
  return out;
}

bool SdkSession::Create(const std::string& config_json, void* port_handler_ref,
                        std::string* err_json) {
  if (handle_ != nullptr) {
    if (err_json) *err_json = R"({"code":1001,"error_key":"error.params.invalid","message":"already created"})";
    return false;
  }
  mp_port_cb port_cb = nullptr;
  if (port_handler_ref != nullptr) {
    port_ctx_ = dispatcher_->NewPortContext(port_handler_ref);
    port_cb = &Dispatcher::OnPort;
  }
  char* err = nullptr;
  handle_ = abi_.create(config_json.c_str(), port_cb, port_ctx_, &err);
  std::optional<std::string> err_text = TakeString(err);
  if (handle_ == nullptr) {
    if (err_json) *err_json = err_text.value_or(R"({"code":1000,"error_key":"error.general"})");
    MP_NAPI_INFO("sdk create failed");
    return false;
  }
  MP_NAPI_INFO("sdk created");
  return true;
}

void SdkSession::BridgeInvoke(void* deferred, const std::string& module, const std::string& event,
                              const std::string& data_json,
                              const std::optional<std::string>& platform_app_id) {
  uint64_t req_id = dispatcher_->BeginRequest(deferred);
  MP_NAPI_DEBUG("bridge_invoke req_id=%llu bytes=%zu", static_cast<unsigned long long>(req_id),
                data_json.size());
  // A null handle is reported by the C ABI itself (9010) through the callback.
  abi_.bridge_invoke(handle_, req_id, module.c_str(), event.c_str(), data_json.c_str(),
                     platform_app_id ? platform_app_id->c_str() : nullptr, &Dispatcher::OnResult,
                     dispatcher_);
}

void SdkSession::PrepareLaunch(void* deferred, const std::string& app_id) {
  uint64_t req_id = dispatcher_->BeginRequest(deferred);
  abi_.prepare_launch(handle_, req_id, app_id.c_str(), &Dispatcher::OnResult, dispatcher_);
}

void SdkSession::BindApp(void* deferred, const std::string& app_id, const std::string& options_json) {
  uint64_t req_id = dispatcher_->BeginRequest(deferred);
  abi_.bind_app(handle_, req_id, app_id.c_str(), options_json.c_str(), &Dispatcher::OnResult,
                dispatcher_);
}

std::pair<int32_t, std::string> SdkSession::AppSessionJson(const std::string& session_id) {
  char* json = nullptr;
  int32_t code = abi_.app_session_json(handle_, session_id.c_str(), &json);
  return {code, TakeString(json).value_or("{}")};
}

void SdkSession::UnbindApp(void* deferred, const std::string& app_id, bool keep_data) {
  uint64_t req_id = dispatcher_->BeginRequest(deferred);
  abi_.unbind_app(handle_, req_id, app_id.c_str(), keep_data, &Dispatcher::OnResult, dispatcher_);
}

void SdkSession::OnHostLogout(void* deferred) {
  uint64_t req_id = dispatcher_->BeginRequest(deferred);
  abi_.on_host_logout(handle_, req_id, &Dispatcher::OnResult, dispatcher_);
}

void SdkSession::NativeAccountInvoke(void* deferred, const std::string& request_json) {
  uint64_t id = dispatcher_->BeginRequest(deferred);
  abi_.native_account_invoke(handle_, id, request_json.c_str(), &Dispatcher::OnResult, dispatcher_);
}

void SdkSession::UpdateHostUserToken(void* deferred, const std::string& token) {
  uint64_t id = dispatcher_->BeginRequest(deferred);
  abi_.update_host_user_token(handle_, id, token.c_str(), &Dispatcher::OnResult, dispatcher_);
}

void SdkSession::AppImInvoke(void* deferred, const std::string& session_id,
                             const std::string& request_json) {
  uint64_t id = dispatcher_->BeginRequest(deferred);
  abi_.app_im_invoke(handle_, id, session_id.c_str(), request_json.c_str(), &Dispatcher::OnResult,
                     dispatcher_);
}

std::pair<int32_t, uint64_t> SdkSession::AppImSubscribe(const std::string& session_id,
                                                      void* callback_ref) {
  uint64_t id = 0;
  int32_t code = abi_.app_im_subscribe(handle_, session_id.c_str(), &Dispatcher::OnEvent,
                                       dispatcher_, &id);
  if (code == kOk && id != 0) {
    dispatcher_->AddSubscription(id, callback_ref);
    my_subs_[id] = true;
  }
  return {code, id};
}

void SdkSession::AppP2pInvoke(void* deferred, const std::string& session_id,
                             const std::string& request_json) {
  uint64_t id = dispatcher_->BeginRequest(deferred);
  abi_.app_p2p_invoke(handle_, id, session_id.c_str(), request_json.c_str(), &Dispatcher::OnResult,
                     dispatcher_);
}

std::pair<int32_t, uint64_t> SdkSession::AppP2pSubscribe(const std::string& session_id,
                                                      void* callback_ref) {
  uint64_t id = 0;
  int32_t code = abi_.app_p2p_subscribe(handle_, session_id.c_str(), &Dispatcher::OnEvent,
                                       dispatcher_, &id);
  if (code == kOk && id != 0) {
    dispatcher_->AddSubscription(id, callback_ref);
    my_subs_[id] = true;
  }
  return {code, id};
}

void SdkSession::Shutdown(void* deferred) {
  if (port_ctx_ != nullptr) {
    dispatcher_->ClosePortContext(port_ctx_);
    port_ctx_ = nullptr;
  }
  uint64_t req_id = dispatcher_->BeginRequest(deferred);
  abi_.shutdown(handle_, &OnFixedResult, new FixedRequest{dispatcher_, req_id});
}

uint64_t SdkSession::Subscribe(const std::string& module, const std::string& ticket,
                               void* callback_ref) {
  if (handle_ == nullptr) return 0;
  uint64_t sub_id = abi_.bridge_subscribe(handle_, module.c_str(), ticket.c_str(),
                                          &Dispatcher::OnEvent, dispatcher_);
  if (sub_id == 0) return 0;
  // Events can only be drained on this (JS) thread, so registering after the C call is race-free.
  dispatcher_->AddSubscription(sub_id, callback_ref);
  my_subs_[sub_id] = true;
  return sub_id;
}

void SdkSession::Unsubscribe(uint64_t sub_id) {
  auto it = my_subs_.find(sub_id);
  if (it == my_subs_.end()) return;  // unknown or already cancelled: idempotent no-op
  my_subs_.erase(it);
  if (handle_ != nullptr) abi_.unsubscribe(handle_, sub_id);
  dispatcher_->RemoveSubscription(sub_id);
}

int32_t SdkSession::VerifyLaunchTicket(const std::string& ticket, const std::string& app_id) {
  return abi_.verify_launch_ticket(handle_, ticket.c_str(), app_id.c_str());
}

int32_t SdkSession::CloseLaunchTicket(const std::string& ticket, const std::string& app_id) {
  return abi_.close_launch_ticket(handle_, ticket.c_str(), app_id.c_str());
}

std::optional<std::string> SdkSession::TicketOf(const std::string& app_id) {
  return TakeString(abi_.ticket_of(handle_, app_id.c_str()));
}

std::optional<std::string> SdkSession::ReadinessJson() {
  return TakeString(abi_.readiness_json(handle_));
}

void SdkSession::Destroy() {
  std::vector<uint64_t> subs;
  for (auto& entry : my_subs_) subs.push_back(entry.first);
  for (uint64_t id : subs) Unsubscribe(id);
  if (handle_ != nullptr) {
    abi_.free_handle(handle_);
    handle_ = nullptr;
    MP_NAPI_INFO("sdk freed");
  }
  if (port_ctx_ != nullptr) {
    dispatcher_->ClosePortContext(port_ctx_);
    port_ctx_ = nullptr;
  }
}

}  // namespace mp_napi
