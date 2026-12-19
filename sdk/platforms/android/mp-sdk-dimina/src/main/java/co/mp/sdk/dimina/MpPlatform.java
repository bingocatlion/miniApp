package co.mp.sdk.dimina;

import android.app.Activity;
import android.content.Context;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;
import com.didi.dimina.Dimina;
import com.didi.dimina.api.APIResult;
import com.didi.dimina.api.BaseApiHandler;
import com.didi.dimina.api.NoneResult;
import com.didi.dimina.api.ext.ExtCallback;
import com.didi.dimina.common.ApiUtils;
import com.didi.dimina.core.MiniApp;
import com.didi.dimina.ui.container.DiminaActivity;
import co.mp.sdk.BridgeEvents;
import co.mp.sdk.LaunchPlan;
import co.mp.sdk.MpAndroidRuntime;
import co.mp.sdk.MpConfig;
import co.mp.sdk.MpSdk;
import co.mp.sdk.MpSdkBuilder;
import co.mp.sdk.PlatformConsentUi;
import co.mp.sdk.PlatformDeviceSigner;
import co.mp.sdk.VirtualPathResolver;
import co.mp.sdk.media.nativecompressor.MpAndroidPlatformMediaProcessor;
import co.mp.sdk.media.nativecomposition.MpAndroidPlatformMediaCompositionProcessor;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.Executor;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicBoolean;
import kotlin.Unit;
import kotlin.jvm.functions.Function1;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** Owns one Android SDK host and exposes it to Dimina's published registry API. */
public final class MpPlatform implements AutoCloseable {
    private static final String TAG = "MpPlatform";
    private final MpSdk sdk;
    private final ExecutorService worker;
    private final MiniProgramLauncher launcher;
    private final AtomicBoolean stopped = new AtomicBoolean();
    private final Map<String, MpExtModule> modules = new LinkedHashMap<>();

    /** Called on Android's main Looper after the SDK has started or reported a setup error. */
    public interface InitCallback {
        /** Receives one host diagnostic event when its Dimina version is outside the supported range. */
        default void onDiminaVersionWarning(String runtimeVersion, String supportedRange) {}

        /** Delivers the initialized host or a setup error. */
        void complete(MpPlatform platform, String error);
    }

    /** Receives the plan or its refusal on the Android main Looper. */
    public interface LaunchCallback {
        void complete(LaunchPlan plan, LaunchFailure failure);
    }

    /** Public host-side launch failure. An uninstall completion is present only when attempted. */
    public static final class LaunchFailure {
        public final int code;
        public final String reason;
        public final String action;
        public final Boolean packageRemoved;

        LaunchFailure(int code, String reason, String action, Boolean packageRemoved) {
            this.code = code;
            this.reason = reason;
            this.action = action;
            this.packageRemoved = packageRemoved;
        }
    }

    private MpPlatform(MpSdk sdk, Set<String> compiled, ExecutorService worker, Handler mainHandler) {
        this.sdk = sdk;
        this.worker = worker;
        this.launcher = new MiniProgramLauncher(sdk, worker, mainHandler, stopped);
        Executor main = task -> mainHandler.post(() -> {
            if (!stopped.get()) task.run();
        });
        for (String module : compiled) {
            modules.put(module, new MpExtModule(module, worker, main, (name, event, json, appId, result) ->
                SdkAsync.start(worker, continuation ->
                    sdk.bridgeInvokeWithDetails(name, event, json, appId, continuation), result)));
        }
    }

    /** Initializes the Rust runtime and builds a host away from Android's main Looper. */
    public static void init(Context context, MpConfig config, PlatformDeviceSigner signer, InitCallback callback) {
        init(context, config, signer, null, callback);
    }

    /** Installs the trusted consent callback before starting the SDK runtime. */
    public static void init(Context context, MpConfig config, PlatformDeviceSigner signer,
        PlatformConsentUi consent, InitCallback callback) {
        init(context, config, signer, consent, null, callback);
    }

    /** Installs the Dimina sandbox mapping and native encoder before starting the SDK runtime. */
    public static void init(Context context, MpConfig config, PlatformDeviceSigner signer,
        PlatformConsentUi consent, VirtualPathResolver pathResolver, InitCallback callback) {
        Context application = context.getApplicationContext();
        Context sdkContext = application == null ? context : application;
        Handler main = new Handler(Looper.getMainLooper());
        ExecutorService worker = Executors.newSingleThreadExecutor();
        worker.execute(() -> {
            try {
                if (!MpAndroidRuntime.initialize(sdkContext).getInitialized()) {
                    failInit(worker, main, callback);
                    return;
                }
                MpSdkBuilder builder = new MpSdkBuilder(config, signer);
                try {
                    if (consent != null) builder.setConsentUi(consent);
                    if (pathResolver != null) {
                        builder.setPathResolver(pathResolver);
                        builder.setMediaProcessor(new MpAndroidPlatformMediaProcessor(sdkContext));
                        builder.setMediaCompositionProcessor(new MpAndroidPlatformMediaCompositionProcessor(sdkContext));
                    }
                } catch (Exception | LinkageError failure) {
                    builder.close();
                    throw failure;
                }
                SdkAsync.<MpSdk>start(worker, builder::build, (sdk, failure) -> {
                    builder.close();
                    if (failure != null) {
                        failInit(worker, main, callback);
                    } else {
                        completeInit(sdk, worker, main, callback);
                    }
                });
            } catch (Exception | LinkageError failure) {
                failInit(worker, main, callback);
            }
        });
    }

    /** Registers compiled modules and trusted one-shot routes before any MiniProgram starts. */
    public void registerExtModules(Dimina dimina) {
        if (stopped.get()) throw new IllegalStateException("Android SDK host is closed");
        for (Map.Entry<String, MpExtModule> module : modules.entrySet()) {
            dimina.registerExtModule(module.getKey(), module.getValue());
        }
        registerAppIdProbes();
    }

    /** Starts a single Dimina app after the SDK has authorized and registered its launch. */
    public void startMiniProgram(Dimina dimina, Activity host, String appId, String name, int scene,
        String entry, boolean clearUserData, LaunchCallback callback) {
        launcher.start(dimina, host, appId, name, scene, entry, clearUserData, false, callback);
    }

    /** Starts an admitted worker with the canonical app ID and Android bridge transport in its query. */
    public void startMiniProgramWithBridgeContext(Dimina dimina, Activity host, String appId, String name, int scene,
        String entry, boolean clearUserData, LaunchCallback callback) {
        launcher.start(dimina, host, appId, name, scene, entry, clearUserData, true, callback);
    }

    /** Provides the native facade for beginning and ending application launch tickets. */
    public MpSdk sdk() {
        return sdk;
    }

    /** Stops dispatch for this host and releases the SDK on its background executor. */
    @Override
    public void close() {
        if (!stopped.compareAndSet(false, true)) return;
        launcher.close();
        worker.execute(() -> SdkAsync.<Unit>start(worker, sdk::shutdown, (ignored, failure) -> {
            try {
                sdk.close();
                if (failure != null) Log.d(TAG, "Android SDK shutdown failed");
            } finally {
                worker.shutdown();
            }
        }));
    }

    /** Installs the catalog routes with Dimina's trusted Activity and app ID. */
    private void registerAppIdProbes() {
        for (String event : BridgeEvents.INSTANCE.getALL()) {
            String moduleName = event.substring(0, event.indexOf('.'));
            MpExtModule module = modules.get(moduleName);
            if (module == null) continue;
            if (event.endsWith(".onEvent")) {
                registerStream(moduleName);
                continue;
            }
            MiniApp.Companion.getInstance().registerApi(new BaseApiHandler() {
                @Override protected Set<String> getApiNames() {
                    return Collections.singleton(event);
                }

                @Override public APIResult handleAction(DiminaActivity activity, String appId, String apiName,
                    JSONObject params, Function1<? super String, Unit> response) {
                    JSONObject data = params.optJSONObject("data");
                    module.invoke(appId, event, data == null ? new JSONObject() : data, new ExtCallback() {
                        @Override public void onSuccess(JSONObject result) {
                            ApiUtils.INSTANCE.invokeSuccess(params, result, response);
                            ApiUtils.INSTANCE.invokeComplete(params, response);
                        }

                        @Override public void onFail(JSONObject failure) {
                            ApiUtils.INSTANCE.invokeFail(params, failure, response);
                            ApiUtils.INSTANCE.invokeComplete(params, response);
                        }
                    });
                    return new NoneResult();
                }
            });
        }
    }

    /** Intercepts Dimina's persistent event API before its global extension callback. */
    private void registerStream(String module) {
        String route = module + "_onEvent";
        MiniApp.Companion.getInstance().registerApi(new BaseApiHandler() {
            @Override protected Set<String> getApiNames() {
                return Collections.singleton(route);
            }

            @Override public APIResult handleAction(DiminaActivity activity, String appId, String apiName,
                JSONObject params, Function1<? super String, Unit> response) {
                launcher.subscribe(activity, appId, module, params.optString("success", ""), response);
                return new NoneResult();
            }
        });
    }

    /** Finishes initialization with the SDK's compiled catalog, without exposing configuration. */
    private static void completeInit(MpSdk sdk, ExecutorService worker, Handler main, InitCallback callback) {
        try {
            Set<String> compiled = extensionModules(new JSONObject(sdk.readinessJson()));
            MpPlatform platform = new MpPlatform(sdk, compiled, worker, main);
            String diminaVersion = DiminaCompatibility.runtimeVersion();
            main.post(() -> {
                DiminaCompatibility.check(diminaVersion, (version, range) -> {
                    Log.w(TAG, "Dimina SDK " + version + " outside supported range " + range);
                    try {
                        callback.onDiminaVersionWarning(version, range);
                    } catch (RuntimeException failure) {
                        Log.d(TAG, "Dimina version warning callback failed");
                    }
                });
                callback.complete(platform, null);
            });
        } catch (Exception failure) {
            SdkAsync.<Unit>start(worker, sdk::shutdown, (ignored, shutdownFailure) -> {
                sdk.close();
                failInit(worker, main, callback);
            });
        }
    }

    /** Returns setup failure through the same main Looper without credential details. */
    private static void failInit(ExecutorService worker, Handler main, InitCallback callback) {
        worker.shutdown();
        main.post(() -> callback.complete(null, "Android SDK host initialization failed"));
    }

    /** Filters extension surfaces by the native build, independently of app grants. */
    static Set<String> extensionModules(JSONObject readiness) {
        Set<String> compiled = new LinkedHashSet<>();
        JSONArray advertised = readiness.optJSONArray("modules");
        if (advertised == null) {
            // Older host artifacts advertise no optional modules.
            compiled.add("MPAuth");
            compiled.add("MPUpdate");
        } else {
            for (int index = 0; index < advertised.length(); index++) {
                compiled.add(advertised.optString(index));
            }
        }
        Set<String> supported = new LinkedHashSet<>();
        for (String event : BridgeEvents.INSTANCE.getALL()) {
            String module = event.substring(0, event.indexOf('.'));
            if (compiled.contains(module)) supported.add(module);
        }
        return supported;
    }
}
