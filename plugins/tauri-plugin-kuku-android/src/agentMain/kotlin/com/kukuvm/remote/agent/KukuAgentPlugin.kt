package com.kukuvm.remote.agent

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.PowerManager
import androidx.activity.result.ActivityResult
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File

@InvokeArg
class AgentInstallArgs {
    lateinit var packageFiles: List<String>
}

@InvokeArg
class AgentWizardArgs {
    lateinit var step: String // "restricted_settings" | "accessibility" | "battery" | "autostart"
}

@InvokeArg
class BlackoutArgs {
    var enabled: Boolean = false
}

/**
 * Tauri 2 Android Agent Plugin (`com.kukuvm.remote.agent` & `.full`, `docs/08` §6.2).
 *
 * Compiled ONLY into `agent` and `full` productFlavors (physically omitted from `controller` APK).
 */
@TauriPlugin
class KukuAgentPlugin(private val activity: Activity) : Plugin(activity) {

    @Command
    fun getAgentStatus(invoke: Invoke) {
        val svc = KukuAccessibilityService.instance
        val pm = activity.getSystemService(Context.POWER_SERVICE) as? PowerManager
        val ret = JSObject()
        ret.put("accessibilityEnabled", svc != null)
        ret.put("mediaProjectionActive", KukuMediaProjectionService.isCapturing())
        ret.put("batteryWhitelist", pm?.isIgnoringBatteryOptimizations(activity.packageName) == true)
        ret.put("manufacturer", Build.MANUFACTURER)
        invoke.resolve(ret)
    }

    @Command
    fun requestScreenCapture(invoke: Invoke) {
        if (KukuMediaProjectionService.isCapturing()) {
            val ret = JSObject()
            ret.put("capturing", true)
            invoke.resolve(ret)
            return
        }
        val mpm = activity.getSystemService(Context.MEDIA_PROJECTION_SERVICE) as MediaProjectionManager
        startActivityForResult(invoke, mpm.createScreenCaptureIntent(), "onMediaProjectionResult")
    }

    @ActivityCallback
    private fun onMediaProjectionResult(invoke: Invoke, result: ActivityResult) {
        val data = result.data
        if (result.resultCode == Activity.RESULT_OK && data != null) {
            val svcIntent = Intent(activity, KukuMediaProjectionService::class.java).apply {
                action = KukuMediaProjectionService.ACTION_START
                putExtra(KukuMediaProjectionService.EXTRA_RESULT_CODE, result.resultCode)
                putExtra(KukuMediaProjectionService.EXTRA_RESULT_DATA, data)
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                activity.startForegroundService(svcIntent)
            } else {
                activity.startService(svcIntent)
            }
            val ret = JSObject()
            ret.put("capturing", true)
            invoke.resolve(ret)
        } else {
            invoke.reject("screen capture permission denied by user")
        }
    }

    @Command
    fun setBlackoutKeepAwake(invoke: Invoke) {
        val enabled = invoke.parseArgs(BlackoutArgs::class.java).enabled
        KukuAccessibilityService.instance?.setBlackoutOverlayEnabled(enabled)
        val ret = JSObject()
        ret.put("enabled", enabled)
        invoke.resolve(ret)
    }

    @Command
    fun installSplitPackages(invoke: Invoke) {
        val args = invoke.parseArgs(AgentInstallArgs::class.java)
        val files = args.packageFiles.map { File(it) }
        KukuPackageInstallerBridge.installFiles(activity, files) { ok, msg ->
            if (ok) {
                val ret = JSObject()
                ret.put("detail", msg)
                invoke.resolve(ret)
            } else {
                invoke.reject(msg)
            }
        }
    }

    @Command
    fun openPermissionWizard(invoke: Invoke) {
        val args = invoke.parseArgs(AgentWizardArgs::class.java)
        val opened = when (args.step) {
            "restricted_settings" -> OemKeepAliveHelper.openAppDetailsForRestrictedSettings(activity)
            "accessibility" -> OemKeepAliveHelper.openAccessibilitySettings(activity)
            "battery" -> OemKeepAliveHelper.requestIgnoreBatteryOptimizations(activity)
            "autostart" -> OemKeepAliveHelper.openOemAutoStartSettings(activity)
            else -> OemKeepAliveHelper.openAccessibilitySettings(activity)
        }
        val ret = JSObject()
        ret.put("opened", opened)
        invoke.resolve(ret)
    }
}
