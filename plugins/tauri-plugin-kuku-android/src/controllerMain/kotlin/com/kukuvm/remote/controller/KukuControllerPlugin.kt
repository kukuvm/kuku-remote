package com.kukuvm.remote.controller

import android.Manifest
import android.app.Activity
import android.content.pm.PackageManager
import android.content.pm.ShortcutManager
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
import com.kukuvm.remote.KukuWindowInsetsBridge

@InvokeArg
class SystemBarThemeArgs {
    var light: Boolean = false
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
        KukuWindowInsetsBridge.attach(activity, webView)
    }

    @Command
    fun setSystemBarTheme(invoke: Invoke) {
        val args = invoke.parseArgs(SystemBarThemeArgs::class.java)
        KukuWindowInsetsBridge.setSystemBarTheme(activity, args.light)
        invoke.resolve()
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
}
