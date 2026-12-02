package co.mp.demo.android

import android.content.Intent
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.By
import androidx.test.uiautomator.UiDevice
import androidx.test.uiautomator.Until
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class SampleLaunchTest {
    /** Boots the bundled Dimina ZIP and waits for its actual WeUI homepage content. */
    @Test
    fun shouldShowBundledSampleHomepageWhenOpened() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        val device = UiDevice.getInstance(instrumentation)
        instrumentation.startActivitySync(
            Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK),
        )
        instrumentation.waitForIdleSync()
        val launch = device.wait(Until.findObject(By.text("启动示例小程序")), 5_000)
        assertNotNull("Host launch button is visible", launch)
        launch.click()
        assertTrue(
            "Dimina rendered the WeUI homepage",
            device.wait(Until.hasObject(By.textStartsWith("WeUI 是一套")), 20_000),
        )
    }
}
