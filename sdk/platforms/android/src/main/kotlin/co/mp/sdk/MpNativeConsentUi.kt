package co.mp.sdk

import android.app.Activity
import android.app.AlertDialog
import android.os.Handler
import android.os.Looper
import android.view.WindowManager
import java.lang.ref.WeakReference

/** Presents issuer-approved permission scopes in one trusted host Activity. */
class MpNativeConsentUi(activity: Activity) : PlatformConsentUi, AutoCloseable {
    private val activity = WeakReference(activity)
    private val main = Handler(Looper.getMainLooper())
    private var dialog: AlertDialog? = null
    @Volatile private var closed = false

    /** Schedules one visible prompt without blocking the SDK callback worker. */
    override fun showConsent(prompt: ConsentPrompt, completion: ConsentCallback) {
        if (!main.post { present(prompt, completion) }) completion.close()
    }

    /** Rejects late or concurrent prompts and keeps the callback until the choice is dismissed. */
    private fun present(prompt: ConsentPrompt, completion: ConsentCallback) {
        val owner = activity.get()
        if (closed || owner == null || owner.isFinishing || owner.isDestroyed || dialog != null) {
            completion.use { it.complete(ConsentDecision.Deny) }
            return
        }
        var decision: ConsentDecision = ConsentDecision.Deny
        val presented = AlertDialog.Builder(owner)
            .setTitle(prompt.appName)
            .setMessage(prompt.scopes.joinToString("\n\n") { "${it.title}\n${it.description}" })
            .setNegativeButton(R.string.mp_native_consent_deny, null)
            .setPositiveButton(R.string.mp_native_consent_allow) { _, _ ->
                decision = ConsentDecision.Approve(prompt.scopes.map { it.scope })
            }
            .create()
        dialog = presented
        presented.setOnDismissListener {
            dialog = null
            completion.use { it.complete(decision) }
        }
        try {
            presented.show()
        } catch (_: WindowManager.BadTokenException) {
            presented.setOnDismissListener(null)
            dialog = null
            completion.use { it.complete(ConsentDecision.Deny) }
        }
    }

    /** Dismisses an outstanding request when the owning host closes its session. */
    override fun close() {
        closed = true
        if (Looper.myLooper() == main.looper) dialog?.dismiss()
        else main.post { dialog?.dismiss() }
    }
}
