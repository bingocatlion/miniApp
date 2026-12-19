package co.mp.sdk.dimina;

import android.os.Handler;
import android.util.Log;
import co.mp.sdk.BridgeCallException;
import co.mp.sdk.MpSdk;
import co.mp.sdk.Subscription;
import com.didi.dimina.common.ApiUtils;
import java.util.concurrent.Executor;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;
import kotlin.Unit;
import kotlin.jvm.functions.Function1;
import org.json.JSONException;
import org.json.JSONObject;

/** Delivers one native module subscription to its owning Dimina callback. */
final class MpBridgeSubscription implements AutoCloseable {
    private final Executor worker;
    private final Handler main;
    private final AtomicBoolean hostStopped;
    private final AtomicBoolean closed = new AtomicBoolean();
    private final AtomicReference<Subscription> handle = new AtomicReference<>();

    /** Uses the same executor and main Looper as one-shot bridge calls. */
    MpBridgeSubscription(Executor worker, Handler main, AtomicBoolean hostStopped) {
        this.worker = worker;
        this.main = main;
        this.hostStopped = hostStopped;
    }

    /** Attaches off the caller thread using the launch authority supplied by the host. */
    void attach(MpSdk sdk, String module, String appId, String ticket, String callbackId,
        Function1<? super String, Unit> response) {
        try {
            worker.execute(() -> {
                if (stopped()) return;
                try {
                    handle.set(sdk.bridgeSubscribeWithDetails(module, ticket,
                        json -> deliver(callbackId, response, json), appId));
                    if (stopped()) release();
                } catch (BridgeCallException failure) {
                    Log.d("MpPlatform", "Android bridge subscription was rejected");
                }
            });
        } catch (RejectedExecutionException shuttingDown) {
            close();
        }
    }

    /** Marshals the native packet off the UI thread and preserves the persistent callback. */
    private void deliver(String callbackId, Function1<? super String, Unit> response, String json) {
        if (stopped()) return;
        try {
            String packet = ApiUtils.INSTANCE.createCallbackResponse(callbackId, new JSONObject(json));
            main.post(() -> {
                if (!stopped()) response.invoke(packet);
            });
        } catch (JSONException invalidReply) {
            Log.d("MpPlatform", "Android bridge subscription returned invalid JSON");
            close();
        }
    }

    /** Checks whether the activity or its entire host can still receive a packet. */
    private boolean stopped() {
        return closed.get() || hostStopped.get();
    }

    /** Fences queued UI deliveries immediately and releases the native handle once. */
    @Override public void close() {
        if (!closed.compareAndSet(false, true)) return;
        try {
            worker.execute(this::release);
        } catch (RejectedExecutionException shuttingDown) {
            release();
        }
    }

    /** Drops the handle, which cancels and clears the Rust module's logical watches. */
    private void release() {
        Subscription subscription = handle.getAndSet(null);
        if (subscription != null) subscription.close();
    }
}
