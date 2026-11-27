package com.kukuvm.remote

import android.app.Activity
import android.graphics.Color
import android.os.Build
import android.webkit.WebView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import kotlin.math.roundToInt

/**
 * Bridges real Android Edge-to-Edge WindowInsets (status bar, display cutout,
 * and navigation bar) to CSS variables `--kuku-safe-*` on `<html>`, and keeps
 * system bar icon contrast aligned with the active light/dark theme.
 */
object KukuWindowInsetsBridge {
    @Volatile
    private var attachedWebView: WebView? = null

    fun attach(activity: Activity, webView: WebView) {
        attachedWebView = webView
        activity.runOnUiThread {
            runCatching {
                val window = activity.window
                WindowCompat.setDecorFitsSystemWindows(window, false)
                @Suppress("DEPRECATION")
                window.statusBarColor = Color.TRANSPARENT
                @Suppress("DEPRECATION")
                window.navigationBarColor = Color.TRANSPARENT
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    window.isNavigationBarContrastEnforced = false
                }
                WindowInsetsControllerCompat(window, webView).apply {
                    isAppearanceLightStatusBars = false
                    isAppearanceLightNavigationBars = false
                }
            }
            ViewCompat.setOnApplyWindowInsetsListener(webView) { v, insets ->
                val bars = insets.getInsets(
                    WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout(),
                )
                val density = v.resources.displayMetrics.density.coerceAtLeast(1f)
                val topDp = (bars.top / density).roundToInt()
                val bottomDp = (bars.bottom / density).roundToInt()
                val leftDp = (bars.left / density).roundToInt()
                val rightDp = (bars.right / density).roundToInt()
                val js = buildString {
                    append("window.__KUKU_SAFE_INSETS__={top:")
                    append(topDp)
                    append(",bottom:")
                    append(bottomDp)
                    append(",left:")
                    append(leftDp)
                    append(",right:")
                    append(rightDp)
                    append("};")
                    append("if(document&&document.documentElement){")
                    append("var s=document.documentElement.style;")
                    append("s.setProperty('--kuku-safe-top','").append(topDp).append("px');")
                    append("s.setProperty('--kuku-safe-bottom','").append(bottomDp).append("px');")
                    append("s.setProperty('--kuku-safe-left','").append(leftDp).append("px');")
                    append("s.setProperty('--kuku-safe-right','").append(rightDp).append("px');")
                    append("}")
                }
                v.post { webView.evaluateJavascript(js, null) }
                insets
            }
            ViewCompat.requestApplyInsets(webView)
        }
    }

    fun setSystemBarTheme(activity: Activity, light: Boolean) {
        activity.runOnUiThread {
            runCatching {
                val anchor = attachedWebView ?: activity.window.decorView
                WindowInsetsControllerCompat(activity.window, anchor).apply {
                    isAppearanceLightStatusBars = light
                    isAppearanceLightNavigationBars = light
                }
            }
        }
    }
}
