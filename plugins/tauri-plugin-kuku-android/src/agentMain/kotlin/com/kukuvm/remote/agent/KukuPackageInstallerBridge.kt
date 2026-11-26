package com.kukuvm.remote.agent

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.os.Build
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
            confirmIntent?.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            if (confirmIntent != null) {
                context.startActivity(confirmIntent)
            }
        }

        KukuPackageInstallerBridge.recordStatus(
            InstallSessionStatus(
                sessionId = sessionId,
                statusCode = status,
                message = message,
            ),
        )
    }
}

/**
 * Streams `.apk` and `.apks` split APK archives directly into [PackageInstaller.Session].
 */
object KukuPackageInstallerBridge {

    private val statuses = ConcurrentHashMap<Int, InstallSessionStatus>()

    fun recordStatus(status: InstallSessionStatus) {
        statuses[status.sessionId] = status
    }

    fun getStatus(sessionId: Int): InstallSessionStatus? = statuses[sessionId]

    fun installFiles(
        context: Context,
        files: List<File>,
        callback: (Boolean, String) -> Unit,
    ) {
        runCatching {
            require(files.isNotEmpty()) { "no APK files provided" }
            if (files.size == 1) {
                val sid = installStagedPackage(context, files.first())
                callback(true, "PackageInstaller session $sid committed")
                return
            }

            val installer = context.packageManager.packageInstaller
            val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
            }
            val sessionId = installer.createSession(params)
            val session = installer.openSession(sessionId)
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
                    putExtra(PackageInstaller.EXTRA_SESSION_ID, sessionId)
                }
                val flags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE
                } else {
                    PendingIntent.FLAG_UPDATE_CURRENT
                }
                val pending = PendingIntent.getBroadcast(context, sessionId, statusIntent, flags)
                session.commit(pending.intentSender)
                callback(true, "Split PackageInstaller session $sessionId committed (${files.size} files)")
            } catch (t: Throwable) {
                session.abandon()
                throw t
            } finally {
                session.close()
            }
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
