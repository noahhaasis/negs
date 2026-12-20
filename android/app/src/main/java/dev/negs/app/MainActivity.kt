package dev.negs.app

import android.content.ComponentCallbacks2
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.view.KeyEvent
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import dev.negs.app.ui.EditorScreen
import dev.negs.app.ui.NegsTheme

class MainActivity : ComponentActivity() {
    private val editor: Editor by viewModels()
    var onVolumeShutter: (() -> Unit)? = null

    override fun onKeyDown(keyCode: Int, event: KeyEvent?): Boolean {
        val shutter = onVolumeShutter
        if (shutter != null && (keyCode == KeyEvent.KEYCODE_VOLUME_DOWN || keyCode == KeyEvent.KEYCODE_CAMERA)) {
            if (event?.repeatCount == 0) shutter()
            return true
        }
        return super.onKeyDown(keyCode, event)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        I18n.start(applicationContext)
        if (savedInstanceState == null) opened(intent)
        setContent { NegsTheme { EditorScreen(editor) } }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        opened(intent)
    }

    /** "Open with" and "Share to" Negs: a photograph, preset files, or a preset link. */
    @Suppress("DEPRECATION")
    private fun opened(intent: Intent?) {
        intent ?: return
        val uris: List<Uri> = when (intent.action) {
            Intent.ACTION_VIEW, Intent.ACTION_EDIT -> listOfNotNull(intent.data)
            Intent.ACTION_SEND -> listOfNotNull(intent.getParcelableExtra(Intent.EXTRA_STREAM))
            Intent.ACTION_SEND_MULTIPLE -> intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty()
            else -> emptyList()
        }
        val type = intent.type.orEmpty()
        val presets = uris.filter { type == "application/json" || it.lastPathSegment.orEmpty().endsWith(".json", ignoreCase = true) }
        when {
            presets.isNotEmpty() -> editor.importPresets(presets)
            uris.isNotEmpty() -> editor.open(uris.first())
            intent.action == Intent.ACTION_SEND -> intent.getStringExtra(Intent.EXTRA_TEXT)?.let { text ->
                if (!editor.importPresetLink(text)) editor.notify(tr("There’s no preset link in what was shared."))
            }
        }
    }

    override fun onResume() {
        super.onResume()
        editor.resumed()
    }

    @Deprecated("Deprecated in Java")
    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        if (level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW) editor.trimMemory(level)
    }
}
