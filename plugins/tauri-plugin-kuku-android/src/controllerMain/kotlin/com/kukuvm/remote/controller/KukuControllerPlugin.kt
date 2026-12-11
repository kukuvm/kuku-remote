package com.kukuvm.remote.controller

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ShortcutManager
import android.net.Uri
import android.util.Base64
import android.webkit.WebView
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import com.kukuvm.remote.KukuBiometricBridge
import com.kukuvm.remote.KukuPipBridge
import com.kukuvm.remote.KukuWindowInsetsBridge

@InvokeArg
class ControllerPipArgs {
    var eligible: Boolean = false
    var width: Int = 16
    var height: Int = 9
}

@InvokeArg
class SystemBarThemeArgs {
    var light: Boolean = false
}

@InvokeArg
class ControllerScreenOrientationArgs {
    var orientation: String = "auto"
}

@InvokeArg
class ControllerImmersiveBarsArgs {
    var immersive: Boolean = false
}

@InvokeArg
class ControllerExternalUrlArgs {
    var url: String = ""
}

@InvokeArg
class ControllerBiometricArgs {
    var title: String = ""
    var subtitle: String = ""
    var cancelText: String = ""
}

@InvokeArg
class PinShortcutArgs {
    var shortcutId: String = ""
    lateinit var shortLabel: String
    lateinit var launchSchemeUrl: String
    var iconBase64: String? = null
}

/**
 * Tauri 2 Controller Plugin (`com.kukuvm.remote` & `.full`, `docs/08` §6.2 & §7.2).
 */
@TauriPlugin
class KukuControllerPlugin(private val activity: Activity) : Plugin(activity) {

    override fun load(webView: WebView) {
        super.load(webView)
        runCatching { activity.getExternalFilesDir("diagnostics")?.mkdirs() }
        KukuWindowInsetsBridge.attach(activity, webView)
    }

    @Command
    fun setSystemBarTheme(invoke: Invoke) {
        val args = invoke.parseArgs(SystemBarThemeArgs::class.java)
        KukuWindowInsetsBridge.setSystemBarTheme(activity, args.light)
        invoke.resolve()
    }

    @Command
    fun setScreenOrientation(invoke: Invoke) {
        val args = invoke.parseArgs(ControllerScreenOrientationArgs::class.java)
        val applied = KukuWindowInsetsBridge.setScreenOrientation(activity, args.orientation)
        val ret = JSObject()
        ret.put("supported", true)
        ret.put("orientation", applied)
        invoke.resolve(ret)
    }

    @Command
    fun setImmersiveSystemBars(invoke: Invoke) {
        val args = invoke.parseArgs(ControllerImmersiveBarsArgs::class.java)
        KukuWindowInsetsBridge.setImmersiveSystemBars(activity, args.immersive)
        val ret = JSObject()
        ret.put("supported", true)
        ret.put("immersive", args.immersive)
        invoke.resolve(ret)
    }

    @Command
    fun openExternalUrl(invoke: Invoke) {
        val clean = invoke.parseArgs(ControllerExternalUrlArgs::class.java).url.trim()
        if (!clean.startsWith("https://") && !clean.startsWith("http://")) {
            invoke.reject("Only http/https URLs are supported")
            return
        }
        activity.runOnUiThread {
            runCatching {
                val intent = Intent(Intent.ACTION_VIEW, Uri.parse(clean)).apply {
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                }
                activity.startActivity(intent)
                val ret = JSObject()
                ret.put("opened", true)
                invoke.resolve(ret)
            }.onFailure { err ->
                invoke.reject(err.message ?: "Failed to open external browser")
            }
        }
    }

    @Command
    fun checkBiometric(invoke: Invoke) {
        val ret = JSObject()
        ret.put("available", KukuBiometricBridge.isAvailable(activity))
        invoke.resolve(ret)
    }

    @Command
    fun authenticateBiometric(invoke: Invoke) {
        val args = invoke.parseArgs(ControllerBiometricArgs::class.java)
        KukuBiometricBridge.authenticate(
            activity = activity,
            title = args.title,
            subtitle = args.subtitle,
            cancelText = args.cancelText,
        ) { ok, err ->
            val ret = JSObject()
            ret.put("authenticated", ok)
            if (err != null) {
                ret.put("error", err)
            }
            invoke.resolve(ret)
        }
    }

    @Command
    fun ensureCameraPermission(invoke: Invoke) {
        val granted = ContextCompat.checkSelfPermission(activity, Manifest.permission.CAMERA) ==
            PackageManager.PERMISSION_GRANTED
        if (!granted) {
            runCatching {
                ActivityCompat.requestPermissions(activity, arrayOf(Manifest.permission.CAMERA), 1909)
            }
        }
        val ret = JSObject()
        ret.put("granted", granted)
        invoke.resolve(ret)
    }

    @Command
    fun isShortcutSupported(invoke: Invoke) {
        val sm = activity.getSystemService(ShortcutManager::class.java)
        val ret = JSObject()
        ret.put("supported", sm?.isRequestPinShortcutSupported == true)
        invoke.resolve(ret)
    }

    @Command
    fun pinAppShortcut(invoke: Invoke) {
        val args = invoke.parseArgs(PinShortcutArgs::class.java)
        val id = args.shortcutId.trim().ifEmpty {
            "kuku-app-${System.currentTimeMillis()}"
        }
        val iconBytes = args.iconBase64
            ?.takeIf { it.isNotBlank() }
            ?.let { raw ->
                runCatching {
                    Base64.decode(raw.substringAfter("base64,", raw), Base64.DEFAULT)
                }.getOrNull()
            }

        val accepted = KukuShortcutBridge.requestPinRemoteAppShortcut(
            context = activity,
            shortcutId = id,
            shortLabel = args.shortLabel.take(24).ifEmpty { "KuKu App" },
            launchSchemeUrl = args.launchSchemeUrl,
            iconPngBytes = iconBytes,
        )
        val ret = JSObject()
        ret.put("accepted", accepted)
        ret.put("shortcutId", id)
        invoke.resolve(ret)
    }

    @Command
    fun setAutoPipState(invoke: Invoke) {
        val args = invoke.parseArgs(ControllerPipArgs::class.java)
        KukuPipBridge.updateAutoPipState(activity, args.eligible, args.width, args.height)
        val ret = JSObject()
        ret.put("supported", KukuPipBridge.isPipSupported(activity))
        ret.put("allowed", KukuPipBridge.isPipPermissionAllowed(activity))
        invoke.resolve(ret)
    }

    @Command
    fun enterPipMode(invoke: Invoke) {
        val args = invoke.parseArgs(ControllerPipArgs::class.java)
        activity.runOnUiThread {
            val res = KukuPipBridge.enterPipNow(activity, args.width, args.height)
            val ret = JSObject()
            ret.put("entered", res.entered)
            ret.put("permissionRequired", res.permissionRequired)
            ret.put("supported", res.supported)
            invoke.resolve(ret)
        }
    }
}
