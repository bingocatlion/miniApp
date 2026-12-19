package co.mp.sdk

import android.app.Activity
import android.app.AlertDialog
import android.content.DialogInterface
import android.os.Build
import android.text.InputFilter
import android.text.InputType
import android.view.View
import android.view.WindowManager
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Trusted Android host entry for a native account. Reuse one binder for each SDK instance. */
class MpNativeAccountBinder(private val sdk: MpSdkInterface) {
    private val binding = NativeAppBinding(sdk::bindNativeApp, sdk::onHostLogout)

    /** Prompts only when a valid launch needs login. Call in the host Activity's lifecycle scope. */
    suspend fun bind(activity: Activity, appId: String, launchTicket: String): AppSession =
        binding.bind(appId, launchTicket) { accepted ->
            withContext(Dispatchers.Main.immediate) {
                if (activity.isFinishing || activity.isDestroyed) false
                else NativeAccountDialog(activity, sdk).show(accepted)
            }
        }
}

/** Owns transient credentials in one Activity window on the main thread. */
private class NativeAccountDialog(private val activity: Activity, private val sdk: MpSdkInterface) {
    private enum class Mode { PASSWORD, OTP, REGISTER }

    private val login = field(R.id.mp_native_login_contact, R.string.mp_native_login_contact, InputType.TYPE_CLASS_TEXT)
    private val password = field(
        R.id.mp_native_login_password, R.string.mp_native_login_password,
        InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD,
    )
    private val otp = field(R.id.mp_native_login_code, R.string.mp_native_login_code, InputType.TYPE_CLASS_NUMBER).apply {
        filters = arrayOf(InputFilter.LengthFilter(6))
    }
    private val status = TextView(activity).apply {
        accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
    }
    private val send = action(R.string.mp_native_login_send)
    private val useOtp = action(R.string.mp_native_login_use_code)
    private val usePassword = action(R.string.mp_native_login_use_password)
    private val register = action(R.string.mp_native_login_register)
    private var mode = Mode.PASSWORD

    /** Displays the form and settles any in-flight submission before returning to the binder. */
    suspend fun show(accepted: () -> Unit): Boolean = coroutineScope {
        val outcome = CompletableDeferred<Boolean>()
        var request: Job? = null
        val panel = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            val padding = (24 * resources.displayMetrics.density).toInt()
            setPadding(padding, 0, padding, 0)
            for (item in listOf(login, password, otp, send, status, useOtp, usePassword, register)) addView(item)
        }
        val dialog = AlertDialog.Builder(activity)
            .setTitle(R.string.mp_native_login_title)
            .setView(ScrollView(activity).apply { addView(panel) })
            .setNegativeButton(android.R.string.cancel, null)
            .setPositiveButton(R.string.mp_native_login_title, null)
            .create()
        dialog.setCanceledOnTouchOutside(false)
        dialog.setOnDismissListener { outcome.complete(false) }
        dialog.window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        dialog.show()
        val submit = dialog.getButton(DialogInterface.BUTTON_POSITIVE)

        /** Reflects the selected operation and disables duplicate submissions while a request runs. */
        fun render(busy: Boolean) {
            password.visibility = if (mode == Mode.OTP) View.GONE else View.VISIBLE
            otp.visibility = if (mode == Mode.PASSWORD) View.GONE else View.VISIBLE
            send.visibility = otp.visibility
            useOtp.visibility = if (mode == Mode.OTP) View.GONE else View.VISIBLE
            usePassword.visibility = if (mode == Mode.PASSWORD) View.GONE else View.VISIBLE
            register.visibility = if (mode == Mode.REGISTER) View.GONE else View.VISIBLE
            submit.setText(if (mode == Mode.REGISTER) R.string.mp_native_login_create else R.string.mp_native_login_title)
            if (Build.VERSION.SDK_INT >= 26) {
                login.setAutofillHints(View.AUTOFILL_HINT_USERNAME)
                password.setAutofillHints(if (mode == Mode.REGISTER) "newPassword" else View.AUTOFILL_HINT_PASSWORD)
            }
            for (control in listOf(login, password, otp, send, useOtp, usePassword, register, submit)) control.isEnabled = !busy
        }

        /** Clears secrets before asking for a different proof. */
        fun select(next: Mode) {
            mode = next
            status.text = ""
            password.text.clear()
            otp.text.clear()
            render(false)
        }

        /** Calls the SDK once and displays a safe, localized status while the dialog is open. */
        fun perform(action: suspend () -> Unit) {
            if (request?.isActive == true || outcome.isCompleted) return
            status.text = ""
            render(true)
            request = launch {
                try {
                    action()
                } catch (failure: CancellationException) {
                    throw failure
                } catch (failure: Exception) {
                    if (!outcome.isCompleted) {
                        when ((failure as? NativeAccountException.Platform)?.code) {
                            1104 -> {
                                select(Mode.OTP)
                                status.setText(R.string.mp_native_login_otp_required)
                            }
                            1005 -> status.setText(R.string.mp_native_login_rate_limited)
                            1001, 1100 -> status.setText(R.string.mp_native_login_invalid)
                            else -> status.setText(R.string.mp_native_login_failed)
                        }
                    }
                } finally {
                    if (!outcome.isCompleted) render(false)
                }
            }
        }

        useOtp.setOnClickListener { select(Mode.OTP) }
        usePassword.setOnClickListener { select(Mode.PASSWORD) }
        register.setOnClickListener { select(Mode.REGISTER) }
        send.setOnClickListener {
            val contact = login.text.toString().trim()
            if (contact.isEmpty()) {
                status.setText(R.string.mp_native_login_invalid)
            } else {
                val purpose = if (mode == Mode.REGISTER) NativeOtpPurpose.REGISTER else NativeOtpPurpose.LOGIN
                perform {
                    sdk.requestNativeOtp(contact, purpose)
                    if (!outcome.isCompleted) status.setText(R.string.mp_native_login_code_sent)
                }
            }
        }
        submit.setOnClickListener {
            val contact = login.text.toString().trim()
            val secret = password.text.toString()
            val code = otp.text.toString()
            val selected = mode
            if (contact.isEmpty() || (selected != Mode.OTP && secret.isEmpty()) ||
                (selected != Mode.PASSWORD && (code.length != 6 || !code.all { it in '0'..'9' })) ||
                (selected == Mode.REGISTER && secret.length < 8)) {
                status.setText(R.string.mp_native_login_invalid)
            } else {
                perform {
                    // UniFFI work may already commit the account when the caller closes the window.
                    withContext(NonCancellable) {
                        when (selected) {
                            Mode.PASSWORD -> sdk.loginNativeAccount(contact, NativeLoginProof.Password(secret))
                            Mode.OTP -> sdk.loginNativeAccount(contact, NativeLoginProof.Otp(code))
                            Mode.REGISTER -> {
                                val kind = if (contact.startsWith("+")) NativeLoginIdKind.PHONE else NativeLoginIdKind.EMAIL
                                sdk.registerNativeAccount(contact, kind, secret, code)
                            }
                        }
                        accepted()
                        outcome.complete(true)
                    }
                }
            }
        }

        render(false)
        try {
            outcome.await()
        } finally {
            dialog.dismiss()
            login.text.clear()
            password.text.clear()
            otp.text.clear()
            withContext(NonCancellable) { request?.join() }
        }
    }

    /** Creates a field without persisting credentials in Activity state. */
    private fun field(viewId: Int, label: Int, kind: Int): EditText = EditText(activity).apply {
        id = viewId
        setHint(label)
        setSingleLine(true)
        inputType = kind
        isSaveEnabled = false
    }

    /** Creates a form action using Android's current theme. */
    private fun action(label: Int): Button = Button(activity).apply { setText(label) }
}
