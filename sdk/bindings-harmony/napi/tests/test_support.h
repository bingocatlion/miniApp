// Minimal test harness + fake JS host / waker shared by the host C++ tests.
// The "JS thread" is the test's main thread: it drains whenever the waker fired.
#ifndef MP_NAPI_TEST_SUPPORT_H
#define MP_NAPI_TEST_SUPPORT_H

#include <chrono>
#include <condition_variable>
#include <cstdio>
#include <functional>
#include <map>
#include <mutex>
#include <string>
#include <vector>

#include "core/mp_napi_core.h"

namespace mp_test {

struct TestCase {
  const char* name;
  void (*fn)();
};
std::vector<TestCase>& Registry();
extern int g_failures;

#define MP_TEST(name)                                                   \
  static void name();                                                   \
  static const bool name##_registered = [] {                            \
    mp_test::Registry().push_back({#name, &name});                      \
    return true;                                                        \
  }();                                                                  \
  static void name()

#define EXPECT_TRUE(cond)                                                          \
  do {                                                                             \
    if (!(cond)) {                                                                 \
      std::fprintf(stderr, "  FAILED %s:%d: %s\n", __FILE__, __LINE__, #cond);     \
      ++mp_test::g_failures;                                                       \
    }                                                                              \
  } while (0)
#define EXPECT_EQ(a, b) EXPECT_TRUE((a) == (b))

int RunAll();

/// Fake JS side: records settles / deliveries / releases, answers Port calls.
class FakeHost : public mp_napi::JsHost {
 public:
  void Settle(void* deferred, int32_t code, const std::string& json) override {
    std::lock_guard<std::mutex> l(mu);
    settles[deferred].push_back({code, json});
  }
  void Deliver(void* ref, uint64_t sub_id, const std::string& json) override {
    std::lock_guard<std::mutex> l(mu);
    deliveries.push_back({ref, sub_id, json});
  }
  void ReleaseCallback(void* ref) override {
    std::lock_guard<std::mutex> l(mu);
    released[ref] += 1;
  }
  void CallPort(void* handler, const std::string& port, const std::string& req,
                mp_napi::PortCompletion complete) override {
    std::lock_guard<std::mutex> l(mu);
    port_calls.push_back({handler, port, req});
    if (port == "secure_storage.get") {
      complete({mp_napi::kOk, R"({"value_b64":"eA"})"});
    } else if (port == "device.sign") {
      sign_reply = std::move(complete);
    } else {
      complete({mp_napi::kOk, std::nullopt});
    }
  }
  struct Delivery {
    void* ref;
    uint64_t sub_id;
    std::string json;
  };
  struct PortCall {
    void* handler;
    std::string port;
    std::string req;
  };
  std::mutex mu;
  std::map<void*, std::vector<std::pair<int32_t, std::string>>> settles;
  std::vector<Delivery> deliveries;
  std::map<void*, int> released;
  std::vector<PortCall> port_calls;
  mp_napi::PortCompletion sign_reply;
};

/// Fake threadsafe function: counts wakes and lets the JS loop wait for one.
class FakeWaker : public mp_napi::Waker {
 public:
  bool Wake(bool blocking) override {
    std::lock_guard<std::mutex> l(mu);
    ++wakes;
    if (blocking) ++blocking_wakes;
    cv.notify_all();
    return true;
  }
  /// JS loop: drains until pred() or timeout. Returns pred().
  bool RunUntil(mp_napi::Dispatcher& d, const std::function<bool()>& pred,
                std::chrono::milliseconds timeout = std::chrono::seconds(10)) {
    auto deadline = std::chrono::steady_clock::now() + timeout;
    while (!pred()) {
      {
        std::unique_lock<std::mutex> l(mu);
        cv.wait_until(l, std::min(deadline, std::chrono::steady_clock::now() +
                                                std::chrono::milliseconds(20)));
      }
      d.Drain();
      if (std::chrono::steady_clock::now() > deadline) return pred();
    }
    return true;
  }
  std::mutex mu;
  std::condition_variable cv;
  int wakes = 0;
  int blocking_wakes = 0;
};

}  // namespace mp_test

#endif  // MP_NAPI_TEST_SUPPORT_H
