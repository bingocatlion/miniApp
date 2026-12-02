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
import java.io.File

@RunWith(AndroidJUnit4::class)
class HostImEntryTest {
    /** Shows setup instructions when the test installation has no local host profile. */
    @Test
    fun shouldShowConfigurationRequiredWhenHostProfileIsMissing() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        check(!File(context.filesDir, "im-host.json").exists()) { "Use an unprovisioned demo installation" }
        val device = UiDevice.getInstance(instrumentation)
        instrumentation.startActivitySync(
            Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK),
        )
        instrumentation.waitForIdleSync()
        val entry = device.wait(Until.findObject(By.text("宿主内 IM")), 5_000)
        assertNotNull("The sample host offers a private chat screen", entry)
        entry.click()
        assertTrue(
            "The screen explains how to supply the local host profile",
            device.wait(Until.hasObject(By.text("请配置本机 IM 宿主")), 5_000),
        )
    }
}
