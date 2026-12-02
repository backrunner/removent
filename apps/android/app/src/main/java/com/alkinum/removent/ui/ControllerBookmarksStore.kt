package com.alkinum.removent.ui

import android.app.Application
import androidx.compose.runtime.snapshots.SnapshotStateList
import com.alkinum.removent.R
import com.alkinum.removent.bridge.NativeBridge
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

/** Handles saved bookmarks, Android Keystore credentials, draft connections, and Wake-on-LAN commands. */
internal class ControllerBookmarksStore(
    private val app: Application,
    private val dataDir: String,
    private val bookmarks: SnapshotStateList<Bookmark>,
    private val onLocalFingerprint: (String) -> Unit,
    private val onPendingInvitationDraft: (ConnectionDraft?) -> Unit,
    private val audioEnabled: () -> Boolean,
    private val clipboardEnabled: () -> Boolean,
    private val callEngine: (JSONObject, Boolean) -> JSONObject?,
    private val callEngineOrThrow: (JSONObject) -> JSONObject,
    private val beginSession: (JSONObject, String) -> Unit,
) {
    fun reloadBookmarks() {
        val value = callEngine(JSONObject().put("op", "list"), true)?.optJSONObject("value") ?: return
        onLocalFingerprint(value.optString("fingerprint"))
        val conns = value.optJSONArray("connections") ?: return
        bookmarks.clear()
        for (i in 0 until conns.length()) {
            val c = conns.getJSONObject(i)
            bookmarks.add(
                Bookmark(
                    id = c.optString("id"),
                    name = c.optString("name"),
                    protocol = ConnectionProtocol.fromWire(c.optString("protocol")),
                    host = c.optString("host"),
                    port = c.optInt("port", 48688),
                    username = c.optString("username"),
                    domain = c.optString("domain"),
                    videoQuality = VideoQuality.fromWire(c.optString("video_quality", "standard")),
                    acceptInvalidCert = c.optBoolean("accept_invalid_certificate", false),
                    relay = RelayConfig.fromJson(c.optJSONObject("relay")),
                    wakeOnLan = WakeOnLanConfig.fromJson(c.optJSONObject("wake_on_lan")),
                    passwordHint = c.optBoolean("password_hint", false),
                    credentialsReviewRequired = c.optBoolean("credentials_review_required", false),
                )
            )
        }
    }

    suspend fun loadNativeCredentials(draft: ConnectionDraft): Result<List<NativeCredentialItem>> =
        withContext(Dispatchers.IO) {
            runCatching {
                val cmd = JSONObject()
                    .put("op", "load")
                    .put("request", draft.toRequestJson(audio = false, clipboard = false))
                val raw = NativeBridge.nativeNativeCredentials(dataDir, cmd.toString())
                    ?: throw IllegalStateException(app.getString(R.string.err_keystore_unavailable))
                val res = JSONObject(raw)
                if (!res.optBoolean("ok")) {
                    throw IllegalStateException(res.optString("error", app.getString(R.string.err_keystore_load)))
                }
                val arr = res.optJSONArray("value") ?: JSONArray()
                buildList {
                    for (i in 0 until arr.length()) {
                        val item = arr.getJSONObject(i)
                        val hostArr = item.optJSONArray("host") ?: JSONArray()
                        val hostBytes = List(hostArr.length()) { idx -> hostArr.getInt(idx) }
                        val mode = item.optString("mode")
                        val rawValue = item.optString("value")
                        val (user, pass) = if (mode == "system_account") {
                            val creds = runCatching { JSONObject(rawValue) }.getOrNull()
                            (creds?.optString("username") ?: "") to (creds?.optString("password") ?: "")
                        } else {
                            "" to rawValue
                        }
                        add(
                            NativeCredentialItem(
                                host = hostBytes,
                                mode = mode,
                                username = user,
                                password = pass,
                                remember = item.optBoolean("remember", true),
                            )
                        )
                    }
                }
            }
        }

    suspend fun saveNativeCredentials(
        draft: ConnectionDraft,
        originalDraft: ConnectionDraft,
        edits: List<NativeCredentialItem>,
    ): Result<Unit> = withContext(Dispatchers.IO) {
        if (edits.isEmpty()) return@withContext Result.success(Unit)
        runCatching {
            val editsArr = JSONArray()
            for (item in edits) {
                val value = if (item.mode == "system_account") {
                    JSONObject().put("username", item.username.trim()).put("password", item.password).toString()
                } else {
                    item.password
                }
                editsArr.put(
                    JSONObject()
                        .put("host", JSONArray(item.host))
                        .put("mode", item.mode)
                        .put("value", value)
                        .put("remember", item.remember),
                )
            }
            val cmd = JSONObject()
                .put("op", "save")
                .put("request", draft.toRequestJson(audio = false, clipboard = false))
                .put("original_request", originalDraft.toRequestJson(audio = false, clipboard = false))
                .put("edits", editsArr)
            val raw = NativeBridge.nativeNativeCredentials(dataDir, cmd.toString())
                ?: throw IllegalStateException(app.getString(R.string.err_keystore_unavailable))
            val res = JSONObject(raw)
            if (!res.optBoolean("ok")) {
                throw IllegalStateException(res.optString("error", app.getString(R.string.err_keystore_save)))
            }
        }
    }

    fun validateDraft(draft: ConnectionDraft): Result<Unit> = runCatching {
        val cmd = JSONObject()
            .put("op", "validate")
            .put("request", draft.toRequestJson(audioEnabled(), clipboardEnabled()))
        draft.credentialId?.let { cmd.put("credential_id", it) }
        callEngineOrThrow(cmd)
    }.map { Unit }

    fun saveDraft(draft: ConnectionDraft): Result<String?> = runCatching {
        if (draft.isPairingCode || !draft.saveConnection) {
            validateDraft(draft).getOrThrow()
            return@runCatching null
        }
        val cmd = JSONObject()
            .put("op", "save")
            .put("request", draft.toRequestJson(audioEnabled(), clipboardEnabled()))
            .put("name", draft.name.trim())
        draft.bookmarkId?.let { cmd.put("id", it) }
        draft.credentialId?.let { cmd.put("credential_id", it) }
        val saved = callEngineOrThrow(cmd)
        reloadBookmarks()
        saved.optJSONObject("value")?.optString("id")?.takeIf { it.isNotBlank() }
    }

    fun connectDraft(draft: ConnectionDraft): Result<Unit> = runCatching {
        val savedId = saveDraft(draft).getOrThrow()
        if (savedId != null) {
            connectSaved(savedId, draft.title)
        } else {
            onPendingInvitationDraft(if (draft.isPairingCode && draft.rememberAfterPairing) draft else null)
            val cmd = JSONObject()
                .put("op", "connect")
                .put("request", draft.toRequestJson(audioEnabled(), clipboardEnabled()))
            draft.credentialId?.let { cmd.put("credential_id", it) }
            beginSession(cmd, draft.title)
        }
    }

    fun deleteBookmark(id: String) {
        callEngine(JSONObject().put("op", "delete").put("id", id), true)
        reloadBookmarks()
    }

    fun connectSaved(id: String, title: String) {
        onPendingInvitationDraft(null)
        beginSession(
            JSONObject()
                .put("op", "connect_saved")
                .put("id", id)
                .put("audio", audioEnabled())
                .put("clipboard", clipboardEnabled()),
            title,
        )
    }

    fun connectUriTarget(hostAddress: String, port: Int, protocol: String = "removent", title: String = hostAddress) {
        onPendingInvitationDraft(null)
        val draft = ConnectionDraft(
            protocol = ConnectionProtocol.fromWire(protocol),
            name = title,
            host = hostAddress,
            port = port.toString(),
            saveConnection = false,
            rememberAfterPairing = false,
        )
        val cmd = JSONObject()
            .put("op", "connect")
            .put("request", draft.toRequestJson(audioEnabled(), clipboardEnabled()))
        beginSession(cmd, title)
    }

    fun sendWakeOnLan(bookmark: Bookmark): Result<Unit> = runCatching {
        callEngineOrThrow(JSONObject().put("op", "wake_send").put("id", bookmark.id))
    }.map { Unit }

    fun sendWakeOnLanRaw(macAddress: String, destination: String, port: String): Result<Unit> = runCatching {
        callEngineOrThrow(
            JSONObject()
                .put("op", "wake_send")
                .put("mac_address", macAddress)
                .put("destination", destination)
                .put("port", port),
        )
    }.map { Unit }

    fun configureWakeOnLan(
        bookmarkId: String?,
        discovered: DiscoveredHost?,
        macAddress: String,
        destination: String,
        port: String,
    ): Result<Unit> = runCatching {
        val cmd = JSONObject()
            .put("op", "wake_configure")
            .put("mac_address", macAddress.trim())
            .put("destination", destination.trim())
            .put("port", port.trim())
        if (!bookmarkId.isNullOrBlank()) {
            cmd.put("id", bookmarkId)
        } else if (discovered != null) {
            cmd.put("request", ConnectionDraft.fromDiscovered(discovered).toRequestJson(audio = false, clipboard = false))
            cmd.put("name", discovered.name)
        }
        callEngineOrThrow(cmd)
        reloadBookmarks()
    }.map { Unit }
}
