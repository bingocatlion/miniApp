package co.mp.demo.android

import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import com.google.firebase.FirebaseApp
import com.google.firebase.messaging.FirebaseMessaging
import com.google.firebase.messaging.FirebaseMessagingService
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

internal const val IM_PUSH_REFERENCE = "co.mp.demo.android.im_push_reference"
private val IM_PUSH_REF = Regex("conv_[0-9A-Za-z]{26}")

/** Recognizes the locator shape only. Wire2 verifies visibility for the bound account. */
internal fun privatePushReference(value: String?): String? = value?.takeIf(IM_PUSH_REF::matches)

/** Consumes the routing fields in the launcher intent delivered by the system. */
internal fun Intent.takeImPushReference(): String? {
    if (getStringExtra("type") != "im") return null
    val reference = privatePushReference(getStringExtra("session_ref"))
    removeExtra("session_ref")
    removeExtra("type")
    return reference
}

/** Keeps OS notification permission and Firebase registration separate. */
internal object HostImNotifications {
    private val currentToken = MutableStateFlow<String?>(null)
    val tokens = currentToken.asStateFlow()

    /** Defines the channel used by both background FCM alerts and the simulator test. */
    fun createChannel(context: Context) {
        val channel = NotificationChannel(
            context.getString(R.string.host_im_notification_channel), "IM 消息", NotificationManager.IMPORTANCE_DEFAULT,
        )
        context.getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
    }

    /** Starts renewal after opt-in and retries the current token on later admitted connections. */
    fun requestToken(context: Context, enable: Boolean, onFailure: () -> Unit) {
        if (FirebaseApp.getApps(context).none { it.name == FirebaseApp.DEFAULT_APP_NAME }) return
        val messaging = FirebaseMessaging.getInstance()
        if (enable) messaging.isAutoInitEnabled = true
        if (messaging.isAutoInitEnabled) {
            messaging.token.addOnSuccessListener(::updateToken).addOnFailureListener { onFailure() }
        }
    }

    /** Stores the latest provider token in this process without logging it. */
    fun updateToken(token: String) {
        currentToken.value = token
    }
}

/** Forwards FCM token rotations to the authorized IM screen. */
class HostImFirebaseService : FirebaseMessagingService() {
    override fun onNewToken(token: String) = HostImNotifications.updateToken(token)
}
