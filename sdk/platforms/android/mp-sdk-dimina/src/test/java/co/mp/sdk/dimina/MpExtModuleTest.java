package co.mp.sdk.dimina;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.fail;

import co.mp.sdk.BridgeCallException;
import com.didi.dimina.api.ext.ExtCallback;
import java.util.ArrayDeque;
import org.json.JSONObject;
import org.junit.Test;

public class MpExtModuleTest {
    /** The adapter schedules work away from its caller and returns through the main executor. */
    @Test
    public void shouldDispatchOffThreadAndPostCompletionToMain() throws Exception {
        ArrayDeque<Runnable> worker = new ArrayDeque<>();
        ArrayDeque<Runnable> main = new ArrayDeque<>();
        RecordingCallback callback = new RecordingCallback();
        MpExtModule module = new MpExtModule("MPAuth", worker::add, main::add,
            (surface, event, data, caller, result) -> {
                assertEquals("MPAuth", surface);
                assertEquals("MPAuth.__hello", event);
                assertEquals("fixture-app", caller);
                result.finish("{\"bridge_version\":1}", null);
            });
        module.invoke("fixture-app", "MPAuth.__hello", new JSONObject(), callback);
        assertEquals(1, worker.size());
        assertEquals(0, main.size());
        assertNull(callback.success);
        worker.remove().run();
        assertEquals(1, main.size());
        assertNull(callback.success);
        main.remove().run();
        assertEquals(1, callback.success.getInt("bridge_version"));
    }

    /** The global extension hook never treats appId or ticket data as platform authority. */
    @Test
    public void shouldRejectCallsWithoutTrustedPlatformContext() throws Exception {
        ArrayDeque<Runnable> main = new ArrayDeque<>();
        RecordingCallback callback = new RecordingCallback();
        MpExtModule module = new MpExtModule("MPAuth", task -> fail("untrusted request reached worker"), main::add,
            (surface, event, data, caller, result) -> fail("untrusted request reached Rust"));
        JSONObject body = new JSONObject("{\"__mp\":{\"appId\":\"other-app\",\"ticket\":\"fixture-ticket\"}}");
        assertNull(module.handle("MPAuth.__hello", body, callback));
        assertNull(callback.failure);
        main.remove().run();
        assertEquals(1302, callback.failure.getInt("errCode"));
        assertEquals("ticket_mismatch", callback.failure.getJSONObject("details").getString("reason"));
    }

    /** Preserves failure envelopes without displaying the raw native exception message. */
    @Test
    public void shouldPostNativeFailureThroughFailCallback() throws Exception {
        ArrayDeque<Runnable> main = new ArrayDeque<>();
        RecordingCallback callback = new RecordingCallback();
        MpExtModule module = new MpExtModule("MPAuth", Runnable::run, main::add,
            (surface, event, data, caller, result) -> result.finish(null,
                new Exception("{\"code\":1302,\"errCode\":1302,\"errMsg\":\"MPAuth.__hello:fail ticket mismatch\"}")));
        module.invoke("fixture-app", "MPAuth.__hello", new JSONObject(), callback);
        assertNull(callback.failure);
        main.remove().run();
        assertEquals(1302, callback.failure.getInt("errCode"));
        assertNull(callback.success);
    }

    /** Forwards the wire payload carried by the generated native exception. */
    @Test
    public void shouldPreserveTypedBridgeFailureDetails() throws Exception {
        ArrayDeque<Runnable> main = new ArrayDeque<>();
        RecordingCallback callback = new RecordingCallback();
        String body = "{\"code\":1302,\"errCode\":1302,\"errMsg\":\"MPAuth.__hello:fail ticket mismatch\","
            + "\"error_key\":\"error.tenant.access_denied\",\"request_id\":\"fixture-request\","
            + "\"retryable\":false,\"details\":{\"reason\":\"ticket_mismatch\"}}";
        MpExtModule module = new MpExtModule("MPAuth", Runnable::run, main::add,
            (surface, event, data, caller, result) ->
                result.finish(null, new BridgeCallException.Rejected(body)));
        module.invoke("fixture-app", "MPAuth.__hello", new JSONObject(), callback);
        main.remove().run();
        assertEquals(1302, callback.failure.getInt("errCode"));
        assertEquals("fixture-request", callback.failure.getString("request_id"));
        assertEquals("ticket_mismatch", callback.failure.getJSONObject("details").getString("reason"));
        assertNull(callback.success);
    }

    static final class RecordingCallback implements ExtCallback {
        JSONObject success;
        JSONObject failure;

        @Override public void onSuccess(JSONObject body) { success = body; }
        @Override public void onFail(JSONObject body) { failure = body; }
    }
}
