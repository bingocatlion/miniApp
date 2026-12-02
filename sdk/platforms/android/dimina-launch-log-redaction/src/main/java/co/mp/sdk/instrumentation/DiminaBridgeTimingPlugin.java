package co.mp.sdk.instrumentation;

import com.android.build.api.instrumentation.FramesComputationMode;
import com.android.build.api.instrumentation.InstrumentationScope;
import com.android.build.api.variant.ApplicationAndroidComponentsExtension;
import com.android.build.api.variant.ApplicationVariant;
import kotlin.Unit;
import org.gradle.api.Action;
import org.gradle.api.Plugin;
import org.gradle.api.Project;

/** Inserts measurement probes only in the host demo's explicitly enabled Debug fixture. */
public final class DiminaBridgeTimingPlugin implements Plugin<Project> {
    /** Instruments the adapter dependency while keeping the original bridge implementation. */
    @Override public void apply(Project project) {
        project.getPluginManager().withPlugin("com.android.application", ignored -> {
            var components = project.getExtensions().getByType(ApplicationAndroidComponentsExtension.class);
            components.onVariants(components.selector().withBuildType("debug"), (Action<ApplicationVariant>) variant -> {
                variant.getInstrumentation().transformClassesWith(
                    DiminaBridgeTimingVisitorFactory.class, InstrumentationScope.ALL, params -> Unit.INSTANCE);
                variant.getInstrumentation().setAsmFramesComputationMode(
                    FramesComputationMode.COMPUTE_FRAMES_FOR_INSTRUMENTED_METHODS);
            });
        });
    }
}
