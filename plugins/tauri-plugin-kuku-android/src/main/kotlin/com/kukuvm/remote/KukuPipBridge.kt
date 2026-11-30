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
import kotlin.math.roundToInt

/**
 * Native Android OS-level Picture-in-Picture (floating window outside app) bridge shared across
 * `controller`, `agent`, and `full` flavors.
 */
object KukuPipBridge {
    @Volatile
    var autoEnterEligible: Boolean = false

    @Volatile
    var aspectWidth: Int = 16

    @Volatile
    var aspectHeight: Int = 9

    fun isPipSupported(activity: Activity): Boolean {
        return activity.packageManager.hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE)
    }

    fun isPipPermissionAllowed(context: Context): Boolean {
        val appOps = context.getSystemService(AppOpsManager::class.java) ?: return true
        val mode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            appOps.unsafeCheckOpNoThrow(
                AppOpsManager.OPSTR_PICTURE_IN_PICTURE,
                Process.myUid(),
                context.packageName,
            )
        } else {
            @Suppress("DEPRECATION")
            appOps.checkOpNoThrow(
                AppOpsManager.OPSTR_PICTURE_IN_PICTURE,
                Process.myUid(),
                context.packageName,
            )
        }
        return mode == AppOpsManager.MODE_ALLOWED || mode == AppOpsManager.MODE_DEFAULT
    }

    fun openPipPermissionSettings(activity: Activity) {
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

    private fun clampedRational(width: Int, height: Int): Rational {
        val w = if (width > 0) width else 16
        val h = if (height > 0) height else 9
        val ratio = (w.toFloat() / h.toFloat()).coerceIn(0.45f, 2.35f)
        val num = (ratio * 1000f).roundToInt().coerceIn(450, 2350)
        return Rational(num, 1000)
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
        if (!isPipSupported(activity)) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            activity.runOnUiThread {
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
        if (!isPipSupported(activity)) {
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
                buildParams(aspectWidth, aspectHeight, autoEnterEligible)
            )
        }.getOrDefault(false)
        return EnterPipOutcome(entered = ok, permissionRequired = false, supported = true)
    }

    fun maybeEnterOnUserLeave(activity: Activity) {
        if (!autoEnterEligible || activity.isInPictureInPictureMode) return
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
