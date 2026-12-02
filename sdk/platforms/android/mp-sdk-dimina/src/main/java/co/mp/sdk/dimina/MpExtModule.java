package co.mp.sdk.dimina;

import co.mp.sdk.BridgeCallException;
import co.mp.sdk.BridgeEvents;
import com.didi.dimina.api.ext.ExtCallback;
import com.didi.dimina.api.ext.ExtModuleHandler;
import java.util.Collections;
import java.util.HashMap;
import java.util.Map;
import java.util.concurrent.Executor;
import java.util.concurrent.RejectedExecutionException;
import org.json.JSONException;
import org.json.JSONObject;

/** Routes Dimina's asynchronous extension calls through the shared Rust bridge. */
final class MpExtModule implements ExtModuleHandler {
    interface Bridge {
        void invoke(String module, String event, String json, String appId, SdkAsync.Completion<String> result);
    }

    private final String module;
    private final Executor work;
    private final Executor main;
    private final Bridge bridge;

    MpExtModule(String module, Executor work, Executor main, Bridge bridge) {
        this.module = module;
        this.work = work;
        this.main = main;
        this.bridge = bridge;
    }

    /** Runs the standard API route with the app ID supplied by Dimina. */
    void invoke(String appId, String event, JSONObject data, ExtCallback callback) {
        try {
            work.execute(() -> bridge.invoke(module, event, data.toString(), appId, (json, failure) -> {
                if (failure != null) {
                    JSONObject error = bridgeError(event, failure);
                    main.execute(() -> callback.onFail(error));
                    return;
                }
                try {
                    JSONObject body = new JSONObject(json);
                    main.execute(() -> callback.onSuccess(body));
                } catch (JSONException invalidReply) {
                    main.execute(() -> callback.onFail(failure(event, 1000, "error.general", "bridge unavailable")));
                }
            }));
        } catch (RejectedExecutionException stopped) {
            main.execute(() -> callback.onFail(failure(event, 1000, "error.general", "bridge unavailable")));
        }
    }

    /** Rejects fallback calls because Dimina supplies no trusted app ID on this entry point. */
    @Override
    public Runnable handle(String event, JSONObject data, ExtCallback callback) {
        String candidate = "onEvent".equals(event) ? module + ".onEvent" : event;
        String qualified = candidate.startsWith(module + ".") && BridgeEvents.INSTANCE.getALL().contains(candidate)
            ? candidate : module + ".unknown";
        main.execute(() -> callback.onFail(failure(qualified, 1302, "error.tenant.access_denied", "ticket mismatch")));
        return null;
    }

    /** Preserves structured SDK failures and avoids surfacing arbitrary exception text. */
    private static JSONObject bridgeError(String event, Throwable failure) {
        String message = failure instanceof BridgeCallException.Rejected
            ? ((BridgeCallException.Rejected) failure).getFailureJson()
            : failure.getMessage();
        if (message != null && message.startsWith("{")) {
            try {
                JSONObject body = new JSONObject(message);
                if (body.optInt("code") > 0 && body.has("errMsg")) return body;
            } catch (JSONException ignored) {
                // Native errors without bridge fields use the generic contract below.
            }
        }
        return failure(event, 1000, "error.general", "bridge unavailable");
    }

    /** Builds a sanitized bridge failure with the required field names. */
    private static JSONObject failure(String event, int code, String key, String message) {
        Map<String, Object> fields = new HashMap<>();
        fields.put("errCode", code);
        fields.put("code", code);
        fields.put("error_key", key);
        fields.put("errMsg", event + ":fail " + message);
        fields.put("request_id", JSONObject.NULL);
        fields.put("retryable", false);
        fields.put("details", code == 1302
            ? new JSONObject(Collections.singletonMap("reason", "ticket_mismatch"))
            : JSONObject.NULL);
        return new JSONObject(fields);
    }
}
