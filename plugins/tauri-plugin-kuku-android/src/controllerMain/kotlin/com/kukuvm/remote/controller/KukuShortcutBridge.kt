package com.kukuvm.remote.controller

import android.content.Context
import android.content.Intent
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Build
import android.content.pm.ShortcutInfo
import android.content.pm.ShortcutManager
import android.graphics.drawable.Icon

/**
 * Pins a remote `KuKuVM` or phone Android app directly onto the local Android Launcher home screen
 * (`docs/08-KUKU-REMOTE-ARCHITECTURE.md` §7.2).
 *
 * Included in both `controller` (`com.kukuvm.remote`) and `full` (`com.kukuvm.remote.full`) flavors.
 */
object KukuShortcutBridge {

    fun requestPinRemoteAppShortcut(
        context: Context,
        shortcutId: String,
        shortLabel: String,
        launchSchemeUrl: String,
        iconPngBytes: ByteArray?,
    ): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return false
        val sm = context.getSystemService(ShortcutManager::class.java) ?: return false
        if (!sm.isRequestPinShortcutSupported) return false

        val launchIntent = Intent(Intent.ACTION_VIEW, Uri.parse(launchSchemeUrl)).apply {
            setPackage(context.packageName)
            addFlags(Intent.FLAG_ACTIVITY_NEW_DOCUMENT or Intent.FLAG_ACTIVITY_MULTIPLE_TASK)
        }

        val builder = ShortcutInfo.Builder(context, shortcutId)
            .setShortLabel(shortLabel)
            .setLongLabel(shortLabel)
            .setIntent(launchIntent)

        if (iconPngBytes != null && iconPngBytes.isNotEmpty()) {
            BitmapFactory.decodeByteArray(iconPngBytes, 0, iconPngBytes.size)?.let { bmp ->
                builder.setIcon(Icon.createWithAdaptiveBitmap(bmp))
            }
        }

        return sm.requestPinShortcut(builder.build(), null)
    }
}
