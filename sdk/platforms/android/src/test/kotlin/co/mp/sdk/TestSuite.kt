package co.mp.sdk

import org.junit.runner.RunWith
import org.junit.runners.Suite

/**
 * Test Suite for Owl SDK Android Unit Tests
 * 
 * This suite runs all unit tests for the Android SDK bindings.
 * Tests Requirements 10.2, 10.6:
 * - Comprehensive unit test coverage
 * - Callback mechanism testing
 * - Error handling verification
 */
@RunWith(Suite::class)
@Suite.SuiteClasses(
    MpSdkUnitTest::class,
    CallbackMechanismTest::class,
    ErrorHandlingTest::class,
    co.mp.sdk.examples.ExamplesTest::class
)
class MpSdkTestSuite