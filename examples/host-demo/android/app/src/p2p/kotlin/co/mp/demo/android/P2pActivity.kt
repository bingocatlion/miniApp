package co.mp.demo.android

import android.app.Activity
import android.os.Bundle
import android.util.Log
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import co.mp.sdk.P2pDelivery
import co.mp.sdk.P2pMailboxBatch
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File

private const val MAILBOX_LIMIT: UShort = 10u

/** Presents the capabilities of one bound native P2P session. */
class P2pActivity : Activity() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private lateinit var status: TextView
    private lateinit var peers: LinearLayout
    private lateinit var draft: EditText
    private lateinit var directResults: LinearLayout
    private lateinit var mailboxResults: LinearLayout
    private var operation: Job? = null
    private var host: BoundHostP2p? = null
    private var pendingBatch: P2pMailboxBatch? = null

    /** Loads the shell before starting any operation on the native session. */
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(ScrollView(this).apply { addView(buildPanel()) })
        status.text = if (profileFile().isFile) "未绑定" else "请配置本机 P2P 宿主"
    }

    /** Cancels ongoing UI work before releasing any still-owned native handles. */
    override fun onDestroy() {
        val unfinished = operation
        scope.cancel()
        CoroutineScope(Dispatchers.Main.immediate).launch {
            unfinished?.join()
            runCatching { closeSession() }.onFailure { logFailure("destroy", it) }
        }
        super.onDestroy()
    }

    /** Creates the host controls and scrollable results. */
    private fun buildPanel(): LinearLayout = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        val padding = (16 * resources.displayMetrics.density).toInt()
        setPadding(padding, padding, padding, padding)
        status = TextView(context).apply { id = R.id.p2p_status }
        addView(status)
        addAction(R.id.p2p_open, "绑定 P2P 会话", ::open)
        addAction(R.id.p2p_listen, "开启监听", ::listen)
        addAction(R.id.p2p_discover, "发现设备", ::discover)
        peers = LinearLayout(context).apply {
            id = R.id.p2p_peers
            orientation = LinearLayout.VERTICAL
        }
        addView(peers)
        draft = EditText(context).apply {
            id = R.id.p2p_draft
            hint = "已加密数据的标准 Base64"
            maxLines = 5
        }
        addView(draft)
        addAction(R.id.p2p_send, "发送密文", ::send)
        addAction(R.id.p2p_receive, "读取直连消息", ::receive)
        directResults = addResults(R.id.p2p_direct_results)
        addAction(R.id.p2p_mailbox, "同步设备邮箱", ::syncMailbox)
        mailboxResults = addResults(R.id.p2p_mailbox_results)
        addAction(R.id.p2p_ack, "确认当前邮箱批次", ::acknowledge)
        addAction(R.id.p2p_close, "关闭 P2P 会话", ::close)
    }

    /** Adds one native control without binding it to a background thread. */
    private fun LinearLayout.addAction(viewId: Int, label: String, action: () -> Unit) {
        addView(Button(context).apply {
            id = viewId
            text = label
            setOnClickListener { action() }
        })
    }

    /** Keeps received data and unconfirmed mailbox data visible independently. */
    private fun LinearLayout.addResults(viewId: Int): LinearLayout = LinearLayout(context).also {
        it.id = viewId
        it.orientation = LinearLayout.VERTICAL
        addView(it)
    }

    /** Reads the installed private profile without exposing its contents to other apps. */
    private fun profileFile(): File = File(filesDir, "p2p-host.json")

    /** Starts a session after loading the local configuration off the UI thread. */
    private fun open() = runAction("bind", "绑定中") {
        if (host == null) {
            val profile = withContext(Dispatchers.IO) { JSONObject(profileFile().readText()) }
            host = BoundHostP2p.open(applicationContext, profile, File(filesDir, "p2p-storage"))
        }
        status.text = "已绑定"
    }

    /** Starts or reuses the native listener and shows its assigned endpoint. */
    private fun listen() = withHost("listen", "开启监听中") { active ->
        val peer = active.client.listen()
        status.text = "已监听 ${peer.endpointId}"
    }

    /** Lists the application's registered peers as selectable buttons. */
    private fun discover() = withHost("discover", "发现设备中") { active ->
        val visible = active.client.discover()
        peers.removeAllViews()
        visible.forEach { peer ->
            peers.addView(Button(this).apply {
                text = "${peer.displayName.ifBlank { "设备 ${peer.id.deviceId}" }}\n${peer.id.endpointId}"
                setOnClickListener {
                    withHost("connect", "连接设备中") {
                        it.connect(peer.id)
                        status.text = "已连接 ${peer.id.endpointId}"
                    }
                }
            })
        }
        status.text = "发现 ${visible.size} 个设备"
    }

    /** Sends exactly the confirmed draft and shows its direct or queued receipt. */
    private fun send() = withHost("send", "发送中") { active ->
        val submitted = draft.text.toString()
        val receipt = active.send(submitted)
        val delivery = when (receipt.delivery) {
            P2pDelivery.SENT -> "已直连送达"
            P2pDelivery.QUEUED -> "已进入设备邮箱"
        }
        if (draft.text.toString() == submitted) draft.text.clear()
        status.text = "$delivery ${receipt.traceId}"
    }

    /** Reads incoming opaque data from the listener and shows its trace and bytes. */
    private fun receive() = withHost("receive", "读取直连消息中") { active ->
        val messages = active.client.receive()
        directResults.showRows(messages.map {
            "${it.traceId}\n${it.endpointId}\n${P2pDemoPayload.encode(it.encryptedPayload)}"
        })
        status.text = "收到 ${messages.size} 条直连消息"
    }

    /** Displays the device mailbox without confirming any item. */
    private fun syncMailbox() = withHost("mailbox_sync", "同步设备邮箱中") { active ->
        val batch = active.client.mailboxSync(MAILBOX_LIMIT)
        try {
            val items = batch.items()
            val rows = items.map { item ->
                buildString {
                    append(item.traceId)
                    append('\n')
                    append(P2pDemoPayload.encode(item.encryptedPayload))
                    item.encryptedFileRefs.forEach { append('\n').append(it) }
                }
            }
            mailboxResults.showRows(rows)
            val previous = pendingBatch
            pendingBatch = batch.takeIf { items.isNotEmpty() }
            previous?.close()
            status.text = "邮箱 ${items.size} 条待确认"
        } finally {
            if (pendingBatch !== batch) batch.close()
        }
    }

    /** Confirms only a batch already displayed to the operator. */
    private fun acknowledge() = withHost("mailbox_ack", "确认邮箱中") {
        val batch = pendingBatch
        if (batch == null) {
            status.text = "没有待确认的邮箱批次"
            return@withHost
        }
        val ack = batch.acknowledge()
        pendingBatch = null
        batch.close()
        mailboxResults.removeAllViews()
        status.text = "已确认 ${ack.deletedItemIds.size} 条，已处理 ${ack.missingItemIds.size} 条"
    }

    /** Stops this session and clears its local view data. */
    private fun close() = runAction("close", "关闭中") {
        closeSession()
        peers.removeAllViews()
        directResults.removeAllViews()
        mailboxResults.removeAllViews()
        draft.text.clear()
        status.text = "已关闭"
    }

    /** Releases local view handles, then unbinds the native listener and app. */
    private suspend fun closeSession() {
        val batch = pendingBatch
        val previous = host
        pendingBatch = null
        host = null
        try {
            batch?.close()
        } finally {
            previous?.close()
        }
    }

    /** Renders exact response data as selectable text. */
    private fun LinearLayout.showRows(rows: List<String>) {
        removeAllViews()
        rows.forEach { row ->
            addView(TextView(context).apply {
                text = row
                setTextIsSelectable(true)
            })
        }
    }

    /** Checks that a session is open before dispatching its operation. */
    private fun withHost(action: String, progress: String, block: suspend (BoundHostP2p) -> Unit) {
        runAction(action, progress) {
            val active = host
            if (active == null) status.text = "请先绑定 P2P 会话" else block(active)
        }
    }

    /** Keeps session, link and mailbox view mutations serialized on the screen. */
    private fun runAction(action: String, progress: String, block: suspend () -> Unit) {
        if (operation?.isActive == true) return
        operation = scope.launch {
            status.text = progress
            Log.d("HostP2pDemo", "action=$action started")
            try {
                block()
                Log.d("HostP2pDemo", "action=$action finished")
            } catch (failure: CancellationException) {
                throw failure
            } catch (failure: IllegalArgumentException) {
                logFailure(action, failure)
                status.text = if (action == "send") "请输入 1–65536 字节的标准 Base64 密文" else "操作失败，请重试"
            } catch (failure: Exception) {
                logFailure(action, failure)
                status.text = "操作失败，请重试"
            }
        }
    }

    /** Logs operation names and failure classes without identity or payload values. */
    private fun logFailure(action: String, failure: Throwable) {
        Log.i("HostP2pDemo", "action=$action result=${failure.javaClass.simpleName}")
    }
}
