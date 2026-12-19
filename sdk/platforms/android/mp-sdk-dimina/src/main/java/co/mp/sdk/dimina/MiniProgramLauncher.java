package co.mp.sdk.dimina;

import android.app.Activity;
import android.app.ActivityManager;
import android.app.Application;
import android.content.Context;
import android.os.Bundle;
import android.os.Handler;
import android.util.Log;
import co.mp.sdk.LaunchPlan;
import co.mp.sdk.MpSdk;
import co.mp.sdk.SdkException;
import com.didi.dimina.Dimina;
import com.didi.dimina.bean.MiniProgram;
import com.didi.dimina.ui.container.DiminaActivity;
import java.util.ArrayDeque;
import java.util.HashMap;
import java.util.Map;
import java.util.Queue;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.atomic.AtomicBoolean;
import kotlin.Unit;
import kotlin.jvm.functions.Function1;

/** Serializes native launch handoffs and retires the ticket of each destroyed container. */
final class MiniProgramLauncher implements Application.ActivityLifecycleCallbacks {
    private static final String TAG = "MpDiminaLaunch";
    private static final long HANDOFF_TIMEOUT_MS = 15_000L;
    private final MpSdk sdk;
    private final ExecutorService worker;
    private final Handler main;
    private final AtomicBoolean stopped;
    private final Queue<Request> waiting = new ArrayDeque<>();
    private final Map<String, String> approvedAliases = new HashMap<>();
    private final Map<String, RunningLaunch> running = new HashMap<>();
    private Request active;
    private Application application;
    private LaunchPlan opening;
    private MiniProgram expectedActivity;
    private Runnable afterClose;
    private Runnable handoffTimeout;

    /** Uses one SDK and the host's existing UI and async executors. */
    MiniProgramLauncher(MpSdk sdk, ExecutorService worker, Handler main, AtomicBoolean stopped) {
        this.sdk = sdk;
        this.worker = worker;
        this.main = main;
        this.stopped = stopped;
    }

    /** Captures the caller's UI context while arranging admission off the main Looper. */
    void start(Dimina dimina, Activity host, String appId, String name, int scene, String entry,
        boolean clearUserData, boolean bridgeContext, MpPlatform.LaunchCallback callback) {
        Request request = new Request(dimina, host, appId, name, scene, entry, clearUserData, bridgeContext, callback);
        main.post(() -> {
            if (stopped.get()) {
                request.callback.complete(null, failure("host_closed"));
                return;
            }
            if (application == null) {
                application = host.getApplication();
                application.registerActivityLifecycleCallbacks(this);
            }
            waiting.add(request);
            beginNext();
        });
    }

    /** Releases the Android observer and outstanding UI requests when the host closes. */
    void close() {
        main.post(() -> {
            if (application != null) application.unregisterActivityLifecycleCallbacks(this);
            application = null;
            approvedAliases.clear();
            running.values().forEach(RunningLaunch::closeStreams);
            running.clear();
            if (handoffTimeout != null) main.removeCallbacks(handoffTimeout);
            if (active != null) active.callback.complete(null, failure("host_closed"));
            active = null;
            opening = null;
            expectedActivity = null;
            afterClose = null;
            while (!waiting.isEmpty()) waiting.remove().callback.complete(null, failure("host_closed"));
        });
    }

    /** Routes a subscription only to the Activity that owns the admitted launch. */
    void subscribe(DiminaActivity activity, String appId, String module, String callbackId,
        Function1<? super String, Unit> response) {
        main.post(() -> {
            if (stopped.get()) return;
            RunningLaunch launch = running.get(appId);
            if (launch == null || launch.container != activity) return;
            MpBridgeSubscription previous = launch.streams.remove(module);
            if (previous != null) previous.close();
            if (callbackId.isEmpty()) return;
            MpBridgeSubscription stream = new MpBridgeSubscription(worker, main, stopped);
            launch.streams.put(module, stream);
            stream.attach(sdk, module, appId, launch.plan.getTicket(), callbackId, response);
        });
    }

    /** Runs the full check and handoff in request order so a newer denial cannot be overtaken. */
    private void beginNext() {
        if (active != null || waiting.isEmpty() || stopped.get()) return;
        Request request = waiting.remove();
        active = request;
        executeSafely(() -> SdkAsync.<LaunchPlan>start(worker,
            continuation -> sdk.prepareLaunchWithDetails(request.selector, continuation), (plan, error) -> {
                if (error != null) {
                    main.post(() -> finish(null, LaunchPreparation.checkFailure(error)));
                    return;
                }
                if (!plan.getAllowed()) {
                    main.post(() -> reject(request, plan));
                    return;
                }
                try {
                    MiniProgram program = LaunchPreparation.toProgram(
                        plan, request.name, request.scene, request.entry, request.bridgeContext);
                    sdk.verifyLaunchTicket(plan.getTicket(), program.getAppId());
                    main.post(() -> open(request, plan, program));
                } catch (Exception invalid) {
                    retire(plan);
                    main.post(() -> finish(null, failure("invalid_launch_plan")));
                }
            }));
    }

    /** Handles keep and uninstall without invoking the published Dimina start. */
    private void reject(Request request, LaunchPlan plan) {
        if (active != request || stopped.get()) return;
        String approvedApp = plan.getAppId();
        if (approvedApp == null) approvedApp = approvedAliases.get(request.selector);
        String canonical = approvedApp == null ? request.selector : approvedApp;
        boolean uninstall = "uninstall".equals(plan.getAction());
        try {
            if (!uninstall) {
                request.dimina.closeMiniProgram(canonical);
                finish(plan, refusal(plan, null));
                return;
            }
            handoffTimeout = () -> finish(plan, refusal(plan, false));
            main.postDelayed(handoffTimeout, HANDOFF_TIMEOUT_MS);
            request.dimina.uninstallMiniProgram(canonical, request.clearUserData, ignored -> {
                executeSafely(() -> {
                    boolean removed = !request.dimina.isExistsApp(canonical);
                    main.post(() -> {
                        if (active == request && !stopped.get()) finish(plan, refusal(plan, removed));
                    });
                });
                return Unit.INSTANCE;
            });
        } catch (RuntimeException containerFailure) {
            finish(plan, refusal(plan, uninstall ? false : null));
        }
    }

    /** Replaces only the same app's retained runtime so a fresh ticket reaches its launch query. */
    private void open(Request request, LaunchPlan plan, MiniProgram program) {
        if (active != request || stopped.get()) return;
        if (!request.selector.equals(program.getAppId())) approvedAliases.put(request.selector, program.getAppId());
        opening = plan;
        expectedActivity = program;
        Runnable show = () -> {
            if (active != request || stopped.get()) return;
            try {
                if (request.host.isDestroyed() || request.host.isFinishing()) throw new IllegalStateException();
                request.dimina.startMiniProgram(request.host, program);
            } catch (Exception launchFailure) {
                abortOpen("container_start_failed");
            }
        };
        handoffTimeout = () -> {
            if (active == request) abortOpen("container_start_timeout");
        };
        main.postDelayed(handoffTimeout, HANDOFF_TIMEOUT_MS);
        afterClose = show;
        try {
            if (!request.dimina.closeMiniProgram(program.getAppId())) {
                afterClose = null;
                show.run();
            }
        } catch (RuntimeException containerFailure) {
            abortOpen("container_close_failed");
        }
    }

    /** Completes an allowed launch only after Android resumes the exact Dimina Activity. */
    @Override public void onActivityResumed(Activity activity) {
        MiniProgram program = rootProgram(activity);
        if (program == null) return;
        String appId = program.getAppId();
        RunningLaunch previous = running.get(appId);
        if (previous != null && previous.container == null && previous.entry.equals(program.getPath())) {
            previous.container = activity;
        }
        if (opening != null && afterClose == null && isExpectedLaunch(program)) {
            int standaloneTask = activity.isTaskRoot() && activity.getTaskId() != active.host.getTaskId()
                ? activity.getTaskId() : -1;
            running.put(appId, new RunningLaunch(opening, activity, program.getPath(), standaloneTask));
            finish(opening, null);
        }
    }

    /** Retires the matching ticket on real teardown and lets a replacement launch proceed. */
    @Override public void onActivityDestroyed(Activity activity) {
        MiniProgram program = rootProgram(activity);
        String appId = program == null ? running.entrySet().stream()
            .filter(entry -> entry.getValue().container == activity)
            .map(Map.Entry::getKey)
            .findFirst().orElse(null) : program.getAppId();
        if (appId == null) return;
        RunningLaunch previous = running.get(appId);
        if (activity.isChangingConfigurations()) {
            if (previous != null && previous.container == activity) {
                previous.closeStreams();
                previous.container = null;
            }
            return;
        }
        if (previous != null && previous.container == activity) {
            running.remove(appId);
            previous.closeStreams();
            retire(previous.plan);
            removeClosedTask(activity, previous.standaloneTask);
        }
        if (afterClose != null && expectedActivity != null && expectedActivity.getAppId().equals(appId)) {
            Runnable next = afterClose;
            afterClose = null;
            main.post(next);
            return;
        }
        if (program != null && isExpectedLaunch(program)) abortOpen("container_start_failed");
    }

    @Override public void onActivityCreated(Activity activity, Bundle state) {}
    @Override public void onActivityStarted(Activity activity) {}
    @Override public void onActivityPaused(Activity activity) {}
    @Override public void onActivityStopped(Activity activity) {}
    @Override public void onActivitySaveInstanceState(Activity activity, Bundle state) {}

    /** Reads the actual root program from Dimina without using a caller's bridge payload. */
    private static MiniProgram rootProgram(Activity activity) {
        if (!(activity instanceof DiminaActivity)) return null;
        try {
            MiniProgram program = ((DiminaActivity) activity).getMiniProgram();
            return program != null && program.getRoot() ? program : null;
        } catch (IllegalStateException notInitialized) {
            return null;
        }
    }

    /** Prevents Android from restoring the retired Intent when Dimina opens the same app again. */
    @SuppressWarnings("deprecation")
    private static void removeClosedTask(Activity container, int taskId) {
        if (taskId < 0) return;
        ActivityManager manager = (ActivityManager) container.getSystemService(Context.ACTIVITY_SERVICE);
        if (manager == null) return;
        try {
            for (ActivityManager.AppTask task : manager.getAppTasks()) {
                if (task.getTaskInfo().persistentId == taskId) {
                    task.finishAndRemoveTask();
                    return;
                }
            }
        } catch (RuntimeException taskChanged) {
            Log.d(TAG, "Dimina task was unavailable during close");
        }
    }

    /** Compares the admitted entry without logging its query. */
    private boolean isExpectedLaunch(MiniProgram program) {
        return expectedActivity != null && expectedActivity.getAppId().equals(program.getAppId())
            && expectedActivity.getPath().equals(program.getPath());
    }

    /** Invalidates an admitted launch if Android could not open its container. */
    private void abortOpen(String reason) {
        if (opening != null) {
            retire(opening);
            if (active != null && afterClose == null) {
                try {
                    active.dimina.closeMiniProgram(opening.getAppId());
                } catch (RuntimeException taskChanged) {
                    Log.d(TAG, "Dimina container was unavailable during rollback");
                }
            }
        }
        finish(null, failure(reason));
    }

    /** Best-effort retires exactly this ticket, which a denial may have already invalidated. */
    private void retire(LaunchPlan plan) {
        if (plan.getAppId() == null || plan.getTicket() == null) return;
        executeSafely(() -> {
            try {
                sdk.closeLaunchTicket(plan.getTicket(), plan.getAppId());
            } catch (SdkException alreadyRevoked) {
                // A denied launch or shutdown can retire the same ticket before the Activity exits.
            }
        });
    }

    /** Queues work only while the host executor can still own it. */
    private void executeSafely(Runnable task) {
        try {
            worker.execute(task);
        } catch (RejectedExecutionException shuttingDown) {
            // Host shutdown already closes all outstanding SDK tickets.
        }
    }

    /** Completes one request and dispatches the next queued launch. */
    private void finish(LaunchPlan plan, MpPlatform.LaunchFailure failure) {
        if (active == null || stopped.get()) return;
        Request request = active;
        active = null;
        opening = null;
        expectedActivity = null;
        afterClose = null;
        if (handoffTimeout != null) main.removeCallbacks(handoffTimeout);
        handoffTimeout = null;
        Log.d(TAG, failure == null ? "Dimina resumed admitted app" : "Dimina launch ended with code " + failure.code);
        try {
            request.callback.complete(plan, failure);
        } finally {
            beginNext();
        }
    }

    /** Reports local launch failures that do not carry a platform refusal decision. */
    private static MpPlatform.LaunchFailure failure(String reason) {
        return new MpPlatform.LaunchFailure(1000, reason, null, null);
    }

    /** Preserves the platform refusal even if a local container operation fails. */
    private static MpPlatform.LaunchFailure refusal(LaunchPlan plan, Boolean packageRemoved) {
        return new MpPlatform.LaunchFailure(9018, plan.getReason(), plan.getAction(), packageRemoved);
    }

    /** Associates a ticket with the root Activity, even when its visible page changes. */
    private static final class RunningLaunch {
        final LaunchPlan plan;
        final String entry;
        final int standaloneTask;
        final Map<String, MpBridgeSubscription> streams = new HashMap<>();
        Activity container;

        /** Records the actual resumed root rather than a potentially mutable route string. */
        RunningLaunch(LaunchPlan plan, Activity container, String entry, int standaloneTask) {
            this.plan = plan;
            this.container = container;
            this.entry = entry;
            this.standaloneTask = standaloneTask;
        }

        /** Stops every persistent callback with this Activity. */
        void closeStreams() {
            streams.values().forEach(MpBridgeSubscription::close);
            streams.clear();
        }
    }

    /** A host launch request holds its own UI context and uninstall preferences. */
    private static final class Request {
        final Dimina dimina;
        final Activity host;
        final String selector;
        final String name;
        final int scene;
        final String entry;
        final boolean clearUserData;
        final boolean bridgeContext;
        final MpPlatform.LaunchCallback callback;

        /** Retains request-local launch and cleanup parameters until this handoff completes. */
        Request(Dimina dimina, Activity host, String selector, String name, int scene, String entry,
            boolean clearUserData, boolean bridgeContext, MpPlatform.LaunchCallback callback) {
            this.dimina = dimina;
            this.host = host;
            this.selector = selector;
            this.name = name;
            this.scene = scene;
            this.entry = entry;
            this.clearUserData = clearUserData;
            this.bridgeContext = bridgeContext;
            this.callback = callback;
        }
    }
}
