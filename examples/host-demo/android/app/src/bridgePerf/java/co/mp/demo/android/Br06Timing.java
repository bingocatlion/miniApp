package co.mp.demo.android;

import android.os.Looper;
import java.util.ArrayList;
import java.util.List;

/** Collects timestamps and thread identity from the Debug-only bridge probe. */
public final class Br06Timing {
    private static final List<Sample> handlers = new ArrayList<>();
    private static final List<Sample> callbacks = new ArrayList<>();
    private static boolean active;

    /** One completed synchronous bridge window. */
    public record Sample(long elapsedNs, boolean mainLooper, long threadId, String threadName) {}

    /** Native handler and response observations for the same worker run. */
    public record Windows(List<Sample> handlers, List<Sample> callbacks) {}

    private Br06Timing() {}

    /** Starts a fresh bounded observation window before launching the worker. */
    public static synchronized void begin() {
        handlers.clear();
        callbacks.clear();
        active = true;
    }

    /** Captures elapsed time before acquiring the test collector's monitor. */
    public static void record(int phase, long startNs) {
        long elapsed = System.nanoTime() - startNs;
        synchronized (Br06Timing.class) {
            if (!active) return;
            Thread thread = Thread.currentThread();
            Sample sample = new Sample(elapsed, Looper.myLooper() == Looper.getMainLooper(),
                thread.getId(), thread.getName());
            (phase == 0 ? handlers : callbacks).add(sample);
        }
    }

    /** Stops the collector and returns detached per-window samples. */
    public static synchronized Windows finish() {
        active = false;
        return new Windows(new ArrayList<>(handlers), new ArrayList<>(callbacks));
    }
}
