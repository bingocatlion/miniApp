package co.mp.sdk.dimina;

import co.mp.sdk.LaunchCheckException;
import co.mp.sdk.LaunchPlan;
import com.didi.dimina.bean.MiniProgram;
import java.util.regex.Pattern;

/** Converts an authorized native decision into a Dimina program. */
final class LaunchPreparation {
    private static final Pattern TICKET = Pattern.compile("mplt_[A-Za-z0-9_-]{43}");
    private static final Pattern CANONICAL_APP = Pattern.compile("mp_app_[0-7][0-9A-HJKMNP-TV-Z]{25}");
    private static final int OFFLINE_NO_DECISION = 9001;

    private LaunchPreparation() {}

    /** Converts a binding error into a host-facing launch failure. */
    static MpPlatform.LaunchFailure checkFailure(Throwable error) {
        int code = error instanceof LaunchCheckException.Platform platform ? platform.getCode() : 1000;
        String reason = code == OFFLINE_NO_DECISION ? "launch_offline_no_cache" : "launch_check_failed";
        return new MpPlatform.LaunchFailure(code, reason, null, null);
    }

    /** Includes the ticket in the program path and passes the manifest URL as received. */
    static MiniProgram toProgram(LaunchPlan plan, String name, int scene, String entry) {
        return toProgram(plan, name, scene, entry, false);
    }

    /** Builds an admitted entry with the worker's optional canonical bridge context. */
    static MiniProgram toProgram(LaunchPlan plan, String name, int scene, String entry, boolean bridgeContext) {
        String path = entry == null ? plan.getEntryPath() : entry;
        String ticket = plan.getTicket();
        String canonical = plan.getAppId();
        String manifest = plan.getManifestUrl();
        if (!plan.getAllowed() || canonical == null || canonical.isEmpty() || manifest == null || manifest.isEmpty()
            || ticket == null || !TICKET.matcher(ticket).matches() || !isEntryPath(path)) {
            throw new IllegalArgumentException("Invalid Android mini-program launch plan");
        }
        Long version = plan.getVersionCode();
        if (version != null && (version < 0 || version > Integer.MAX_VALUE)) {
            throw new IllegalArgumentException("Android mini-program version is out of range");
        }
        String launchPath = path + "?__mpt=" + ticket;
        if (bridgeContext) {
            if (!CANONICAL_APP.matcher(canonical).matches()) {
                throw new IllegalArgumentException("Invalid Android bridge application ID");
            }
            launchPath += "&__mpa=" + canonical + "&__mpTransport=dimina-android";
        }
        return new MiniProgram(canonical, name, true, launchPath,
            version == null ? 0 : version.intValue(), "", manifest, scene, null, null, "release");
    }

    /** Limits host-selected entries to package-relative paths with no query or traversal. */
    private static boolean isEntryPath(String path) {
        if (path == null || path.isEmpty()) return false;
        for (int i = 0; i < path.length(); i++) {
            char value = path.charAt(i);
            if (Character.isISOControl(value) || "\\?#:%".indexOf(value) >= 0) return false;
        }
        for (String segment : path.split("/", -1)) {
            if (segment.isEmpty() || ".".equals(segment) || "..".equals(segment)) return false;
        }
        return true;
    }
}
