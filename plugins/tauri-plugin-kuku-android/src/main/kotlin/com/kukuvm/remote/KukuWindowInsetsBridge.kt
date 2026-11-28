package com.kukuvm.remote

import android.app.Activity
import android.graphics.Color
import android.os.Build
import android.webkit.WebView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsAnimationCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import kotlin.math.roundToInt

/**
 * Bridges real Android Edge-to-Edge WindowInsets (status bar, display cutout,
 * navigation bar, and soft keyboard IME height) to CSS variables `--kuku-safe-*`
 * & `--kuku-ime-bottom` on `<html>`, firing `'kuku-ime-inset'` events so floating
 * input docks track the soft keyboard instantaneously.
 */
object KukuWindowInsetsBridge {
    @Volatile
    private var attachedWebView: WebView? = null

    private fun pushInsetsToJs(webView: WebView, density: Float, insets: WindowInsetsCompat) {
        val bars = insets.getInsets(
            WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout(),
        )
        val ime = insets.getInsets(WindowInsetsCompat.Type.ime())
        val topDp = (bars.top / density).roundToInt().coerceAtLeast(0)
        val bottomDp = (bars.bottom / density).roundToInt().coerceAtLeast(0)
        val leftDp = (bars.left / density).roundToInt().coerceAtLeast(0)
        val rightDp = (bars.right / density).roundToInt().coerceAtLeast(0)
        val imeBottomDp = (ime.bottom / density).roundToInt().coerceAtLeast(0)
        val winHeightDp = (webView.height / density).roundToInt().coerceAtLeast(0)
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
            append("window.__KUKU_WIN_HEIGHT__=").append(winHeightDp).append(";")
            append("window.__KUKU_IME_BOTTOM__=").append(imeBottomDp).append(";")
            append("if(document&&document.documentElement){")
            append("var s=document.documentElement.style;")
            append("s.setProperty('--kuku-safe-top','").append(topDp).append("px');")
            append("s.setProperty('--kuku-safe-bottom','").append(bottomDp).append("px');")
            append("s.setProperty('--kuku-safe-left','").append(leftDp).append("px');")
            append("s.setProperty('--kuku-safe-right','").append(rightDp).append("px');")
            append("s.setProperty('--kuku-ime-bottom','").append(imeBottomDp).append("px');")
            append("}")
            append("window.dispatchEvent(new CustomEvent('kuku-ime-inset',{detail:")
            append(imeBottomDp)
            append("}));")
        }
        webView.post { webView.evaluateJavascript(js, null) }
    }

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
                val density = v.resources.displayMetrics.density.coerceAtLeast(1f)
                pushInsetsToJs(webView, density, insets)
                insets
            }
            ViewCompat.setWindowInsetsAnimationCallback(
                webView,
                object : WindowInsetsAnimationCompat.Callback(DISPATCH_MODE_CONTINUE_ON_SUBTREE) {
                    override fun onProgress(
                        insets: WindowInsetsCompat,
                        runningAnimations: MutableList<WindowInsetsAnimationCompat>,
                    ): WindowInsetsCompat {
                        val density = webView.resources.displayMetrics.density.coerceAtLeast(1f)
                        pushInsetsToJs(webView, density, insets)
                        return insets
                    }
                },
            )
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
