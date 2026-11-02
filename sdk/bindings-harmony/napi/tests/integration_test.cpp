// Host integration test: NAPI core over the real Rust C ABI (libmp_sdk_harmony.a, mock kernel).
// Run under ASan this covers string ownership across the boundary (free_string / malloc+free).
#include <atomic>
#include <cstdlib>
#include <string>
#include <thread>

#include "test_support.h"

using mp_napi::Dispatcher;
using mp_napi::SdkSession;
using mp_test::FakeHost;
using mp_test::FakeWaker;

namespace {

const char* kConfig =
    R"({"base_url":"https://dist.example","host_key":"hk_test","modules":["MPAuth","MPUpdate"]})";

/// Extracts a string field value from flat JSON (enough for the ticket in a LaunchPlan).
std::string Field(const std::string& json, const std::string& key) {
  std::string needle = "\"" + key + "\":\"";
  size_t p = json.find(needle);
  if (p == std::string::npos) return "";
  p += needle.size();
  return json.substr(p, json.find('"', p) - p);
}

struct RealFixture {
  FakeHost host;
  FakeWaker waker;
  Dispatcher dispatcher{&host, &waker, std::this_thread::get_id()};
  SdkSession session{mp_napi::RealCAbi(), &dispatcher};
  void* D(int i) { return reinterpret_cast<void*>(static_cast<uintptr_t>(0x2000 + i)); }
  std::pair<int32_t, std::string> Await(void* d) {
    waker.RunUntil(dispatcher, [&] {
      std::lock_guard<std::mutex> l(host.mu);
      return host.settles.count(d) > 0;
    });
    std::lock_guard<std::mutex> l(host.mu);
    return host.settles[d].at(0);
  }
  std::string Launch(const std::string& app) {
    session.PrepareLaunch(D(900), app);
    auto r = Await(D(900));
    host.settles.erase(D(900));
    return Field(r.second, "ticket");
  }
  std::string Data(const std::string& app, const std::string& ticket, const std::string& extra = "") {
    return R"({"__mp":{"v":1,"appId":")" + app + R"(","ticket":")" + ticket + R"(","rid":"r1"})" +
           extra + "}";
  }
};

}  // namespace

MP_TEST(real_create_failure_and_success) {
  RealFixture f;
  std::string err;
  EXPECT_TRUE(!f.session.Create(R"({"host_key":"hk"})", nullptr, &err));
  EXPECT_TRUE(err.find("\"code\":1001") != std::string::npos);
  EXPECT_TRUE(f.session.Create(kConfig, nullptr, nullptr));
  EXPECT_TRUE(f.session.ReadinessJson().value_or("").find("\"foundation\":\"ready\"") !=
              std::string::npos);
}

MP_TEST(real_prepare_launch_uses_port_on_sdk_thread_then_hello) {
  RealFixture f;
  EXPECT_TRUE(f.session.Create(kConfig, reinterpret_cast<void*>(0xD1), nullptr));
  std::string ticket = f.Launch("mp_app_a");
  EXPECT_TRUE(ticket.rfind("mplt_", 0) == 0);
  EXPECT_EQ(f.host.port_calls.size(), 1u);  // get answered with a value -> no put
  EXPECT_EQ(f.dispatcher.Stats().port_thread_violations, 0u);
  EXPECT_EQ(f.session.TicketOf("mp_app_a").value_or(""), ticket);
  EXPECT_EQ(f.session.VerifyLaunchTicket(ticket, "mp_app_a"), 0);
  EXPECT_EQ(f.session.VerifyLaunchTicket(ticket, "mp_app_b"), 1302);

  f.session.BridgeInvoke(f.D(1), "MPAuth", "MPAuth.__hello", f.Data("mp_app_a", ticket),
                         std::string("mp_app_a"));
  auto ok = f.Await(f.D(1));
  EXPECT_EQ(ok.first, 0);
  EXPECT_TRUE(ok.second.find("\"bridge_version\":1") != std::string::npos);

  f.session.BridgeInvoke(f.D(2), "MPAuth", "MPAuth.__hello", f.Data("mp_app_a", ticket),
                         std::string("mp_app_b"));
  auto bad = f.Await(f.D(2));
  EXPECT_EQ(bad.first, 1302);
  EXPECT_TRUE(bad.second.find("ticket_mismatch") != std::string::npos);
}

MP_TEST(real_hundred_concurrent_invokes) {
  RealFixture f;
  EXPECT_TRUE(f.session.Create(kConfig, nullptr, nullptr));
  std::string ticket = f.Launch("mp_app_a");
  for (int i = 0; i < 100; ++i) {
    f.session.BridgeInvoke(f.D(i), "MPAuth", "MPAuth.__hello", f.Data("mp_app_a", ticket),
                           std::nullopt);
  }
  EXPECT_TRUE(f.waker.RunUntil(f.dispatcher, [&] {
    std::lock_guard<std::mutex> l(f.host.mu);
    return f.host.settles.size() == 100;
  }));
  for (int i = 0; i < 100; ++i) EXPECT_EQ(f.host.settles[f.D(i)].size(), 1u);
  EXPECT_EQ(f.dispatcher.PendingRequests(), 0u);
}

MP_TEST(real_subscription_events_stop_after_unsubscribe) {
  RealFixture f;
  EXPECT_TRUE(f.session.Create(kConfig, nullptr, nullptr));
  std::string ticket = f.Launch("mp_app_a");
  void* ref = reinterpret_cast<void*>(0xE1);
  uint64_t sub = f.session.Subscribe("MPUpdate", ticket, ref);
  EXPECT_TRUE(sub != 0);
  f.session.BridgeInvoke(f.D(1), "MPUpdate", "MPUpdate.watch", f.Data("mp_app_a", ticket),
                         std::nullopt);
  EXPECT_EQ(f.Await(f.D(1)).first, 0);
  std::string track = f.Data("mp_app_a", ticket, R"(,"events":[{"type":"x","ts":1}])");
  f.session.BridgeInvoke(f.D(2), "MPUpdate", "MPUpdate.track", track, std::nullopt);
  EXPECT_EQ(f.Await(f.D(2)).first, 0);
  f.dispatcher.Drain();
  EXPECT_EQ(f.host.deliveries.size(), 1u);
  f.session.Unsubscribe(sub);
  f.session.Unsubscribe(sub);
  f.session.BridgeInvoke(f.D(3), "MPUpdate", "MPUpdate.track", track, std::nullopt);
  EXPECT_EQ(f.Await(f.D(3)).first, 0);
  f.dispatcher.Drain();
  EXPECT_EQ(f.host.deliveries.size(), 1u);
  EXPECT_EQ(f.host.released[ref], 1);
}

MP_TEST(real_shutdown_then_calls_fail_with_9010) {
  RealFixture f;
  EXPECT_TRUE(f.session.Create(kConfig, nullptr, nullptr));
  f.session.Shutdown(f.D(1));
  EXPECT_EQ(f.Await(f.D(1)).first, 0);
  f.session.PrepareLaunch(f.D(2), "mp_app_a");
  EXPECT_EQ(f.Await(f.D(2)).first, 9010);
}
