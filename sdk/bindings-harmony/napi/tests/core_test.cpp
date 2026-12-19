// Host tests of the NAPI core against a mock C ABI (f7 tasks 4.4-4.6).
#include <atomic>
#include <cstdlib>
#include <cstring>
#include <random>
#include <set>
#include <thread>

#include "test_support.h"

using mp_napi::CAbi;
using mp_napi::Dispatcher;
using mp_napi::SdkSession;
using mp_test::FakeHost;
using mp_test::FakeWaker;

namespace {

// ------------------------------------------------------------------------------------------
// Mock C ABI: answers from worker threads, can duplicate callbacks, records unsubscribes.
// ------------------------------------------------------------------------------------------
struct MockAbi {
  std::mutex mu;
  std::vector<std::thread> workers;
  std::map<uint64_t, std::pair<mp_event_cb, void*>> subs;
  uint64_t next_sub = 0;
  int unsubscribe_calls = 0;
  std::atomic<int> duplicate_next{0};
  mp_port_cb port_cb = nullptr;
  void* port_user = nullptr;

  void JoinAll() {
    std::vector<std::thread> ws;
    {
      std::lock_guard<std::mutex> l(mu);
      ws.swap(workers);
    }
    for (auto& w : ws) w.join();
  }
  void Spawn(std::function<void()> f) {
    std::lock_guard<std::mutex> l(mu);
    workers.emplace_back(std::move(f));
  }
  /// Emits an event through the C callback if the sub is still registered at the C level.
  void Emit(uint64_t sub_id, const std::string& json) {
    mp_event_cb cb = nullptr;
    void* user = nullptr;
    {
      std::lock_guard<std::mutex> l(mu);
      auto it = subs.find(sub_id);
      if (it == subs.end()) return;
      cb = it->second.first;
      user = it->second.second;
    }
    cb(sub_id, json.c_str(), user);
  }
};

MockAbi* g_mock = nullptr;
MpSdkHandle* const kFakeHandle = reinterpret_cast<MpSdkHandle*>(0x1);

char* Dup(const char* s) { return strdup(s); }

MpSdkHandle* MockCreate(const char* config, mp_port_cb ports, void* user, char** err) {
  if (std::strcmp(config, "bad") == 0) {
    if (err) *err = Dup(R"({"code":1001})");
    return nullptr;
  }
  if (err) *err = nullptr;
  g_mock->port_cb = ports;
  g_mock->port_user = user;
  return kFakeHandle;
}
void MockFree(MpSdkHandle*) {}
void MockInvoke(MpSdkHandle* h, uint64_t req_id, const char*, const char* event, const char*,
                const char*, mp_result_cb cb, void* user) {
  if (h == nullptr) {
    cb(req_id, 9010, R"({"code":9010})", user);
    return;
  }
  int dup = g_mock->duplicate_next.exchange(0);
  std::string ev = event;
  g_mock->Spawn([=] {
    static thread_local std::mt19937 rng(std::random_device{}());
    std::this_thread::sleep_for(std::chrono::microseconds(rng() % 2000));
    std::string json = "{\"req\":" + std::to_string(req_id) + "}";
    cb(req_id, 0, json.c_str(), user);
    if (dup) cb(req_id, 0, json.c_str(), user);  // a buggy kernel answering twice
  });
}
uint64_t MockSubscribe(MpSdkHandle*, const char*, const char* ticket, mp_event_cb cb, void* user) {
  if (std::strcmp(ticket, "bad") == 0) return 0;
  std::lock_guard<std::mutex> l(g_mock->mu);
  uint64_t id = ++g_mock->next_sub;
  g_mock->subs[id] = {cb, user};
  return id;
}
void MockUnsubscribe(MpSdkHandle*, uint64_t sub_id) {
  std::lock_guard<std::mutex> l(g_mock->mu);
  ++g_mock->unsubscribe_calls;
  g_mock->subs.erase(sub_id);
}
void MockPrepare(MpSdkHandle*, uint64_t req_id, const char*, mp_result_cb cb, void* user) {
  g_mock->Spawn([=] { cb(req_id, 0, R"({"allowed":true})", user); });
}
int32_t MockVerify(MpSdkHandle*, const char* t, const char*) {
  return std::strcmp(t, "ok") == 0 ? 0 : 1302;
}
char* MockTicketOf(MpSdkHandle*, const char* app) {
  return std::strcmp(app, "a") == 0 ? Dup("mplt_x") : nullptr;
}
char* MockReadiness(MpSdkHandle*) { return Dup(R"({"foundation":"ready"})"); }
void MockShutdown(MpSdkHandle*, mp_result_cb cb, void* user) {
  g_mock->Spawn([=] { cb(0, 0, "{}", user); });
}
void MockFreeString(char* s) { std::free(s); }

CAbi MockCAbi() {
  return CAbi{&MockCreate,   &MockFree,     &MockInvoke,    &MockSubscribe,
              &MockUnsubscribe, &MockPrepare, &MockVerify, &MockTicketOf,
              &MockReadiness, &MockShutdown, &MockFreeString,
              nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr};
}

/// Per-test fixture: dispatcher on this (JS) thread + session over the mock.
struct Fixture {
  MockAbi mock;
  FakeHost host;
  FakeWaker waker;
  Dispatcher dispatcher{&host, &waker, std::this_thread::get_id(), std::chrono::milliseconds(300)};
  SdkSession session{MockCAbi(), &dispatcher};
  Fixture() { g_mock = &mock; }
  ~Fixture() {
    mock.JoinAll();
    session.Destroy();
    g_mock = nullptr;
  }
  void* Deferred(int i) { return reinterpret_cast<void*>(static_cast<uintptr_t>(0x1000 + i)); }
  size_t SettleCount(void* d) {
    std::lock_guard<std::mutex> l(host.mu);
    auto it = host.settles.find(d);
    return it == host.settles.end() ? 0 : it->second.size();
  }
  size_t TotalSettles() {
    std::lock_guard<std::mutex> l(host.mu);
    size_t n = 0;
    for (auto& e : host.settles) n += e.second.size();
    return n;
  }
};

}  // namespace

// ---------------------------------------------------------------------------------------------

MP_TEST(each_req_id_is_settled_exactly_once_even_if_the_kernel_answers_twice) {
  Fixture f;
  EXPECT_TRUE(f.session.Create("{}", nullptr, nullptr));
  f.mock.duplicate_next = 1;
  f.session.BridgeInvoke(f.Deferred(1), "MPAuth", "MPAuth.__hello", "{}", std::nullopt);
  f.mock.JoinAll();
  f.waker.RunUntil(f.dispatcher, [&] { return f.dispatcher.Stats().dropped_results == 1; });
  f.dispatcher.Drain();
  EXPECT_EQ(f.SettleCount(f.Deferred(1)), 1u);
  EXPECT_EQ(f.dispatcher.Stats().dropped_results, 1u);
  EXPECT_EQ(f.dispatcher.PendingRequests(), 0u);
}

MP_TEST(hundred_concurrent_requests_lose_nothing) {
  Fixture f;
  EXPECT_TRUE(f.session.Create("{}", nullptr, nullptr));
  for (int i = 0; i < 100; ++i) {
    f.session.BridgeInvoke(f.Deferred(i), "MPAuth", "MPAuth.__hello", "{}", std::string("a"));
  }
  EXPECT_EQ(f.dispatcher.PendingRequests(), 100u);
  EXPECT_TRUE(f.waker.RunUntil(f.dispatcher, [&] { return f.TotalSettles() == 100; }));
  f.mock.JoinAll();
  f.dispatcher.Drain();
  for (int i = 0; i < 100; ++i) EXPECT_EQ(f.SettleCount(f.Deferred(i)), 1u);
  EXPECT_EQ(f.dispatcher.PendingRequests(), 0u);
  EXPECT_EQ(f.dispatcher.Stats().settled, 100u);
  EXPECT_TRUE(f.waker.wakes >= 1 && f.waker.wakes <= 100);  // wakes are coalesced
}

MP_TEST(null_handle_requests_are_still_settled) {
  Fixture f;  // no Create: handle is null, the C ABI answers 9010 synchronously
  f.session.BridgeInvoke(f.Deferred(7), "MPAuth", "MPAuth.__hello", "{}", std::nullopt);
  f.dispatcher.Drain();
  EXPECT_EQ(f.SettleCount(f.Deferred(7)), 1u);
  EXPECT_EQ(f.host.settles[f.Deferred(7)][0].first, 9010);
}

MP_TEST(prepare_launch_and_shutdown_map_back_to_their_req_ids) {
  Fixture f;
  EXPECT_TRUE(f.session.Create("{}", nullptr, nullptr));
  f.session.PrepareLaunch(f.Deferred(1), "mp_app_a");
  f.session.Shutdown(f.Deferred(2));
  EXPECT_TRUE(f.waker.RunUntil(f.dispatcher, [&] { return f.TotalSettles() == 2; }));
  EXPECT_EQ(f.SettleCount(f.Deferred(1)), 1u);
  EXPECT_EQ(f.SettleCount(f.Deferred(2)), 1u);
  EXPECT_EQ(f.host.settles[f.Deferred(2)][0].second, std::string("{}"));
}

MP_TEST(create_failure_returns_the_c_error_body) {
  Fixture f;
  std::string err;
  EXPECT_TRUE(!f.session.Create("bad", nullptr, &err));
  EXPECT_EQ(err, std::string(R"({"code":1001})"));
  EXPECT_TRUE(!f.session.Alive());
}

MP_TEST(sync_helpers_free_returned_strings) {
  Fixture f;
  EXPECT_TRUE(f.session.Create("{}", nullptr, nullptr));
  EXPECT_EQ(f.session.VerifyLaunchTicket("ok", "a"), 0);
  EXPECT_EQ(f.session.VerifyLaunchTicket("no", "a"), 1302);
  EXPECT_EQ(f.session.TicketOf("a").value_or(""), std::string("mplt_x"));
  EXPECT_TRUE(!f.session.TicketOf("b").has_value());
  EXPECT_TRUE(f.session.ReadinessJson().has_value());
}

MP_TEST(repeated_unsubscribe_is_a_no_op) {
  Fixture f;
  EXPECT_TRUE(f.session.Create("{}", nullptr, nullptr));
  void* ref = reinterpret_cast<void*>(0xA1);
  uint64_t sub = f.session.Subscribe("MPUpdate", "mplt_x", ref);
  EXPECT_TRUE(sub != 0);
  f.session.Unsubscribe(sub);
  f.session.Unsubscribe(sub);
  f.session.Unsubscribe(sub);
  f.session.Unsubscribe(999);
  EXPECT_EQ(f.mock.unsubscribe_calls, 1);
  EXPECT_EQ(f.host.released[ref], 1);
  EXPECT_EQ(f.dispatcher.LiveSubscriptions(), 0u);
}

MP_TEST(failed_subscribe_returns_zero_and_keeps_ref_with_caller) {
  Fixture f;
  EXPECT_TRUE(f.session.Create("{}", nullptr, nullptr));
  void* ref = reinterpret_cast<void*>(0xA2);
  EXPECT_EQ(f.session.Subscribe("MPUpdate", "bad", ref), 0u);
  EXPECT_EQ(f.host.released.count(ref), 0u);
}

MP_TEST(no_events_after_unsubscribe) {
  Fixture f;
  EXPECT_TRUE(f.session.Create("{}", nullptr, nullptr));
  void* ref = reinterpret_cast<void*>(0xB1);
  uint64_t sub = f.session.Subscribe("MPUpdate", "mplt_x", ref);
  f.mock.Emit(sub, R"({"seq":1})");
  f.dispatcher.Drain();
  EXPECT_EQ(f.host.deliveries.size(), 1u);
  // Events already queued (emitted on an SDK thread) but not yet drained...
  std::thread t([&] { f.mock.Emit(sub, R"({"seq":2})"); });
  t.join();
  f.session.Unsubscribe(sub);  // ...are dropped once the JS side unsubscribed.
  f.mock.Emit(sub, R"({"seq":3})");  // C level no longer delivers either
  f.dispatcher.Drain();
  EXPECT_EQ(f.host.deliveries.size(), 1u);
  EXPECT_EQ(f.dispatcher.Stats().dropped_events, 1u);
}

MP_TEST(bd04_port_on_js_thread_returns_9030_without_waiting) {
  Fixture f;
  void* handler = reinterpret_cast<void*>(0xC1);
  EXPECT_TRUE(f.session.Create("{}", handler, nullptr));
  char* resp = nullptr;
  auto start = std::chrono::steady_clock::now();
  int32_t rc = f.mock.port_cb("secure_storage.get", "{}", &resp, f.mock.port_user);
  auto took = std::chrono::steady_clock::now() - start;
  EXPECT_EQ(rc, 9030);
  EXPECT_TRUE(resp == nullptr);
  EXPECT_TRUE(took < std::chrono::milliseconds(50));  // no wait (port timeout is 300 ms)
  EXPECT_EQ(f.waker.blocking_wakes, 0);
  EXPECT_TRUE(f.host.port_calls.empty());
  EXPECT_EQ(f.dispatcher.Stats().port_thread_violations, 1u);
}

MP_TEST(bd04_port_on_sdk_thread_blocks_until_js_answers) {
  Fixture f;
  void* handler = reinterpret_cast<void*>(0xC2);
  EXPECT_TRUE(f.session.Create("{}", handler, nullptr));
  std::atomic<int32_t> rc{-1};
  std::string got;
  std::thread sdk([&] {
    char* resp = nullptr;
    rc = f.mock.port_cb("secure_storage.get", R"({"ns":"device"})", &resp, f.mock.port_user);
    if (resp) {
      got = resp;
      std::free(resp);  // the Rust side frees with free()
    }
  });
  EXPECT_TRUE(f.waker.RunUntil(f.dispatcher, [&] { return rc.load() != -1; }));
  sdk.join();
  EXPECT_EQ(rc.load(), 0);
  EXPECT_EQ(got, std::string(R"({"value_b64":"eA"})"));
  EXPECT_EQ(f.host.port_calls.size(), 1u);
  EXPECT_TRUE(f.host.port_calls[0].handler == handler);
  EXPECT_EQ(f.waker.blocking_wakes, 1);
}

MP_TEST(port_wait_times_out_with_9002_when_js_never_drains) {
  Fixture f;
  EXPECT_TRUE(f.session.Create("{}", reinterpret_cast<void*>(0xC3), nullptr));
  int32_t rc = -1;
  std::thread sdk([&] {
    char* resp = nullptr;
    rc = f.mock.port_cb("secure_storage.put", "{}", &resp, f.mock.port_user);
  });
  sdk.join();
  EXPECT_EQ(rc, 9002);
  f.dispatcher.Drain();  // late answer goes to an abandoned promise: no crash
}

MP_TEST(shutdown_releases_an_inflight_async_port_and_ignores_its_late_reply) {
  Fixture f;
  void* handler = reinterpret_cast<void*>(0xC6);
  EXPECT_TRUE(f.session.Create("{}", handler, nullptr));
  int32_t rc = -1;
  char* response = nullptr;
  std::thread sdk([&] {
    rc = f.mock.port_cb("device.sign", "{}", &response, f.mock.port_user);
  });
  const bool started = f.waker.RunUntil(f.dispatcher, [&] { return bool(f.host.sign_reply); });
  EXPECT_TRUE(started);
  f.session.Shutdown(f.Deferred(17));
  sdk.join();
  EXPECT_EQ(rc, 9010);
  EXPECT_TRUE(response == nullptr);
  if (started) {
    f.host.sign_reply({mp_napi::kOk, R"({"signature_b64":"late"})"});
    f.host.sign_reply({mp_napi::kGeneral, std::nullopt});
  }
  f.session.Destroy();
  EXPECT_EQ(f.host.released[handler], 1);
}

MP_TEST(dispatched_async_port_preserves_timeout_and_ignores_settlement_afterward) {
  Fixture f;
  EXPECT_TRUE(f.session.Create("{}", reinterpret_cast<void*>(0xC7), nullptr));
  int32_t rc = -1;
  char* response = nullptr;
  std::thread sdk([&] {
    rc = f.mock.port_cb("device.sign", "{}", &response, f.mock.port_user);
  });
  const bool started = f.waker.RunUntil(f.dispatcher, [&] { return bool(f.host.sign_reply); });
  EXPECT_TRUE(started);
  sdk.join();
  EXPECT_EQ(rc, 9002);
  EXPECT_TRUE(response == nullptr);
  if (started) f.host.sign_reply({mp_napi::kOk, "late"});
}

MP_TEST(port_after_destroy_answers_9010_and_handler_ref_is_released_once) {
  Fixture f;
  void* handler = reinterpret_cast<void*>(0xC4);
  EXPECT_TRUE(f.session.Create("{}", handler, nullptr));
  mp_port_cb cb = f.mock.port_cb;
  void* user = f.mock.port_user;
  f.session.Destroy();
  f.session.Destroy();
  EXPECT_EQ(f.host.released[handler], 1);
  int32_t rc = -1;
  std::thread sdk([&] {
    char* resp = nullptr;
    rc = cb("secure_storage.get", "{}", &resp, user);
  });
  f.waker.RunUntil(f.dispatcher, [&] { return rc != -1; });
  sdk.join();
  EXPECT_EQ(rc, 9010);
}

MP_TEST(close_fails_waiting_ports_and_releases_refs) {
  Fixture f;
  void* handler = reinterpret_cast<void*>(0xC5);
  void* ref = reinterpret_cast<void*>(0xB2);
  EXPECT_TRUE(f.session.Create("{}", handler, nullptr));
  f.session.Subscribe("MPUpdate", "mplt_x", ref);
  std::atomic<int32_t> rc{-1};
  std::thread sdk([&] {
    char* resp = nullptr;
    rc = f.mock.port_cb("secure_storage.get", "{}", &resp, f.mock.port_user);
  });
  {
    std::unique_lock<std::mutex> l(f.waker.mu);
    f.waker.cv.wait_for(l, std::chrono::seconds(5), [&] { return f.waker.blocking_wakes > 0; });
  }
  f.dispatcher.Close();
  sdk.join();
  EXPECT_EQ(rc.load(), 9010);
  EXPECT_EQ(f.host.released[ref], 1);
  EXPECT_EQ(f.host.released[handler], 1);
  // Results after close are ignored.
  Dispatcher::OnResult(1, 0, "{}", &f.dispatcher);
  EXPECT_EQ(f.dispatcher.Drain(), 0u);
}
