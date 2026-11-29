package co.mp.sdk

import org.junit.runner.RunWith
import org.junit.runners.Suite

/**
 * Instrumentation Test Suite for Owl SDK Android
 * 
 * This suite runs all Android instrumentation tests for the SDK.
 * Tests Requirements 10.2, 10.6:
 * - Android-specific functionality testing
 * - Real device/emulator testing
 * - UI thread callback testing
 * - Performance testing on Android
 */
@RunWith(Suite::class)
@Suite.SuiteClasses(
    MpSdkInstrumentationTest::class,
    CallbackInstrumentationTest::class,
    MessagingInstrumentationTest::class,
    KeystoreSecureStorageTest::class
)
class MpSdkInstrumentationTestSuite
