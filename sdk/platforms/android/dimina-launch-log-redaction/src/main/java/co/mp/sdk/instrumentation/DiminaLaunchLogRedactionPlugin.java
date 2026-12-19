package co.mp.sdk.instrumentation;

import com.android.build.api.instrumentation.InstrumentationScope;
import com.android.build.api.variant.ApplicationAndroidComponentsExtension;
import com.android.build.api.variant.ApplicationVariant;
import kotlin.Unit;
import org.gradle.api.Action;
import org.gradle.api.Plugin;
import org.gradle.api.Project;

/** Removes the Dimina launch credential log from the host application's packaged dependencies. */
public final class DiminaLaunchLogRedactionPlugin implements Plugin<Project> {
    /** Registers the same targeted transform for every Android application variant. */
    @Override public void apply(Project project) {
        project.getPluginManager().withPlugin("com.android.application", ignored -> {
            var components = project.getExtensions().getByType(ApplicationAndroidComponentsExtension.class);
            components.onVariants(components.selector().all(), (Action<ApplicationVariant>) variant ->
                variant.getInstrumentation().transformClassesWith(
                    QuickJsLaunchLogVisitorFactory.class, InstrumentationScope.ALL, params -> Unit.INSTANCE));
        });
    }
}
