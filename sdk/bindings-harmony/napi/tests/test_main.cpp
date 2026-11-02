// Test runner for the host C++ tests.
#include <cstdio>

#include "test_support.h"

namespace mp_test {

std::vector<TestCase>& Registry() {
  static std::vector<TestCase> registry;
  return registry;
}

int g_failures = 0;

int RunAll() {
  int failed_tests = 0;
  for (const TestCase& t : Registry()) {
    int before = g_failures;
    t.fn();
    bool ok = g_failures == before;
    if (!ok) ++failed_tests;
    std::printf("[%s] %s\n", ok ? "  OK  " : "FAILED", t.name);
  }
  std::printf("%zu tests, %d failed\n", Registry().size(), failed_tests);
  return failed_tests == 0 ? 0 : 1;
}

}  // namespace mp_test

int main() { return mp_test::RunAll(); }
