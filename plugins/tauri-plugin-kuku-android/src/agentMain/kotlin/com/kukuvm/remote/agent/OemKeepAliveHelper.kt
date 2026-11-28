package com.kukuvm.remote.agent

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings

/**
 * Brand-aware OEM Keep-Alive & Android 13+ Restricted Settings Onboarding Wizard (`docs/08` §2.3.3).
 * Guides users seamlessly through enabling Accessibility on sideloaded `agent`/`full` APKs and
 * whitelisting battery optimization across MIUI / HyperOS, HarmonyOS, ColorOS, and OriginOS.
 */
object OemKeepAliveHelper {

    fun isAccessibilityEnabledInSettings(context: Context): Boolean {
        if (KukuAccessibilityService.isConnected() || KukuAccessibilityService.instance != null) {
            return true
        }
        val enabled = runCatching {
            Settings.Secure.getInt(context.contentResolver, Settings.Secure.ACCESSIBILITY_ENABLED, 0) == 1
        }.getOrDefault(false)
        if (!enabled) return false
        val raw = runCatching {
            Settings.Secure.getString(context.contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES)
        }.getOrNull().orEmpty()
        if (raw.isBlank()) return false
        val fullComp = ComponentName(context.packageName, KukuAccessibilityService::class.java.name)
        val flatFull = fullComp.flattenToString()
        val flatShort = fullComp.flattenToShortString()
        return raw.split(':').any { entry ->
            entry.equals(flatFull, ignoreCase = true) || entry.equals(flatShort, ignoreCase = true)
        }
    }

    fun isRestrictedSettingsLikely(context: Context): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
            return false
        }
        if (isAccessibilityEnabledInSettings(context)) {
            return false
        }
        return runCatching {
            val src = context.packageManager.getInstallSourceInfo(context.packageName)
            val sourceType = src.packageSource
            sourceType == PackageInstaller.PACKAGE_SOURCE_LOCAL_FILE ||
                sourceType == PackageInstaller.PACKAGE_SOURCE_DOWNLOADED_FILE ||
                sourceType == PackageInstaller.PACKAGE_SOURCE_UNSPECIFIED
        }.getOrDefault(true)
    }

    fun openAppDetailsForRestrictedSettings(context: Context): Boolean {
        val intent = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).apply {
            data = Uri.fromParts("package", context.packageName, null)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        return runCatching { context.startActivity(intent) }.isSuccess
    }

    fun openAccessibilitySettings(context: Context): Boolean {
        val compKey = ComponentName(context.packageName, KukuAccessibilityService::class.java.name).flattenToString()
        val showArgs = Bundle().apply {
            putString(":settings:fragment_args_key", compKey)
        }
        val intent = Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS).apply {
            putExtra(":settings:fragment_args_key", compKey)
            putExtra(":settings:show_fragment_args", showArgs)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        if (runCatching { context.startActivity(intent) }.isSuccess) {
            return true
        }
        val plain = Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        return runCatching { context.startActivity(plain) }.isSuccess
    }

    fun requestIgnoreBatteryOptimizations(context: Context): Boolean {
        val pm = context.getSystemService(Context.POWER_SERVICE) as? PowerManager
        if (pm?.isIgnoringBatteryOptimizations(context.packageName) == true) {
            return true
        }
        val intent = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS).apply {
            data = Uri.parse("package:${context.packageName}")
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        if (runCatching { context.startActivity(intent) }.isSuccess) {
            return true
        }
        val fallback = Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        return runCatching { context.startActivity(fallback) }.isSuccess
    }

    fun openOemAutoStartSettings(context: Context): Boolean {
        val manufacturer = Build.MANUFACTURER.lowercase()
        val candidates = when {
            manufacturer.contains("xiaomi") || manufacturer.contains("redmi") -> listOf(
                ComponentName("com.miui.securitycenter", "com.miui.permcenter.autostart.AutoStartManagementActivity")
            )
            manufacturer.contains("huawei") || manufacturer.contains("honor") -> listOf(
                ComponentName("com.huawei.systemmanager", "com.huawei.systemmanager.startupmgr.ui.StartupNormalAppListActivity"),
                ComponentName("com.huawei.systemmanager", "com.huawei.systemmanager.appcontrol.activity.StartupAppControlActivity")
            )
            manufacturer.contains("oppo") || manufacturer.contains("realme") || manufacturer.contains("oneplus") -> listOf(
                ComponentName("com.coloros.safecenter", "com.coloros.safecenter.permission.startup.StartupAppListActivity"),
                ComponentName("com.oplus.safecenter", "com.oplus.safecenter.permission.startup.StartupAppListActivity")
            )
            manufacturer.contains("vivo") || manufacturer.contains("iqoo") -> listOf(
                ComponentName("com.vivo.permissionmanager", "com.vivo.permissionmanager.activity.BgStartUpManagerActivity")
            )
            else -> emptyList()
        }

        for (comp in candidates) {
            val intent = Intent().apply {
                component = comp
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            if (runCatching { context.startActivity(intent) }.isSuccess) {
                return true
            }
        }
        return openAppDetailsForRestrictedSettings(context)
    }
}
