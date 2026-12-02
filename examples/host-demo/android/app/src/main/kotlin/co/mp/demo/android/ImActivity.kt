package co.mp.demo.android

import android.app.Activity
import android.os.Bundle
import android.text.Editable
import android.text.TextWatcher
import android.util.Log
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import co.mp.sdk.EventListener
import co.mp.sdk.ImClient
import co.mp.sdk.ImHistoryQuery
import co.mp.sdk.ImMessageEvent
import co.mp.sdk.ImMessageListener
import co.mp.sdk.ImSendState
import co.mp.sdk.NativeAccountException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File

internal const val IM_PROFILE = "co.mp.demo.android.im_profile"
internal const val IM_HISTORY_PAGE_SIZE = 5
private val PRIVATE_CONVERSATION = Regex("dm:[1-9][0-9]*:[1-9][0-9]*")

/** Local host controls for an admitted SDK private conversation. */
class ImActivity : Activity() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private lateinit var profileDir: File
    private lateinit var status: TextView
    private lateinit var account: TextView
    private lateinit var conversation: EditText
    private lateinit var draft: EditText
    private lateinit var transcript: LinearLayout
    private lateinit var receipt: TextView
    private lateinit var connectButton: Button
    private lateinit var sendButton: Button
    private var host: BoundHostIm? = null
    private var client: ImClient? = null
    private var operation: Job? = null
    private var sending: Job? = null
    private var pending: PendingMessage? = null
    private var generation: Int = 0

    private data class PendingMessage(val conversation: String, val text: String, val requestId: String)
    internal data class Row(val conversation: String, val sequence: Long, val outgoing: Boolean, val text: String?)

    /** Renders controls and leaves the SDK stopped until the operator connects. */
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val privateProfile = intent.getStringExtra(IM_PROFILE)
        profileDir = if (privateProfile != null && privateProfile.matches(Regex("[a-z0-9-]{1,64}"))) {
            File(cacheDir, privateProfile)
        } else {
            filesDir
        }
        setContentView(buildPanel())
        status.text = if (profileFile().isFile) "未连接" else "请配置本机 IM 宿主"
    }

    /** Cancels UI callbacks and releases the native application launch. */
    override fun onDestroy() {
        scope.cancel()
        client?.close()
        host?.let { previous -> CoroutineScope(Dispatchers.IO).launch { closeHost(previous) } }
        super.onDestroy()
    }

    /** Constructs the demo interface with individually addressable Android controls. */
    private fun buildPanel(): LinearLayout = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        val padding = (16 * resources.displayMetrics.density).toInt()
        setPadding(padding, padding, padding, padding)
        status = TextView(context).apply { id = R.id.im_connection }
        addView(status)
        account = TextView(context).apply { id = R.id.im_account }
        addView(account)
        connectButton = addAction(R.id.im_connect, "连接 / 重连", ::connect)
        conversation = EditText(context).apply {
            id = R.id.im_conversation
            hint = "私聊会话 dm:<较小账号 ID>:<较大账号 ID>"
            setSingleLine(true)
        }
        addView(conversation)
        addAction(R.id.im_history, "打开会话历史", ::loadHistory)
        transcript = LinearLayout(context).apply {
            id = R.id.im_transcript
            orientation = LinearLayout.VERTICAL
        }
        conversation.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(text: CharSequence?, start: Int, count: Int, after: Int) = Unit
            override fun onTextChanged(text: CharSequence?, start: Int, before: Int, count: Int) = Unit
            override fun afterTextChanged(text: Editable?) = removeOtherConversations(currentConversation())
        })
        addView(ScrollView(context).apply { addView(transcript) }, LinearLayout.LayoutParams(-1, 0, 1f))
        draft = EditText(context).apply {
            id = R.id.im_message
            hint = "输入消息"
            setSingleLine(true)
        }
        addView(draft)
        sendButton = addAction(R.id.im_send, "发送", ::send)
        receipt = TextView(context).apply { id = R.id.im_receipt }
        addView(receipt)
        addAction(R.id.im_logout, "退出 IM", ::logout)
    }

    /** Adds a native button that dispatches one screen action. */
    private fun LinearLayout.addAction(viewId: Int, label: String, action: () -> Unit): Button =
        Button(context).apply {
            id = viewId
            text = label
            setOnClickListener { action() }
            addView(this)
        }

    /** Resolves config inside app-private files or the instrumentation's isolated slot. */
    private fun profileFile(): File = File(profileDir, "im-host.json")

    /** Connects the approved app and renders real readiness updates across reconnects. */
    private fun connect() {
        if (operation?.isActive == true) return
        if (!profileFile().isFile) {
            status.text = "请配置本机 IM 宿主"
            return
        }
        operation = scope.launch {
            connectButton.isEnabled = false
            status.text = "连接中"
            try {
                val session = host ?: openProfile().also { host = it }
                val connected = session.connect()
                val userId = try {
                    connected.userId()
                } catch (failure: Exception) {
                    connected.close()
                    throw failure
                }
                client?.close()
                client = connected
                account.text = "账号 $userId"
                status.text = "在线"
            } catch (failure: CancellationException) {
                throw failure
            } catch (failure: Exception) {
                logFailure("connect", failure)
                status.text = if (failure is NativeAccountException.Platform && failure.code == 9003) {
                    if (host == null) "已取消登录" else "已取消授权"
                } else {
                    "连接失败，请重试"
                }
            } finally {
                connectButton.isEnabled = true
            }
        }
    }

    /** Loads the local profile off the UI thread, then binds its launch on the screen's scope. */
    private suspend fun openProfile(): BoundHostIm {
        val profile = withContext(Dispatchers.IO) { JSONObject(profileFile().readText()) }
        val instance = ++generation
        val readiness = object : EventListener {
            override fun onEvent(eventJson: String) = onReadiness(instance, eventJson)
        }
        return BoundHostIm.open(this, profile, File(profileDir, "im-storage"), incomingMessages(instance), readiness)
    }

    /** Maps the platform's subscribed connection axis to a user-visible status. */
    private fun onReadiness(instance: Int, event: String) {
        val vector = JSONObject(event).optJSONObject("payload")?.optJSONObject("vector") ?: return
        scope.launch {
            if (instance != generation) return@launch
            status.text = when (vector.optString("connection")) {
                "online" -> if (vector.optString("im") == "caught_up") "在线" else "同步中"
                "connecting" -> "连接中"
                "degraded", "offline" -> "已断开，可重连"
                else -> return@launch
            }
        }
    }

    /** Shows committed callbacks for the selected conversation and reloads after a gap. */
    private fun incomingMessages(instance: Int): ImMessageListener = object : ImMessageListener {
        override fun onMessage(message: ImMessageEvent) {
            scope.launch {
                if (instance != generation) return@launch
                if (conversation.text.isBlank()) conversation.setText(message.conversation)
                if (currentConversation() == message.conversation) {
                    addMessage(Row(message.conversation, message.convSeq, message.outgoing, message.text))
                }
            }
        }

        override fun onHistoryRequired(skipped: ULong) {
            scope.launch { if (instance == generation) loadHistory() }
        }
    }

    /** Loads the recent committed messages of the selected private conversation. */
    private fun loadHistory() {
        val active = client ?: return
        val target = selectedConversation() ?: return
        val instance = generation
        scope.launch {
            receipt.text = "读取历史中"
            try {
                val page = active.history(target, ImHistoryQuery(null, null, null, IM_HISTORY_PAGE_SIZE))
                if (instance != generation || target != currentConversation()) return@launch
                removeOtherConversations(target)
                page.messages.sortedBy { it.convSeq }.forEach {
                    addMessage(Row(target, it.convSeq, it.outgoing, it.text))
                }
                receipt.text = "已读历史 ${page.messages.size} 条"
            } catch (failure: CancellationException) {
                throw failure
            } catch (failure: Exception) {
                logFailure("history", failure)
                if (instance == generation) receipt.text = "读取历史失败，请重试"
            }
        }
    }

    /** Queues one exact draft and reuses its client request ID while its outcome is unknown. */
    private fun send() {
        if (sending?.isActive == true) return
        val active = client ?: return
        val target = selectedConversation() ?: return
        val content = draft.text.toString()
        if (content.isBlank()) return
        val message = pending?.takeIf { it.conversation == target && it.text == content }
            ?: PendingMessage(target, content, newRequestId()).also { pending = it }
        sending = scope.launch {
            sendButton.isEnabled = false
            receipt.text = "发送中"
            try {
                active.send(target, message.requestId, content)
                repeat(100) {
                    val state = active.sendStatus(message.requestId)
                    when (state?.state) {
                        ImSendState.SENT -> {
                            val index = requireNotNull(state.convSeq)
                            if (currentConversation() == target) addMessage(Row(target, index, true, content))
                            if (draft.text.toString() == content) draft.text.clear()
                            pending = null
                            receipt.text = "已发送 #$index"
                            return@launch
                        }
                        ImSendState.REJECTED -> {
                            pending = null
                            receipt.text = "发送被拒绝"
                            return@launch
                        }
                        ImSendState.QUEUED, null -> delay(100)
                    }
                }
                receipt.text = "仍在队列中，可重连后重查"
            } catch (failure: CancellationException) {
                throw failure
            } catch (failure: Exception) {
                logFailure("send", failure)
                receipt.text = "发送未确认，可重试"
            } finally {
                sendButton.isEnabled = true
            }
        }
    }

    /** Clears this UI and invites a fresh authorized bind after host logout. */
    private fun logout() {
        if (operation?.isActive == true) return
        val previous = host ?: return
        operation = scope.launch {
            connectButton.isEnabled = false
            generation++
            sending?.cancel()
            try {
                previous.logout()
                status.text = "已退出"
            } catch (failure: CancellationException) {
                throw failure
            } catch (failure: Exception) {
                logFailure("logout", failure)
                status.text = "已关闭会话，撤销需重试"
            } finally {
                pending = null
                client?.close()
                client = null
                host = null
                account.text = ""
                transcript.removeAllViews()
                conversation.text.clear()
                draft.text.clear()
                receipt.text = ""
                try {
                    closeHost(previous)
                } finally {
                    connectButton.isEnabled = true
                }
            }
        }
    }

    /** Reads the selected conversation without surrounding whitespace pasted into the field. */
    private fun currentConversation(): String = conversation.text.toString().trim()

    /** Accepts only a canonical pair of ordered positive numeric account IDs. */
    private fun selectedConversation(): String? {
        val value = currentConversation()
        if (PRIVATE_CONVERSATION.matches(value)) {
            val low = value.substringAfter(':').substringBefore(':').toLongOrNull()
            val high = value.substringAfterLast(':').toLongOrNull()
            if (low != null && high != null && low < high) return value
        }
        receipt.text = "请输入有效的私聊会话"
        return null
    }

    /** Drops display rows that belonged to a previously selected conversation. */
    private fun removeOtherConversations(target: String) {
        for (index in transcript.childCount - 1 downTo 0) {
            if ((transcript.getChildAt(index).tag as Row).conversation != target) transcript.removeViewAt(index)
        }
    }

    /** Inserts a confirmed row in sequence order while deduplicating callbacks and history. */
    private fun addMessage(row: Row) {
        removeOtherConversations(row.conversation)
        var index = 0
        while (index < transcript.childCount && (transcript.getChildAt(index).tag as Row).sequence < row.sequence) {
            index++
        }
        if (index < transcript.childCount && (transcript.getChildAt(index).tag as Row).sequence == row.sequence) return
        transcript.addView(TextView(this).apply {
            tag = row
            text = "${if (row.outgoing) "我" else "对方"} · ${row.text.orEmpty()}"
        }, index)
        if (transcript.childCount > 100) transcript.removeViewAt(0)
    }

    /** Releases a native SDK session while keeping errors clear of private values. */
    private suspend fun closeHost(session: BoundHostIm) {
        try {
            session.close()
        } catch (failure: CancellationException) {
            throw failure
        } catch (failure: Exception) {
            logFailure("close", failure)
        }
    }

    /** Logs only diagnostics without tokens, message content, or account data. */
    private fun logFailure(action: String, failure: Exception) {
        Log.d("HostIm", "$action: ${failure.javaClass.simpleName}")
    }
}
