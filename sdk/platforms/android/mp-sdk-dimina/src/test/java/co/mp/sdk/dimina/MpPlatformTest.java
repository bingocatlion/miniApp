package co.mp.sdk.dimina;

import static org.junit.Assert.assertEquals;

import java.util.List;
import java.util.Set;
import org.json.JSONArray;
import org.json.JSONObject;
import org.junit.Test;

public class MpPlatformTest {
    /** A legacy AAR advertises only the two unconditional host surfaces. */
    @Test
    public void shouldKeepOptionalModulesOffForLegacyReadiness() throws Exception {
        JSONObject readiness = new JSONObject().put("capabilities", new JSONArray(List.of("im", "p2p")));
        assertEquals(Set.of("MPAuth", "MPUpdate"), MpPlatform.extensionModules(readiness));
    }

    /** Filters registration using the native artifact, with application grants kept separate. */
    @Test
    public void shouldRegisterOnlyCompiledCatalogModules() throws Exception {
        JSONObject readiness = new JSONObject()
            .put("modules", new JSONArray(List.of("MPAuth", "MPUpdate", "MPIM", "unlisted")))
            .put("capabilities", new JSONArray(List.of("p2p", "file")));
        assertEquals(Set.of("MPAuth", "MPUpdate", "MPIM"), MpPlatform.extensionModules(readiness));
    }
}
