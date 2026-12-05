package com.kukuvm.remote

import android.app.Activity
import android.app.AppOpsManager
import android.app.PictureInPictureParams
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Process
import android.provider.Settings
import android.util.Rational
import android.webkit.WebView

/**
 * Native Android OS-level Picture-in-Picture (floating window outside app) bridge shared across
 * `controller`, `agent`, and `full` flavors.
 *
 * Strictly clamps aspect ratios to Android's valid `[100:239, 239:100]` [Rational] range so
 * extreme 32:9 / 48:9 ultrawide desktop monitors or tall foldable screens never trigger
 * `IllegalArgumentException` in [PictureInPictureParams.Builder.setAspectRatio].
 */
object KukuPipBridge {
    private val MIN_PIP_RATIONAL = Rational(100, 239)
    private val MAX_PIP_RATIONAL = Rational(239, 100)
    private val DEFAULT_PIP_RATIONAL = Rational(16, 9)

    @Volatile
    var autoEnterEligible: Boolean = false

    @Volatile
    var aspectWidth: Int = 16

    @Volatile
    var aspectHeight: Int = 9

    fun isPipSupported(activity: Activity): Boolean {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
            activity.packageManager.hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE)
    }

    fun isPipPermissionAllowed(context: Context): Boolean {
        val appOps = context.getSystemService(AppOpsManager::class.java) ?: return true
        @Suppress("DEPRECATION")
        val mode = appOps.unsafeCheckOpNoThrow(
            AppOpsManager.OPSTR_PICTURE_IN_PICTURE,
            Process.myUid(),
            context.packageName,
        )
        return mode == AppOpsManager.MODE_ALLOWED || mode == AppOpsManager.MODE_DEFAULT
    }

    fun openPipPermissionSettings(activity: Activity) {
        if (activity.isFinishing || activity.isDestroyed) return
        val pkgUri = Uri.parse("package:${activity.packageName}")
        val pipIntent = Intent("android.settings.PICTURE_IN_PICTURE_SETTINGS", pkgUri).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        val opened = runCatching {
            activity.startActivity(pipIntent)
            true
        }.getOrDefault(false)
        if (!opened) {
            runCatching {
                val appIntent = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, pkgUri).apply {
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                }
                activity.startActivity(appIntent)
            }
        }
    }

    fun clampedRational(width: Int, height: Int): Rational {
        if (width <= 0 || height <= 0) {
            return DEFAULT_PIP_RATIONAL
        }
        // Normalize oversized dimensions before constructing Rational so GCD & Parcel math never overflow
        var w = width.toLong()
        var h = height.toLong()
        while (w > 65_536L || h > 65_536L) {
            w = (w + 1L) ushr 1
            h = (h + 1L) ushr 1
        }
        val candidate = Rational(w.toInt().coerceAtLeast(1), h.toInt().coerceAtLeast(1))
        if (candidate.isNaN || candidate.isInfinite || candidate.isZero) {
            return DEFAULT_PIP_RATIONAL
        }
        return when {
            candidate < MIN_PIP_RATIONAL -> MIN_PIP_RATIONAL
            candidate > MAX_PIP_RATIONAL -> MAX_PIP_RATIONAL
            else -> candidate
        }
    }

    fun buildParams(width: Int, height: Int, autoEnter: Boolean): PictureInPictureParams {
        val builder = PictureInPictureParams.Builder()
            .setAspectRatio(clampedRational(width, height))
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            builder.setAutoEnterEnabled(autoEnter)
            builder.setSeamlessResizeEnabled(true)
        }
        return builder.build()
    }

    fun updateAutoPipState(activity: Activity, eligible: Boolean, width: Int, height: Int) {
        autoEnterEligible = eligible
        if (width > 0 && height > 0) {
            aspectWidth = width
            aspectHeight = height
        }
        if (!isPipSupported(activity) || activity.isFinishing || activity.isDestroyed) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S || activity.isInPictureInPictureMode) {
            activity.runOnUiThread {
                if (activity.isFinishing || activity.isDestroyed) return@runOnUiThread
                runCatching {
                    val allowed = eligible && isPipPermissionAllowed(activity)
                    activity.setPictureInPictureParams(buildParams(aspectWidth, aspectHeight, allowed))
                }
            }
        }
    }

    data class EnterPipOutcome(
        val entered: Boolean,
        val permissionRequired: Boolean,
        val supported: Boolean,
    )

    fun enterPipNow(activity: Activity, width: Int, height: Int): EnterPipOutcome {
        if (!isPipSupported(activity) || activity.isFinishing || activity.isDestroyed) {
            return EnterPipOutcome(entered = false, permissionRequired = false, supported = false)
        }
        if (width > 0 && height > 0) {
            aspectWidth = width
            aspectHeight = height
        }
        if (!isPipPermissionAllowed(activity)) {
            openPipPermissionSettings(activity)
            return EnterPipOutcome(entered = false, permissionRequired = true, supported = true)
        }
        val ok = runCatching {
            activity.enterPictureInPictureMode(
                buildParams(aspectWidth, aspectHeight, autoEnterEligible),
            )
        }.getOrDefault(false)
        return EnterPipOutcome(entered = ok, permissionRequired = false, supported = true)
    }

    fun maybeEnterOnUserLeave(activity: Activity) {
        if (!autoEnterEligible || activity.isInPictureInPictureMode) return
        if (activity.isFinishing || activity.isDestroyed) return
        if (!isPipSupported(activity) || !isPipPermissionAllowed(activity)) return
        runCatching {
            activity.enterPictureInPictureMode(buildParams(aspectWidth, aspectHeight, true))
        }
    }

    fun notifyWebViewPipChanged(webView: WebView?, inPip: Boolean) {
        val wv = webView ?: return
        wv.post {
            if (inPip) {
                runCatching {
                    wv.onResume()
                    wv.resumeTimers()
                }
            }
            val flag = if (inPip) "1" else "0"
            val boolLit = if (inPip) "true" else "false"
            wv.evaluateJavascript(
                "(function(){document.documentElement.dataset.systemPip='$flag';window.dispatchEvent(new CustomEvent('kuku-system-pip',{detail:{active:$boolLit}}));})();",
                null,
            )
        }
    }
}
