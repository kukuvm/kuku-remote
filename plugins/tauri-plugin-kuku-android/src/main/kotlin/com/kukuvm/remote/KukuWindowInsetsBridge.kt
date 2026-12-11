package com.kukuvm.remote

import android.app.Activity
import android.content.pm.ActivityInfo
import android.graphics.Color
import android.os.Build
import android.view.WindowManager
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
 *
 * Also coordinates native `Activity.requestedOrientation` and transient immersive
 * system bars across all Android flavors (`controller`, `agent`, `full`).
 */
object KukuWindowInsetsBridge {
    @Volatile
    private var attachedWebView: WebView? = null

    @Volatile
    private var immersiveActive: Boolean = false

    @Volatile
    private var lightSystemBars: Boolean = false

    private fun pushInsetsToJs(webView: WebView, density: Float, insets: WindowInsetsCompat) {
        webView.post {
            val bars = insets.getInsets(
                WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout(),
            )
            val ime = insets.getInsets(WindowInsetsCompat.Type.ime())
            val topDp = (bars.top / density).roundToInt().coerceAtLeast(0)
            val bottomDp = (bars.bottom / density).roundToInt().coerceAtLeast(0)
            val leftDp = (bars.left / density).roundToInt().coerceAtLeast(0)
            val rightDp = (bars.right / density).roundToInt().coerceAtLeast(0)
            val imeRawDp = (ime.bottom / density).roundToInt().coerceAtLeast(0)
            val winHeightDp = (webView.height / density).roundToInt().coerceAtLeast(0)

            val rootHeightPx = webView.rootView?.height ?: 0
            val rootHeightDp = (rootHeightPx / density).roundToInt().coerceAtLeast(0)
            val loc = IntArray(2)
            if (webView.isAttachedToWindow) {
                webView.getLocationOnScreen(loc)
            }
            val webViewTopDp = (loc[1] / density).roundToInt().coerceAtLeast(0)
            val imeOverlapDp = if (ime.bottom > 0 && rootHeightPx > 0 && webView.height > 0) {
                val webViewBottomPx = loc[1] + webView.height
                val imeTopPx = rootHeightPx - ime.bottom
                val overlapPx = (webViewBottomPx - imeTopPx).coerceAtLeast(0).coerceAtMost(ime.bottom)
                (overlapPx / density).roundToInt().coerceAtLeast(0)
            } else {
                0
            }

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
                append("window.__KUKU_ROOT_HEIGHT__=").append(rootHeightDp).append(";")
                append("window.__KUKU_WEBVIEW_TOP__=").append(webViewTopDp).append(";")
                append("window.__KUKU_WIN_HEIGHT__=").append(winHeightDp).append(";")
                append("window.__KUKU_IME_RAW__=").append(imeRawDp).append(";")
                append("window.__KUKU_IME_OVERLAP__=").append(imeOverlapDp).append(";")
                append("window.__KUKU_IME_BOTTOM__=").append(imeOverlapDp).append(";")
                append("if(document&&document.documentElement){")
                append("var s=document.documentElement.style;")
                append("s.setProperty('--kuku-safe-top','").append(topDp).append("px');")
                append("s.setProperty('--kuku-safe-bottom','").append(bottomDp).append("px');")
                append("s.setProperty('--kuku-safe-left','").append(leftDp).append("px');")
                append("s.setProperty('--kuku-safe-right','").append(rightDp).append("px');")
                append("s.setProperty('--kuku-ime-bottom','").append(imeOverlapDp).append("px');")
                append("}")
                append("window.dispatchEvent(new CustomEvent('kuku-ime-inset',{detail:{raw:")
                append(imeRawDp)
                append(",overlap:")
                append(imeOverlapDp)
                append(",rootHeight:")
                append(rootHeightDp)
                append(",webViewTop:")
                append(webViewTopDp)
                append("}}));")
            }
            webView.evaluateJavascript(js, null)
        }
    }

    fun attach(activity: Activity, webView: WebView) {
        attachedWebView = webView
        activity.runOnUiThread {
            runCatching {
                val window = activity.window
                WindowCompat.setDecorFitsSystemWindows(window, false)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                    val lp = window.attributes
                    if (lp.layoutInDisplayCutoutMode != WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES) {
                        lp.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
                        window.attributes = lp
                    }
                }
                @Suppress("DEPRECATION")
                window.statusBarColor = Color.TRANSPARENT
                @Suppress("DEPRECATION")
                window.navigationBarColor = Color.TRANSPARENT
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    window.isNavigationBarContrastEnforced = false
                }
                WindowCompat.getInsetsController(window, webView).apply {
                    isAppearanceLightStatusBars = lightSystemBars
                    isAppearanceLightNavigationBars = lightSystemBars
                }
            }
            ViewCompat.setOnApplyWindowInsetsListener(webView) { v, insets ->
                val density = v.resources.displayMetrics.density.coerceAtLeast(1f)
                pushInsetsToJs(webView, density, insets)
                insets
            }
            webView.addOnLayoutChangeListener { v, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom ->
                if (left != oldLeft ||
                    top != oldTop ||
                    right - left != oldRight - oldLeft ||
                    bottom - top != oldBottom - oldTop
                ) {
                    val curInsets = ViewCompat.getRootWindowInsets(v)
                    if (curInsets != null) {
                        val density = v.resources.displayMetrics.density.coerceAtLeast(1f)
                        pushInsetsToJs(webView, density, curInsets)
                    }
                }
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
            if (immersiveActive) {
                applyImmersiveStateOnUiThread(activity, true)
            }
            ViewCompat.requestApplyInsets(webView)
        }
    }

    fun refreshInsets(webView: WebView) {
        webView.post {
            if (!webView.isAttachedToWindow) return@post
            ViewCompat.requestApplyInsets(webView)
            val cur = ViewCompat.getRootWindowInsets(webView) ?: return@post
            val density = webView.resources.displayMetrics.density.coerceAtLeast(1f)
            pushInsetsToJs(webView, density, cur)
        }
    }

    fun setSystemBarTheme(activity: Activity, light: Boolean) {
        lightSystemBars = light
        activity.runOnUiThread {
            runCatching {
                val anchor = attachedWebView ?: activity.window.decorView
                WindowCompat.getInsetsController(activity.window, anchor).apply {
                    isAppearanceLightStatusBars = light
                    isAppearanceLightNavigationBars = light
                }
            }
        }
    }

    fun setScreenOrientation(activity: Activity, orientation: String): String {
        val normalized = when (orientation.trim().lowercase()) {
            "landscape" -> "landscape"
            "portrait" -> "portrait"
            else -> "auto"
        }
        val targetRequested = when (normalized) {
            "landscape" -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
            "portrait" -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT
            else -> ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        }
        activity.runOnUiThread {
            runCatching {
                if (activity.requestedOrientation != targetRequested) {
                    activity.requestedOrientation = targetRequested
                }
                if (immersiveActive) {
                    applyImmersiveStateOnUiThread(activity, true)
                }
                attachedWebView?.let { wv ->
                    refreshInsets(wv)
                    wv.postDelayed({
                        if (wv.isAttachedToWindow) {
                            if (immersiveActive) {
                                applyImmersiveStateOnUiThread(activity, true)
                            }
                            refreshInsets(wv)
                        }
                    }, 180L)
                }
            }
        }
        return normalized
    }

    fun setImmersiveSystemBars(activity: Activity, immersive: Boolean) {
        immersiveActive = immersive
        activity.runOnUiThread {
            applyImmersiveStateOnUiThread(activity, immersive)
            attachedWebView?.let { wv ->
                refreshInsets(wv)
                wv.postDelayed({
                    if (wv.isAttachedToWindow) {
                        refreshInsets(wv)
                    }
                }, 180L)
            }
        }
    }

    fun reapplyImmersiveIfNeeded(activity: Activity) {
        if (!immersiveActive) return
        activity.runOnUiThread {
            applyImmersiveStateOnUiThread(activity, true)
        }
    }

    private fun applyImmersiveStateOnUiThread(activity: Activity, immersive: Boolean) {
        runCatching {
            val window = activity.window
            WindowCompat.setDecorFitsSystemWindows(window, false)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                val lp = window.attributes
                val cutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
                if (lp.layoutInDisplayCutoutMode != cutoutMode) {
                    lp.layoutInDisplayCutoutMode = cutoutMode
                    window.attributes = lp
                }
            }
            val anchor = attachedWebView ?: window.decorView
            WindowCompat.getInsetsController(window, anchor).apply {
                systemBarsBehavior =
                    WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                isAppearanceLightStatusBars = lightSystemBars
                isAppearanceLightNavigationBars = lightSystemBars
                if (immersive) {
                    hide(WindowInsetsCompat.Type.systemBars())
                } else {
                    show(WindowInsetsCompat.Type.systemBars())
                }
            }
            attachedWebView?.let { wv ->
                ViewCompat.requestApplyInsets(wv)
            }
        }
    }
}
