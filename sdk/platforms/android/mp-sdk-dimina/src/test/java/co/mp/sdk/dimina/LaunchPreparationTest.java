package co.mp.sdk.dimina;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertThrows;

import co.mp.sdk.LaunchPlan;
import com.didi.dimina.bean.MiniProgram;
import org.junit.Test;

public class LaunchPreparationTest {
    private static final String TICKET = "mplt_" + "a".repeat(43);
    private static final String MANIFEST = "http://127.0.0.1/v1/dist/apps/canonical/manifest?mt=opaque&lang=zh-CN";
    private static final LaunchPlan ALLOWED = new LaunchPlan(true, "canonical", null, null,
        TICKET, MANIFEST, "pages/index", false, 12L);

    /** Uses the approved canonical ID, entry and untouched manifest URL on a cold launch. */
    @Test
    public void shouldKeepTheTicketOnlyInTheMiniProgramPath() {
        MiniProgram app = LaunchPreparation.toProgram(ALLOWED, "Fixture", 1007, null);
        assertEquals("canonical", app.getAppId());
        assertEquals("pages/index?__mpt=" + TICKET, app.getPath());
        assertEquals(MANIFEST, app.getUpdateManifestUrl());
        assertEquals(1007, app.getScene());
        assertEquals(12, app.getVersionCode());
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
}
