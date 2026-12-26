package com.marcy.audio

import android.Manifest
import android.app.Activity
import android.content.ContentUris
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.MediaMetadataRetriever
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.DocumentsContract
import android.provider.MediaStore
import android.provider.Settings
import android.webkit.WebView
import androidx.activity.result.ActivityResult
import androidx.core.content.ContextCompat
import androidx.documentfile.provider.DocumentFile
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.util.Locale
import java.util.concurrent.Executors

/**
 * `@InvokeArg` payload for `listFolderAudio` / `listFolderEntries`.
 * Matches `FolderListRequest` in `src/models.rs` (`treeUri`).
 */
@InvokeArg
internal class FolderListArgs {
    lateinit var treeUri: String
}

/**
 * `@InvokeArg` payload for `openFileFd`.
 * Matches `OpenFdRequest` in `src/models.rs` (`uri`, must use `content://` scheme).
 */
@InvokeArg
internal class OpenFdArgs {
    lateinit var uri: String
}

/** `@InvokeArg` payload for `releaseFolder` (`uri` of a persisted SAF tree grant). */
@InvokeArg
internal class ReleaseFolderArgs {
    lateinit var uri: String
}

/**
 * `@InvokeArg` payload for `loadAndPlay` and nested track inside `StageNextArgs`.
 * Matches `LoadTrackRequest` in `src/models.rs`; durations and offsets are in milliseconds.
 */
@InvokeArg
internal class LoadTrackArgs {
    lateinit var uri: String
    var title: String = ""
    var artist: String = ""
    var album: String = ""
    var durationMs: Long = 0
    var mediaType: String = "music"
    var startPosMs: Long = 0
}

/** `@InvokeArg` payload for `stageNext`; matches `StageNextRequest` in `src/models.rs`. */
@InvokeArg
internal class StageNextArgs {
    var track: LoadTrackArgs? = null
}

/** `@InvokeArg` payload for `seek` (`positionMs` in milliseconds); matches `SeekRequest`. */
@InvokeArg
internal class SeekArgs {
    var positionMs: Long = 0
}

/** `@InvokeArg` payload for `setVolume` (linear `[0.0, 1.0]`); matches `VolumeRequest`. */
@InvokeArg
internal class VolumeArgs {
    var volume: Float = 1.0f
}

/** `@InvokeArg` payload for `setSpeed` (multiplier `[0.5, 3.0]`); matches `SpeedRequest`. */
@InvokeArg
internal class SpeedArgs {
    var speed: Float = 1.0f
}

/** `@InvokeArg` payload for `setCrossfadeMs` (`durationMs` in ms); matches `CrossfadeRequest`. */
@InvokeArg
internal class CrossfadeArgs {
    var durationMs: Int = 0
}

/** `@InvokeArg` payload for `setEq` (gains in dB); matches `EqRequest` in `src/models.rs`. */
@InvokeArg
internal class EqArgs {
    var enabled: Boolean = false
    var preampDb: Float = 0.0f
    var bandsDb: FloatArray = floatArrayOf()
}

/**
 * Tauri Android plugin (`com.marcy.audio.MarcyAudioPlugin`) registered from
 * `crates/tauri-plugin-marcy-audio/src/mobile.rs`.
 *
 * Responsibilities:
 * - Runtime storage/notification permission checks and requests (`READ_MEDIA_AUDIO` /
 *   `POST_NOTIFICATIONS` on API 33+, `READ_EXTERNAL_STORAGE` on API <= 32).
 * - Battery-optimization status check and settings launch.
 * - SAF `ACTION_OPEN_DOCUMENT_TREE` folder grants, persistence release, fast/fallback
 *   traversal, and `content://` detached FD opening for Rust tag/artwork readers.
 * - MediaStore audio scanning with `COALESCE` guards against nullable system flags.
 * - Playback control forwarding to [MarcyAudioBridge] and `"audioEvent"` forwarding.
 *
 * Threading & invariants:
 * - [scanExecutor] and [fdExecutor] are dedicated single-thread executors so blocking SAF,
 *   MediaStore, and `ContentResolver` calls never stall the UI/WebView thread.
 * - `@Command` names and `@InvokeArg` field names must stay in exact camelCase sync with
 *   `mobile.rs` and `models.rs` (and remain kept in `proguard-rules.pro`).
 */
@TauriPlugin
class MarcyAudioPlugin(private val activity: Activity) : Plugin(activity) {
    private val scanExecutor = Executors.newSingleThreadExecutor()
    private val fdExecutor = Executors.newSingleThreadExecutor()

    private val audioExtensions = setOf("mp3", "flac", "ogg", "opus", "wav", "m4a", "m4b", "mp4", "aac")

    private fun isAudiobookFile(fileName: String, ext: String): Boolean {
        return ext == "m4b" || fileName.lowercase(Locale.ROOT).endsWith(".m4b.mp4")
    }

    /** Wires [MarcyAudioBridge] native events into Tauri's `"audioEvent"` listener channel. */
    override fun load(webView: WebView) {
        super.load(webView)
        MarcyAudioBridge.setEventSink { payload ->
            trigger("audioEvent", payload)
        }
    }

    /** Returns current audio/notification grants and persisted SAF folder URIs. */
    @Command
    fun checkStoragePermissions(invoke: Invoke) {
        invoke.resolve(buildPermissionStatus())
    }

    /** Returns `{ ignoring: Boolean }` indicating whether Doze battery optimization is disabled. */
    @Command
    fun checkBatteryOptimization(invoke: Invoke) {
        val ignoring = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            val pm = activity.getSystemService(Context.POWER_SERVICE) as? PowerManager
            pm?.isIgnoringBatteryOptimizations(activity.packageName) ?: true
        } else {
            true
        }
        invoke.resolve(JSObject().apply {
            put("ignoring", ignoring)
        })
    }

    /** Opens the system battery-optimization list, falling back to app details settings. */
    @Command
    fun openBatteryOptimizationSettings(invoke: Invoke) {
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                val listIntent = Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)
                try {
                    activity.startActivity(listIntent)
                } catch (_: Exception) {
                    val detailsIntent = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).apply {
                        data = Uri.parse("package:${activity.packageName}")
                    }
                    activity.startActivity(detailsIntent)
                }
            }
            invoke.resolve(JSObject().apply { put("opened", true) })
        } catch (e: Exception) {
            invoke.reject("Failed to open battery optimization settings: ${e.message}")
        }
    }

    /** Requests missing audio (and notification on API 33+) runtime permissions. */
    @Command
    fun requestStoragePermissions(invoke: Invoke) {
        val toRequest = mutableListOf<String>()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (!hasPermission(Manifest.permission.READ_MEDIA_AUDIO)) {
                toRequest.add(Manifest.permission.READ_MEDIA_AUDIO)
            }
            if (!hasPermission(Manifest.permission.POST_NOTIFICATIONS)) {
                toRequest.add(Manifest.permission.POST_NOTIFICATIONS)
            }
        } else {
            if (!hasPermission(Manifest.permission.READ_EXTERNAL_STORAGE)) {
                toRequest.add(Manifest.permission.READ_EXTERNAL_STORAGE)
            }
        }

        if (toRequest.isEmpty()) {
            invoke.resolve(buildPermissionStatus())
            return
        }

        val handleRef = handle
        if (handleRef == null) {
            invoke.reject("Plugin handle not initialized")
            return
        }
        handleRef.requestPermissions(invoke, toRequest.toTypedArray(), "onPermissionsResult")
    }

    /** Permission request callback returning updated permission status + persisted folders. */
    @PermissionCallback
    fun onPermissionsResult(invoke: Invoke) {
        invoke.resolve(buildPermissionStatus())
    }

    /** Launches the SAF document-tree picker requesting persistable read permission. */
    @Command
    fun pickFolder(invoke: Invoke) {
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).apply {
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            addFlags(Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION)
        }
        startActivityForResult(invoke, intent, "onFolderPicked")
    }

    /** Persists the granted SAF tree URI read permission and resolves `{ uri, name }`. */
    @ActivityCallback
    fun onFolderPicked(invoke: Invoke, result: ActivityResult) {
        if (result.resultCode != Activity.RESULT_OK) {
            invoke.resolve()
            return
        }
        val uri = result.data?.data
        if (uri == null) {
            invoke.resolve()
            return
        }
        try {
            val flags = Intent.FLAG_GRANT_READ_URI_PERMISSION
            activity.contentResolver.takePersistableUriPermission(uri, flags)
        } catch (e: Exception) {
            invoke.reject("Failed to persist folder permission: ${e.message}")
            return
        }
        val doc = DocumentFile.fromTreeUri(activity, uri)
        val obj = JSObject().apply {
            put("uri", uri.toString())
            put("name", doc?.name ?: uri.lastPathSegment ?: "Selected Folder")
        }
        invoke.resolve(obj)
    }

    /**
     * Releases a previously persisted SAF read grant for `ReleaseFolderArgs.uri`.
     * Note: exposed at the Kotlin `@Command` layer; not currently wrapped in `mobile.rs`.
     */
    @Command
    fun releaseFolder(invoke: Invoke) {
        val args = invoke.parseArgs(ReleaseFolderArgs::class.java)
        try {
            val uri = Uri.parse(args.uri)
            val flags = Intent.FLAG_GRANT_READ_URI_PERMISSION
            activity.contentResolver.releasePersistableUriPermission(uri, flags)
            invoke.resolve(JSObject().apply { put("released", true) })
        } catch (e: Exception) {
            invoke.reject("Failed to release folder permission: ${e.message}")
        }
    }

    /**
     * Recursively scans a SAF tree via `DocumentFile` and extracts metadata with
     * `MediaMetadataRetriever` on [scanExecutor]. Slower than [listFolderEntries].
     */
    @Command
    fun listFolderAudio(invoke: Invoke) {
        val args = invoke.parseArgs(FolderListArgs::class.java)
        scanExecutor.execute {
            try {
                val treeUri = Uri.parse(args.treeUri)
                val root = DocumentFile.fromTreeUri(activity, treeUri)
                if (root == null || !root.exists()) {
                    invoke.reject("Folder URI is inaccessible or revoked")
                    return@execute
                }
                val items = JSArray()
                collectDocumentFiles(root, items, depth = 0)
                val res = JSObject().apply {
                    put("files", items)
                }
                invoke.resolve(res)
            } catch (e: Exception) {
                invoke.reject("Failed to list folder: ${e.message}")
            }
        }
    }

    /**
     * Lists raw audio entries (plus sibling `.lrc` URIs) under a SAF tree on [scanExecutor].
     * Uses batched `DocumentsContract` cursor queries when `getTreeDocumentId` succeeds,
     * falling back to `DocumentFile.listFiles()`.
     */
    @Command
    fun listFolderEntries(invoke: Invoke) {
        val args = invoke.parseArgs(FolderListArgs::class.java)
        scanExecutor.execute {
            try {
                val treeUri = Uri.parse(args.treeUri)
                val items = JSArray()
                val treeDocId = try {
                    DocumentsContract.getTreeDocumentId(treeUri)
                } catch (_: Exception) {
                    null
                }
                val rootDoc = try {
                    DocumentFile.fromTreeUri(activity, treeUri)
                } catch (_: Exception) {
                    null
                }
                val rootDirName = rootDoc?.name?.takeIf { it.isNotBlank() }
                if (treeDocId != null) {
                    collectRawEntriesFast(treeUri, treeDocId, rootDirName, items, depth = 0)
                } else {
                    if (rootDoc == null || !rootDoc.exists()) {
                        invoke.reject("Folder URI is inaccessible or revoked")
                        return@execute
                    }
                    collectRawEntries(rootDoc, rootDirName, items, depth = 0)
                }
                val res = JSObject().apply {
                    put("files", items)
                }
                invoke.resolve(res)
            } catch (e: Exception) {
                invoke.reject("Failed to list folder entries: ${e.message}")
            }
        }
    }

    /**
     * Opens a read-only detached POSIX file descriptor for a SAF `content://` URI.
     *
     * Security & ownership invariants:
     * - Rejects non-`content://` schemes to prevent arbitrary `file://` path probing.
     * - Transfers FD ownership via `detachFd()` to the Rust caller; if anything throws
     *   before `invoke.resolve(res)` returns, adopts and closes the FD to prevent leaks.
     */
    @Command
    fun openFileFd(invoke: Invoke) {
        val args = invoke.parseArgs(OpenFdArgs::class.java)
        fdExecutor.execute {
            var detachedFd: Int? = null
            try {
                val parsedUri = Uri.parse(args.uri)
                if (parsedUri.scheme != "content") {
                    invoke.reject("Only content:// URIs are supported by openFileFd")
                    return@execute
                }
                val pfd = activity.contentResolver.openFileDescriptor(parsedUri, "r")
                if (pfd == null) {
                    invoke.reject("Null ParcelFileDescriptor for ${args.uri}")
                    return@execute
                }
                val fd = pfd.detachFd()
                detachedFd = fd
                val res = JSObject().apply {
                    put("fd", fd)
                }
                invoke.resolve(res)
                detachedFd = null
            } catch (e: Exception) {
                // Reclaim FD if resolve failed before ownership transferred to Rust.
                detachedFd?.let { fd ->
                    try {
                        android.os.ParcelFileDescriptor.adoptFd(fd).close()
                    } catch (_: Exception) {
                    }
                }
                invoke.reject("Failed to open fd: ${e.message}")
            }
        }
    }

    /**
     * Queries `MediaStore.Audio.Media.EXTERNAL_CONTENT_URI` on [scanExecutor].
     *
     * Uses `COALESCE(..., 0) = 0` on `IS_RINGTONE`, `IS_ALARM`, and `IS_NOTIFICATION` so
     * rows where OEM providers store `NULL` instead of `0` are not dropped by SQL three-valued
     * logic. Converts `DATE_MODIFIED` (seconds) to milliseconds (`* 1000L`).
     */
    @Command
    fun scanMediaStoreAudio(invoke: Invoke) {
        val readPerm = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            Manifest.permission.READ_MEDIA_AUDIO
        } else {
            Manifest.permission.READ_EXTERNAL_STORAGE
        }
        if (!hasPermission(readPerm)) {
            invoke.reject("Audio storage permission ($readPerm) not granted")
            return
        }
        scanExecutor.execute {
            try {
                val items = JSArray()
                val projection = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    arrayOf(
                        MediaStore.Audio.Media._ID,
                        MediaStore.Audio.Media.DISPLAY_NAME,
                        MediaStore.Audio.Media.TITLE,
                        MediaStore.Audio.Media.ARTIST,
                        MediaStore.Audio.Media.ALBUM,
                        MediaStore.Audio.Media.DURATION,
                        MediaStore.Audio.Media.SIZE,
                        MediaStore.Audio.Media.DATE_MODIFIED,
                        MediaStore.Audio.Media.IS_AUDIOBOOK,
                        MediaStore.Audio.Media.RELATIVE_PATH
                    )
                } else {
                    arrayOf(
                        MediaStore.Audio.Media._ID,
                        MediaStore.Audio.Media.DISPLAY_NAME,
                        MediaStore.Audio.Media.TITLE,
                        MediaStore.Audio.Media.ARTIST,
                        MediaStore.Audio.Media.ALBUM,
                        MediaStore.Audio.Media.DURATION,
                        MediaStore.Audio.Media.SIZE,
                        MediaStore.Audio.Media.DATE_MODIFIED
                    )
                }
                val selection = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    "(${MediaStore.Audio.Media.IS_MUSIC} != 0 OR ${MediaStore.Audio.Media.IS_AUDIOBOOK} != 0)" +
                        " AND COALESCE(${MediaStore.Audio.Media.IS_RINGTONE}, 0) = 0" +
                        " AND COALESCE(${MediaStore.Audio.Media.IS_ALARM}, 0) = 0" +
                        " AND COALESCE(${MediaStore.Audio.Media.IS_NOTIFICATION}, 0) = 0"
                } else {
                    "${MediaStore.Audio.Media.IS_MUSIC} != 0" +
                        " AND COALESCE(${MediaStore.Audio.Media.IS_RINGTONE}, 0) = 0" +
                        " AND COALESCE(${MediaStore.Audio.Media.IS_ALARM}, 0) = 0" +
                        " AND COALESCE(${MediaStore.Audio.Media.IS_NOTIFICATION}, 0) = 0"
                }
                val sortOrder = "${MediaStore.Audio.Media.TITLE} ASC"
                activity.contentResolver.query(
                    MediaStore.Audio.Media.EXTERNAL_CONTENT_URI,
                    projection,
                    selection,
                    null,
                    sortOrder
                )?.use { cursor ->
                    val idCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media._ID)
                    val nameCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.DISPLAY_NAME)
                    val titleCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.TITLE)
                    val artistCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.ARTIST)
                    val albumCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.ALBUM)
                    val durCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.DURATION)
                    val sizeCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.SIZE)
                    val modCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.DATE_MODIFIED)
                    val isAudiobookCol = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                        cursor.getColumnIndex(MediaStore.Audio.Media.IS_AUDIOBOOK)
                    } else {
                        -1
                    }
                    val relPathCol = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                        cursor.getColumnIndex(MediaStore.Audio.Media.RELATIVE_PATH)
                    } else {
                        -1
                    }

                    while (cursor.moveToNext()) {
                        val id = cursor.getLong(idCol)
                        val fileName = cursor.getString(nameCol) ?: "unknown"
                        val ext = fileName.substringAfterLast('.', "").lowercase(Locale.ROOT)
                        if (ext !in audioExtensions) continue

                        val contentUri = ContentUris.withAppendedId(
                            MediaStore.Audio.Media.EXTERNAL_CONTENT_URI,
                            id
                        )
                        val title = cursor.getString(titleCol)?.takeIf { it.isNotBlank() }
                            ?: fileName.substringBeforeLast('.')
                        val artist = cursor.getString(artistCol)?.takeIf { it.isNotBlank() && it != "<unknown>" }
                            ?: "Unknown Artist"
                        val album = cursor.getString(albumCol)?.takeIf { it.isNotBlank() }
                            ?: "Unknown Album"
                        val durationMs = cursor.getLong(durCol).coerceAtLeast(0L)
                        val sizeBytes = cursor.getLong(sizeCol).coerceAtLeast(0L)
                        val modifiedMs = cursor.getLong(modCol).coerceAtLeast(0L) * 1000L
                        val isAudiobook = isAudiobookCol >= 0 &&
                            !cursor.isNull(isAudiobookCol) &&
                            cursor.getInt(isAudiobookCol) != 0
                        val parentDir = if (relPathCol >= 0 && !cursor.isNull(relPathCol)) {
                            cursor.getString(relPathCol)
                                ?.split('/')
                                ?.lastOrNull { it.isNotBlank() }
                                ?.trim()
                                ?.takeIf { it.isNotEmpty() }
                        } else {
                            null
                        }

                        items.put(JSObject().apply {
                            put("uri", contentUri.toString())
                            put("fileName", fileName)
                            put("title", title)
                            put("artist", artist)
                            put("album", album)
                            put("durationMs", durationMs)
                            put("mediaType", if (isAudiobook || isAudiobookFile(fileName, ext)) "audiobook" else "music")
                            put("sizeBytes", sizeBytes)
                            put("lastModifiedMs", modifiedMs)
                            put("isAudiobook", isAudiobook)
                            if (parentDir != null) {
                                put("parentDir", parentDir)
                            }
                        })
                    }
                }
                val res = JSObject().apply {
                    put("files", items)
                }
                invoke.resolve(res)
            } catch (e: Exception) {
                invoke.reject("MediaStore scan failed: ${e.message}")
            }
        }
    }

    /** Loads and starts playing a track (delegates to [MarcyAudioBridge.loadAndPlay]). */
    @Command
    fun loadAndPlay(invoke: Invoke) {
        val args = invoke.parseArgs(LoadTrackArgs::class.java)
        MarcyAudioBridge.loadAndPlay(
            activity,
            args.uri,
            args.title,
            args.artist,
            args.album,
            args.mediaType,
            args.startPosMs
        )
        invoke.resolve()
    }

    /** Stages (or clears when `track == null`) the next track for crossfade. */
    @Command
    fun stageNext(invoke: Invoke) {
        val args = invoke.parseArgs(StageNextArgs::class.java)
        val t = args.track
        if (t == null) {
            MarcyAudioBridge.stageNext(activity, null)
        } else {
            MarcyAudioBridge.stageNext(
                activity,
                t.uri,
                t.title,
                t.artist,
                t.album,
                t.durationMs,
                t.mediaType
            )
        }
        invoke.resolve()
    }

    /** Resumes active playback via [MarcyAudioBridge.play]. */
    @Command
    fun play(invoke: Invoke) {
        MarcyAudioBridge.play(activity)
        invoke.resolve()
    }

    /** Pauses active playback and abandons focus via [MarcyAudioBridge.pause]. */
    @Command
    fun pause(invoke: Invoke) {
        MarcyAudioBridge.pause(activity)
        invoke.resolve()
    }

    /** Seeks active playback to `SeekArgs.positionMs` (milliseconds). */
    @Command
    fun seek(invoke: Invoke) {
        val args = invoke.parseArgs(SeekArgs::class.java)
        MarcyAudioBridge.seekTo(activity, args.positionMs)
        invoke.resolve()
    }

    /** Sets linear master volume in `[0.0, 1.0]`. */
    @Command
    fun setVolume(invoke: Invoke) {
        val args = invoke.parseArgs(VolumeArgs::class.java)
        MarcyAudioBridge.setVolume(args.volume)
        invoke.resolve()
    }

    /** Sets playback speed multiplier in `[0.5, 3.0]`. */
    @Command
    fun setSpeed(invoke: Invoke) {
        val args = invoke.parseArgs(SpeedArgs::class.java)
        MarcyAudioBridge.setSpeed(args.speed)
        invoke.resolve()
    }

    /** Sets requested crossfade duration in milliseconds (`[0, 12000]`). */
    @Command
    fun setCrossfadeMs(invoke: Invoke) {
        val args = invoke.parseArgs(CrossfadeArgs::class.java)
        MarcyAudioBridge.setCrossfadeMs(args.durationMs)
        invoke.resolve()
    }

    /** Updates the 10-band EQ (`enabled`, `preampDb` and `bandsDb` in dB). */
    @Command
    fun setEq(invoke: Invoke) {
        val args = invoke.parseArgs(EqArgs::class.java)
        MarcyAudioBridge.setEq(args.enabled, args.preampDb, args.bandsDb)
        invoke.resolve()
    }

    private data class RawCandidate(
        val uri: String,
        val fileName: String,
        val stem: String,
        val sizeBytes: Long,
        val lastModifiedMs: Long
    )

    // Fast SAF directory walk using a single DocumentsContract cursor per folder instead of
    // per-child DocumentFile IPC calls; recursion capped at depth > 8. Pairs sibling .lrc files
    // by lowercased stem within the same directory.
    private fun collectRawEntriesFast(
        treeUri: Uri,
        parentDocId: String,
        parentDirName: String?,
        out: JSArray,
        depth: Int
    ) {
        if (depth > 8) return
        val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentDocId)
        val projection = arrayOf(
            DocumentsContract.Document.COLUMN_DOCUMENT_ID,
            DocumentsContract.Document.COLUMN_DISPLAY_NAME,
            DocumentsContract.Document.COLUMN_MIME_TYPE,
            DocumentsContract.Document.COLUMN_SIZE,
            DocumentsContract.Document.COLUMN_LAST_MODIFIED
        )
        val lrcMap = HashMap<String, String>()
        val candidates = ArrayList<RawCandidate>()
        val subDirs = ArrayList<Pair<String, String>>()

        val cursor = activity.contentResolver.query(childrenUri, projection, null, null, null)
        if (cursor == null) {
            if (depth == 0) {
                throw IllegalStateException("Folder URI is inaccessible or revoked")
            }
            return
        }

        cursor.use { c ->
            val idIdx = c.getColumnIndex(DocumentsContract.Document.COLUMN_DOCUMENT_ID)
            val nameIdx = c.getColumnIndex(DocumentsContract.Document.COLUMN_DISPLAY_NAME)
            val mimeIdx = c.getColumnIndex(DocumentsContract.Document.COLUMN_MIME_TYPE)
            val sizeIdx = c.getColumnIndex(DocumentsContract.Document.COLUMN_SIZE)
            val modIdx = c.getColumnIndex(DocumentsContract.Document.COLUMN_LAST_MODIFIED)

            while (c.moveToNext()) {
                val docId = if (idIdx >= 0 && !c.isNull(idIdx)) c.getString(idIdx) else continue
                val fileName = if (nameIdx >= 0 && !c.isNull(nameIdx)) c.getString(nameIdx) else continue
                val mime = if (mimeIdx >= 0 && !c.isNull(mimeIdx)) c.getString(mimeIdx) else ""
                if (mime == DocumentsContract.Document.MIME_TYPE_DIR) {
                    subDirs.add(docId to fileName)
                    continue
                }
                val lower = fileName.lowercase(Locale.ROOT)
                if (lower.endsWith(".lrc")) {
                    val stem = lower.substringBeforeLast('.')
                    val lrcUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, docId).toString()
                    lrcMap[stem] = lrcUri
                    continue
                }
                val ext = lower.substringAfterLast('.', "")
                if (ext !in audioExtensions) continue
                val docUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, docId).toString()
                val sizeBytes = if (sizeIdx >= 0 && !c.isNull(sizeIdx)) c.getLong(sizeIdx).coerceAtLeast(0L) else 0L
                val lastModifiedMs = if (modIdx >= 0 && !c.isNull(modIdx)) c.getLong(modIdx).coerceAtLeast(0L) else 0L
                candidates.add(
                    RawCandidate(
                        uri = docUri,
                        fileName = fileName,
                        stem = lower.substringBeforeLast('.'),
                        sizeBytes = sizeBytes,
                        lastModifiedMs = lastModifiedMs
                    )
                )
            }
        }

        for (item in candidates) {
            val lrcUri = lrcMap[item.stem]
            out.put(JSObject().apply {
                put("uri", item.uri)
                put("fileName", item.fileName)
                put("sizeBytes", item.sizeBytes)
                put("lastModifiedMs", item.lastModifiedMs)
                if (lrcUri != null) {
                    put("lrcUri", lrcUri)
                }
                if (!parentDirName.isNullOrBlank()) {
                    put("parentDir", parentDirName)
                }
            })
        }

        for ((subId, subName) in subDirs) {
            collectRawEntriesFast(
                treeUri,
                subId,
                subName.takeIf { it.isNotBlank() } ?: parentDirName,
                out,
                depth + 1
            )
        }
    }

    // Fallback traversal when getTreeDocumentId fails; depth capped at 8, pairs sibling .lrc files.
    private fun collectRawEntries(dir: DocumentFile, parentDirName: String?, out: JSArray, depth: Int) {
        if (depth > 8) return
        val children = dir.listFiles()
        val lrcMap = HashMap<String, String>()
        for (child in children) {
            if (child.isFile) {
                val name = child.name ?: continue
                if (name.lowercase(Locale.ROOT).endsWith(".lrc")) {
                    val stem = name.substringBeforeLast('.').lowercase(Locale.ROOT)
                    lrcMap[stem] = child.uri.toString()
                }
            }
        }

        for (child in children) {
            if (child.isDirectory) {
                collectRawEntries(
                    child,
                    child.name?.takeIf { it.isNotBlank() } ?: parentDirName,
                    out,
                    depth + 1
                )
            } else if (child.isFile) {
                val fileName = child.name ?: continue
                val ext = fileName.substringAfterLast('.', "").lowercase(Locale.ROOT)
                if (ext !in audioExtensions) continue
                val stem = fileName.substringBeforeLast('.').lowercase(Locale.ROOT)
                val lrcUri = lrcMap[stem]
                out.put(JSObject().apply {
                    put("uri", child.uri.toString())
                    put("fileName", fileName)
                    put("sizeBytes", child.length().coerceAtLeast(0L))
                    put("lastModifiedMs", child.lastModified().coerceAtLeast(0L))
                    if (lrcUri != null) {
                        put("lrcUri", lrcUri)
                    }
                    if (!parentDirName.isNullOrBlank()) {
                        put("parentDir", parentDirName)
                    }
                })
            }
        }
    }

    // Full SAF walk extracting lightweight tags via MediaMetadataRetriever per file (depth <= 8).
    private fun collectDocumentFiles(dir: DocumentFile, out: JSArray, depth: Int) {
        if (depth > 8) return
        for (child in dir.listFiles()) {
            if (child.isDirectory) {
                collectDocumentFiles(child, out, depth + 1)
            } else if (child.isFile) {
                val fileName = child.name ?: continue
                val ext = fileName.substringAfterLast('.', "").lowercase(Locale.ROOT)
                if (ext !in audioExtensions) continue

                val meta = extractLightweightMeta(child.uri, fileName)
                out.put(JSObject().apply {
                    put("uri", child.uri.toString())
                    put("fileName", fileName)
                    put("title", meta.title)
                    put("artist", meta.artist)
                    put("album", meta.album)
                    put("durationMs", meta.durationMs)
                    put("mediaType", if (isAudiobookFile(fileName, ext)) "audiobook" else "music")
                    put("sizeBytes", child.length().coerceAtLeast(0L))
                })
            }
        }
    }

    private data class LightMeta(
        val title: String,
        val artist: String,
        val album: String,
        val durationMs: Long
    )

    // Always releases MediaMetadataRetriever in finally to avoid leaking native media handles.
    private fun extractLightweightMeta(uri: Uri, fileName: String): LightMeta {
        val fallbackTitle = fileName.substringBeforeLast('.')
        val retriever = MediaMetadataRetriever()
        return try {
            retriever.setDataSource(activity, uri)
            val title = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_TITLE)
                ?.takeIf { it.isNotBlank() } ?: fallbackTitle
            val artist = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_ARTIST)
                ?.takeIf { it.isNotBlank() } ?: "Unknown Artist"
            val album = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_ALBUM)
                ?.takeIf { it.isNotBlank() } ?: "Unknown Album"
            val dur = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_DURATION)
                ?.toLongOrNull()?.coerceAtLeast(0L) ?: 0L
            LightMeta(title, artist, album, dur)
        } catch (_: Exception) {
            LightMeta(fallbackTitle, "Unknown Artist", "Unknown Album", 0L)
        } finally {
            try {
                retriever.release()
            } catch (_: Exception) {
            }
        }
    }

    private fun hasPermission(permission: String): Boolean {
        return ContextCompat.checkSelfPermission(activity, permission) == PackageManager.PERMISSION_GRANTED
    }

    private fun buildPermissionStatus(): JSObject {
        val audioGranted = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            hasPermission(Manifest.permission.READ_MEDIA_AUDIO)
        } else {
            hasPermission(Manifest.permission.READ_EXTERNAL_STORAGE)
        }
        val notificationsGranted = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            hasPermission(Manifest.permission.POST_NOTIFICATIONS)
        } else {
            true
        }
        val folders = JSArray()
        for (perm in activity.contentResolver.persistedUriPermissions) {
            if (perm.isReadPermission) {
                val doc = try {
                    DocumentFile.fromTreeUri(activity, perm.uri)
                } catch (_: Exception) {
                    null
                }
                folders.put(JSObject().apply {
                    put("uri", perm.uri.toString())
                    put("name", doc?.name ?: perm.uri.lastPathSegment ?: "Folder")
                })
            }
        }
        return JSObject().apply {
            put("audioGranted", audioGranted)
            put("notificationsGranted", notificationsGranted)
            put("persistedFolders", folders)
        }
    }
}
