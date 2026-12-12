package com.marcy.audio

import android.Manifest
import android.app.Activity
import android.content.ContentUris
import android.content.Intent
import android.content.pm.PackageManager
import android.media.MediaMetadataRetriever
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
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

@InvokeArg
internal class FolderListArgs {
    lateinit var treeUri: String
}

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

@InvokeArg
internal class StageNextArgs {
    var track: LoadTrackArgs? = null
}

@InvokeArg
internal class SeekArgs {
    var positionMs: Long = 0
}

@InvokeArg
internal class VolumeArgs {
    var volume: Float = 1.0f
}

@InvokeArg
internal class SpeedArgs {
    var speed: Float = 1.0f
}

@InvokeArg
internal class CrossfadeArgs {
    var durationMs: Int = 0
}

@InvokeArg
internal class EqArgs {
    var enabled: Boolean = false
    var preampDb: Float = 0.0f
    var bandsDb: List<Float> = emptyList()
}

@TauriPlugin
class MarcyAudioPlugin(private val activity: Activity) : Plugin(activity) {
    private val scanExecutor = Executors.newSingleThreadExecutor()

    private val audioExtensions = setOf("mp3", "flac", "ogg", "wav", "m4a", "m4b")

    override fun load(webView: WebView) {
        super.load(webView)
        MarcyAudioBridge.setEventSink { payload ->
            trigger("audioEvent", payload)
        }
    }

    @Command
    fun checkStoragePermissions(invoke: Invoke) {
        invoke.resolve(buildPermissionStatus())
    }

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

    @PermissionCallback
    fun onPermissionsResult(invoke: Invoke) {
        invoke.resolve(buildPermissionStatus())
    }

    @Command
    fun pickFolder(invoke: Invoke) {
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).apply {
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            addFlags(Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION)
        }
        startActivityForResult(invoke, intent, "onFolderPicked")
    }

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
        } catch (_: Exception) {
        }
        val doc = DocumentFile.fromTreeUri(activity, uri)
        val obj = JSObject().apply {
            put("uri", uri.toString())
            put("name", doc?.name ?: uri.lastPathSegment ?: "Selected Folder")
        }
        invoke.resolve(obj)
    }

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

    @Command
    fun scanMediaStoreAudio(invoke: Invoke) {
        scanExecutor.execute {
            try {
                val items = JSArray()
                val projection = arrayOf(
                    MediaStore.Audio.Media._ID,
                    MediaStore.Audio.Media.DISPLAY_NAME,
                    MediaStore.Audio.Media.TITLE,
                    MediaStore.Audio.Media.ARTIST,
                    MediaStore.Audio.Media.ALBUM,
                    MediaStore.Audio.Media.DURATION,
                    MediaStore.Audio.Media.SIZE
                )
                val sortOrder = "${MediaStore.Audio.Media.TITLE} ASC"
                activity.contentResolver.query(
                    MediaStore.Audio.Media.EXTERNAL_CONTENT_URI,
                    projection,
                    null,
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

                        items.put(JSObject().apply {
                            put("uri", contentUri.toString())
                            put("fileName", fileName)
                            put("title", title)
                            put("artist", artist)
                            put("album", album)
                            put("durationMs", durationMs)
                            put("mediaType", if (ext == "m4b") "audiobook" else "music")
                            put("sizeBytes", sizeBytes)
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

    @Command
    fun loadAndPlay(invoke: Invoke) {
        val args = invoke.parseArgs(LoadTrackArgs::class.java)
        MarcyAudioBridge.loadAndPlay(
            activity,
            args.uri,
            args.title,
            args.artist,
            args.album,
            args.startPosMs
        )
        invoke.resolve()
    }

    @Command
    fun stageNext(invoke: Invoke) {
        val args = invoke.parseArgs(StageNextArgs::class.java)
        MarcyAudioBridge.stageNext(args.track?.uri)
        invoke.resolve()
    }

    @Command
    fun play(invoke: Invoke) {
        MarcyAudioBridge.play(activity)
        invoke.resolve()
    }

    @Command
    fun pause(invoke: Invoke) {
        MarcyAudioBridge.pause(activity)
        invoke.resolve()
    }

    @Command
    fun seek(invoke: Invoke) {
        val args = invoke.parseArgs(SeekArgs::class.java)
        MarcyAudioBridge.seekTo(activity, args.positionMs)
        invoke.resolve()
    }

    @Command
    fun setVolume(invoke: Invoke) {
        val args = invoke.parseArgs(VolumeArgs::class.java)
        MarcyAudioBridge.setVolume(activity, args.volume)
        invoke.resolve()
    }

    @Command
    fun setSpeed(invoke: Invoke) {
        val args = invoke.parseArgs(SpeedArgs::class.java)
        MarcyAudioBridge.setSpeed(activity, args.speed)
        invoke.resolve()
    }

    @Command
    fun setCrossfadeMs(invoke: Invoke) {
        val args = invoke.parseArgs(CrossfadeArgs::class.java)
        MarcyAudioBridge.setCrossfadeMs(args.durationMs)
        invoke.resolve()
    }

    @Command
    fun setEq(invoke: Invoke) {
        val _args = invoke.parseArgs(EqArgs::class.java)
        // EQ AudioProcessor pipeline implemented in Phase 4
        invoke.resolve()
    }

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
                    put("mediaType", if (ext == "m4b") "audiobook" else "music")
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
