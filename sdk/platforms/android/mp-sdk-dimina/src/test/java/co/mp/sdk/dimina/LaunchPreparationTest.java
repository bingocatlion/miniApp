package co.mp.sdk.dimina;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertThrows;

import co.mp.sdk.FfiConverterTypeLaunchCheckError;
import co.mp.sdk.LaunchCheckException;
import co.mp.sdk.LaunchPlan;
import co.mp.sdk.PlatformRequestFailure;
import co.mp.sdk.SdkException;
import com.didi.dimina.bean.MiniProgram;
import java.nio.ByteBuffer;
import org.junit.Test;

public class LaunchPreparationTest {
    private static final String APP_ID = "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ";
    private static final String TICKET = "mplt_" + "a".repeat(43);
    private static final String MANIFEST = "http://127.0.0.1/v1/dist/apps/" + APP_ID + "/manifest?mt=opaque&lang=zh-CN";
    private static final LaunchPlan ALLOWED = new LaunchPlan(true, APP_ID, null, null,
        TICKET, MANIFEST, "pages/index", false, 12L);

    /** Uses the approved canonical ID, entry and untouched manifest URL on a cold launch. */
    @Test
    public void shouldKeepTheTicketOnlyInTheMiniProgramPath() {
        MiniProgram app = LaunchPreparation.toProgram(ALLOWED, "Fixture", 1007, null);
        assertEquals(APP_ID, app.getAppId());
        assertEquals("pages/index?__mpt=" + TICKET, app.getPath());
        assertEquals(MANIFEST, app.getUpdateManifestUrl());
        assertEquals(1007, app.getScene());
        assertEquals(12, app.getVersionCode());
    }

    /** An opted-in worker receives the validated canonical identity and Android transport. */
    @Test
    public void shouldIncludeCanonicalContextForTheAndroidBridge() {
        MiniProgram app = LaunchPreparation.toProgram(ALLOWED, "Fixture", 1001, null, true);
        assertEquals("pages/index?__mpt=" + TICKET + "&__mpa=" + APP_ID + "&__mpTransport=dimina-android", app.getPath());
        assertEquals(MANIFEST, app.getUpdateManifestUrl());
    }

    /** Accepts a host entry within the approved app without accepting an extra query. */
    @Test
    public void shouldRejectEntriesThatCanReplaceTheTicket() {
        assertEquals("pages/detail?__mpt=" + TICKET,
            LaunchPreparation.toProgram(ALLOWED, "Fixture", 1001, "pages/detail").getPath());
        assertThrows(IllegalArgumentException.class,
            () -> LaunchPreparation.toProgram(ALLOWED, "Fixture", 1001, "pages/detail?__mpt=other"));
        assertThrows(IllegalArgumentException.class,
            () -> LaunchPreparation.toProgram(ALLOWED, "Fixture", 1001, "pages/../detail"));
    }

    /** Reads the 9001 variant from the generated binding's wire layout. */
    @Test
    public void shouldKeepOfflineNoDecisionCodeInTheHostCallback() {
        ByteBuffer wire = ByteBuffer.allocate(8).putInt(1).putInt(9001);
        wire.flip();
        LaunchCheckException error = FfiConverterTypeLaunchCheckError.INSTANCE.read(wire);
        MpPlatform.LaunchFailure result = LaunchPreparation.checkFailure(error);
        assertEquals(9001, result.code);
        assertEquals("launch_offline_no_cache", result.reason);
        assertNull(result.action);
        assertNull(result.packageRemoved);
    }

    /** Uses the reported code rather than parsing text from an SDK error. */
    @Test
    public void shouldDistinguishOtherPlatformCodesFromSdkFailures() {
        MpPlatform.LaunchFailure platform = LaunchPreparation.checkFailure(new LaunchCheckException.Platform(3400));
        assertEquals(3400, platform.code);
        assertEquals("launch_check_failed", platform.reason);
        PlatformRequestFailure details = new PlatformRequestFailure(
            1000, "error.general", "backend returned 9001", null, false, null, "R0");
        MpPlatform.LaunchFailure local = LaunchPreparation.checkFailure(
            new LaunchCheckException.Sdk(new SdkException.ApiException(details)));
        assertEquals(1000, local.code);
        assertEquals("launch_check_failed", local.reason);
    }
}
