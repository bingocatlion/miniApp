package co.mp.demo.android

import android.app.Activity
import android.content.ComponentName
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Bundle
import android.widget.Button
import android.widget.LinearLayout
import android.widget.Toast
import com.didi.dimina.Dimina
import com.didi.dimina.bean.MiniProgram
import org.json.JSONObject

private const val SAMPLE_APP_ID = "wx92269e3b2f304afc"
private const val P2P_ACTION = "co.mp.demo.android.action.P2P"

class MainActivity : Activity() {
    /** Shows the local sample launch action. */
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(Button(context).apply {
                text = "启动示例小程序"
                setOnClickListener { launchBundledSample() }
            })
            addView(Button(context).apply {
                text = "宿主内 IM"
                setOnClickListener { startActivity(Intent(context, ImActivity::class.java)) }
            })
            val peerDemo = Intent(P2P_ACTION).setPackage(packageName)
            val target = packageManager.resolveActivity(peerDemo, PackageManager.MATCH_DEFAULT_ONLY)
            if (target != null) {
                peerDemo.component = ComponentName(target.activityInfo.packageName, target.activityInfo.name)
                addView(Button(context).apply {
                    text = "宿主内 P2P"
                    setOnClickListener { startActivity(peerDemo) }
                })
            }
        })
        openNotification(intent)
    }

    /** Handles warm and cold notification launches through the same validated route. */
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        openNotification(intent)
    }

    /** Forwards only the opaque reference to the app-private IM Activity. */
    private fun openNotification(intent: Intent) {
        val reference = intent.takeImPushReference() ?: return
        startActivity(Intent(this, ImActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            .putExtra(IM_PUSH_REFERENCE, reference))
    }

    /** Passes the bundled package metadata to the public Dimina launch API. */
    private fun launchBundledSample() {
        try {
            val metadata = assets.open("jsapp/$SAMPLE_APP_ID/config.json")
                .bufferedReader().use { JSONObject(it.readText()) }
            check(metadata.getString("appId") == SAMPLE_APP_ID)
            val sample = MiniProgram(
                appId = SAMPLE_APP_ID,
                name = metadata.getString("name"),
                path = metadata.getString("path"),
                versionCode = metadata.getInt("versionCode"),
                versionName = metadata.getString("versionName"),
            )
            Dimina.init(applicationContext, Dimina.DiminaConfig.Builder().build())
                .startMiniProgram(this, sample)
        } catch (_: Exception) {
            Toast.makeText(this, "示例小程序启动失败", Toast.LENGTH_LONG).show()
        }
    }
}
