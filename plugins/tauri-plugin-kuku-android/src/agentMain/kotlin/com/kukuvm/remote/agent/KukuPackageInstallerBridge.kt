package com.kukuvm.remote.agent

import android.app.ActivityOptions
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.zip.ZipInputStream

/**
 * Latest status for an Android PackageInstaller session streamed over KRP.
 */
data class InstallSessionStatus(
    val sessionId: Int,
    val statusCode: Int,
    val message: String?,
)

private fun balAllowedBundle(): Bundle? {
    return when {
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.BAKLAVA -> {
            ActivityOptions.makeBasic()
                .setPendingIntentBackgroundActivityStartMode(
                    ActivityOptions.MODE_BACKGROUND_ACTIVITY_START_ALLOW_ALWAYS,
                )
                .toBundle()
        }
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE -> {
            @Suppress("DEPRECATION")
            val legacyMode = ActivityOptions.MODE_BACKGROUND_ACTIVITY_START_ALLOWED
            ActivityOptions.makeBasic()
                .setPendingIntentBackgroundActivityStartMode(legacyMode)
                .toBundle()
        }
        else -> null
    }
}

/**
 * Receives `PackageInstaller.Session.commit` status callbacks declared in `agent` / `full` manifests.
 */
class PackageInstallStatusReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
        val sessionId = intent.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, -1)
        val message = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)

        if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            val confirmIntent: Intent? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
            } else {
                @Suppress("DEPRECATION")
                intent.getParcelableExtra(Intent.EXTRA_INTENT)
            }
            if (confirmIntent != null) {
                // Prefer launching directly from the live foreground Activity when visible so
                // Android 14–16 BAL rules on HyperOS / ColorOS / OriginOS / OneUI never block confirmation!
                val liveAct = KukuAgentPlugin.activeActivity()
                var launchedFromFg = false
                if (liveAct != null && !liveAct.isFinishing && !liveAct.isDestroyed) {
                    liveAct.runOnUiThread {
                        runCatching {
                            val fgIntent = Intent(confirmIntent).apply {
                                flags = flags and Intent.FLAG_ACTIVITY_NEW_TASK.inv()
                            }
                            liveAct.startActivity(fgIntent)
                        }.onFailure {
                            runCatching {
                                confirmIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                                liveAct.startActivity(confirmIntent)
                            }
                        }
                    }
                    launchedFromFg = true
                }
                if (!launchedFromFg) {
                    confirmIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    runCatching { context.startActivity(confirmIntent) }
                }
                postInstallConfirmationNotification(context, sessionId, confirmIntent)
            }
            return
        }

        KukuPackageInstallerBridge.recordStatus(
            InstallSessionStatus(
                sessionId = sessionId,
                statusCode = status,
                message = message,
            ),
        )
    }

    private fun postInstallConfirmationNotification(
        context: Context,
        sessionId: Int,
        confirmIntent: Intent,
    ) {
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
        val channelId = "kuku_remote_pkg_install"
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val ch = NotificationChannel(
                channelId,
                "App Install Confirmations",
                NotificationManager.IMPORTANCE_HIGH,
            )
            nm.createNotificationChannel(ch)
        }
        val navIntent = Intent(confirmIntent).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val piFlags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        val opts = balAllowedBundle()
        val pendingConfirm = if (opts != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.JELLY_BEAN) {
            PendingIntent.getActivity(context, 4800 + sessionId, navIntent, piFlags, opts)
        } else {
            PendingIntent.getActivity(context, 4800 + sessionId, navIntent, piFlags)
        }
        val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(context, channelId)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(context)
        }
        val notice = builder
            .setContentTitle("Confirm Package Install")
            .setContentText("Tap to approve installing the streamed APK/APKS package.")
            .setSmallIcon(android.R.drawable.stat_sys_download_done)
            .setAutoCancel(true)
            .setContentIntent(pendingConfirm)
            .build()
        nm.notify(4800 + sessionId, notice)
    }
}

/**
 * Streams `.apk` and `.apks` split APK archives directly into [PackageInstaller.Session].
 */
object KukuPackageInstallerBridge {

    private val statuses = ConcurrentHashMap<Int, InstallSessionStatus>()
    private val pendingCallbacks = ConcurrentHashMap<Int, (Boolean, String) -> Unit>()
    private val timeoutHandler = Handler(Looper.getMainLooper())

    fun recordStatus(status: InstallSessionStatus) {
        statuses[status.sessionId] = status
        if (status.statusCode != PackageInstaller.STATUS_PENDING_USER_ACTION) {
            val cb = pendingCallbacks.remove(status.sessionId)
            if (cb != null) {
                if (status.statusCode == PackageInstaller.STATUS_SUCCESS) {
                    cb(true, status.message?.ifBlank { null } ?: "PackageInstaller session ${status.sessionId} succeeded")
                } else {
                    val reason = status.message?.ifBlank { null } ?: "PackageInstaller failed (status=${status.statusCode})"
                    cb(false, reason)
                }
            }
        }
    }

    fun getStatus(sessionId: Int): InstallSessionStatus? = statuses[sessionId]

    fun installFiles(
        context: Context,
        files: List<File>,
        callback: (Boolean, String) -> Unit,
    ) {
        runCatching {
            require(files.isNotEmpty()) { "no APK files provided" }
            val sessionId = if (files.size == 1) {
                installStagedPackage(context, files.first())
            } else {
                val installer = context.packageManager.packageInstaller
                val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
                }
                val sid = installer.createSession(params)
                val session = installer.openSession(sid)
                try {
                    files.forEachIndexed { idx, apkFile ->
                        require(apkFile.exists()) { "Missing APK part: ${apkFile.absolutePath}" }
                        val splitName = apkFile.name.ifBlank { "split_$idx.apk" }
                        session.openWrite(splitName, 0L, apkFile.length()).use { out ->
                            apkFile.inputStream().use { input ->
                                input.copyTo(out, bufferSize = 64 * 1024)
                            }
                            session.fsync(out)
                        }
                    }
                    val statusIntent = Intent(context, PackageInstallStatusReceiver::class.java).apply {
                        putExtra(PackageInstaller.EXTRA_SESSION_ID, sid)
                    }
                    val flags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE
                    } else {
                        PendingIntent.FLAG_UPDATE_CURRENT
                    }
                    val pending = PendingIntent.getBroadcast(context, sid, statusIntent, flags)
                    session.commit(pending.intentSender)
                    sid
                } catch (t: Throwable) {
                    session.abandon()
                    throw t
                } finally {
                    session.close()
                }
            }

            pendingCallbacks[sessionId] = callback
            timeoutHandler.postDelayed({
                val timedOutCb = pendingCallbacks.remove(sessionId) ?: return@postDelayed
                val latest = statuses[sessionId]
                if (latest?.statusCode == PackageInstaller.STATUS_SUCCESS) {
                    timedOutCb(true, latest.message ?: "PackageInstaller session $sessionId succeeded")
                } else {
                    timedOutCb(false, latest?.message ?: "Timed out waiting for PackageInstaller confirmation (session $sessionId)")
                }
            }, 90_000L)
        }.onFailure { err ->
            callback(false, err.message ?: err.toString())
        }
    }

    fun installStagedPackage(context: Context, stagedFile: File): Int {
        require(stagedFile.exists()) { "Staged package does not exist: ${stagedFile.absolutePath}" }
        val installer = context.packageManager.packageInstaller
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
        }

        val sessionId = installer.createSession(params)
        val session = installer.openSession(sessionId)
        try {
            if (stagedFile.extension.equals("apks", ignoreCase = true)) {
                streamSplitApks(session, stagedFile)
            } else {
                streamSingleApk(session, stagedFile)
            }

            val statusIntent = Intent(context, PackageInstallStatusReceiver::class.java).apply {
                putExtra(PackageInstaller.EXTRA_SESSION_ID, sessionId)
            }
            val flags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE
            } else {
                PendingIntent.FLAG_UPDATE_CURRENT
            }
            val pending = PendingIntent.getBroadcast(context, sessionId, statusIntent, flags)
            session.commit(pending.intentSender)
            return sessionId
        } catch (t: Throwable) {
            session.abandon()
            throw t
        } finally {
            session.close()
        }
    }

    private fun streamSingleApk(session: PackageInstaller.Session, apkFile: File) {
        val length = apkFile.length()
        session.openWrite("base.apk", 0L, length).use { out ->
            apkFile.inputStream().use { input ->
                input.copyTo(out, bufferSize = 64 * 1024)
            }
            session.fsync(out)
        }
    }

    private fun streamSplitApks(session: PackageInstaller.Session, apksArchive: File) {
        ZipInputStream(apksArchive.inputStream().buffered()).use { zip ->
            var entry = zip.nextEntry
            var index = 0
            while (entry != null) {
                if (!entry.isDirectory && entry.name.endsWith(".apk", ignoreCase = true)) {
                    val splitName = File(entry.name).name.ifBlank { "split_$index.apk" }
                    val sizeBytes = if (entry.size > 0L) entry.size else -1L
                    session.openWrite(splitName, 0L, sizeBytes).use { out ->
                        zip.copyTo(out, bufferSize = 64 * 1024)
                        session.fsync(out)
                    }
                    index++
                }
                zip.closeEntry()
                entry = zip.nextEntry
            }
            require(index > 0) { "No split .apk entries found in ${apksArchive.name}" }
        }
    }
}
