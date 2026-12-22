package dev.loom.remote.data

import android.content.Context
import android.content.SharedPreferences
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Keeps the paired computers, including their device tokens, encrypted with a
 * key that never leaves the Android Keystore.
 */
class ServerStore(context: Context) {
    private val prefs: SharedPreferences =
        context.getSharedPreferences("loom_server", Context.MODE_PRIVATE)

    private val _profiles = MutableStateFlow(load())
    val profiles: StateFlow<Profiles> = _profiles.asStateFlow()

    private val _server = MutableStateFlow(_profiles.value.current)
    /** The computer the app is connected to, or null when nothing is paired. */
    val server: StateFlow<ServerConfig?> = _server.asStateFlow()

    private fun key(): SecretKey {
        val ks = KeyStore.getInstance(KEYSTORE).apply { load(null) }
        (ks.getEntry(KEY_ALIAS, null) as? KeyStore.SecretKeyEntry)?.let { return it.secretKey }
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE)
        gen.init(
            KeyGenParameterSpec.Builder(KEY_ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build(),
        )
        return gen.generateKey()
    }

    private fun load(): Profiles {
        val blob = prefs.getString(PREF_BLOB, null) ?: return Profiles()
        return try {
            val bytes = Base64.decode(blob, Base64.NO_WRAP)
            val cipher = Cipher.getInstance(TRANSFORM)
            cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, bytes, 0, IV_LEN))
            Profiles.decode(String(cipher.doFinal(bytes, IV_LEN, bytes.size - IV_LEN), Charsets.UTF_8)) ?: Profiles()
        } catch (_: Exception) {
            Profiles()
        }
    }

    @Synchronized
    private fun update(change: (Profiles) -> Profiles) {
        val next = change(_profiles.value)
        val cipher = Cipher.getInstance(TRANSFORM)
        cipher.init(Cipher.ENCRYPT_MODE, key())
        val sealed = cipher.iv + cipher.doFinal(Profiles.encode(next).toByteArray(Charsets.UTF_8))
        prefs.edit().putString(PREF_BLOB, Base64.encodeToString(sealed, Base64.NO_WRAP)).apply()
        _profiles.value = next
        _server.value = next.current
    }

    /** Saves a freshly paired computer and makes it current. */
    fun add(config: ServerConfig) = update { it.added(config) }

    fun switchTo(deviceId: String) = update { it.switchedTo(deviceId) }

    fun remove(deviceId: String) = update { it.removed(deviceId) }

    private companion object {
        const val KEYSTORE = "AndroidKeyStore"
        const val KEY_ALIAS = "loom_remote_server"
        const val TRANSFORM = "AES/GCM/NoPadding"
        const val IV_LEN = 12
        const val PREF_BLOB = "server"
    }
}

/** Which phone notifications to show; see [dev.loom.remote.notify.AlertRules]. */
data class NotificationPrefs(
    /** Keep a connection open in the background to deliver alerts. */
    val background: Boolean = true,
    val needsYou: Boolean = true,
    val idle: Boolean = true,
    val ended: Boolean = true,
    val questions: Boolean = true,
)

class PrefsStore(context: Context) {
    private val prefs = context.getSharedPreferences("loom_prefs", Context.MODE_PRIVATE)
    private val _notifications = MutableStateFlow(read())
    val notifications: StateFlow<NotificationPrefs> = _notifications.asStateFlow()

    private fun read() = NotificationPrefs(
        background = prefs.getBoolean("background", true),
        needsYou = prefs.getBoolean("needs_you", true),
        idle = prefs.getBoolean("idle", true),
        ended = prefs.getBoolean("ended", true),
        questions = prefs.getBoolean("questions", true),
    )

    fun update(change: (NotificationPrefs) -> NotificationPrefs) {
        val next = change(_notifications.value)
        prefs.edit()
            .putBoolean("background", next.background)
            .putBoolean("needs_you", next.needsYou)
            .putBoolean("idle", next.idle)
            .putBoolean("ended", next.ended)
            .putBoolean("questions", next.questions)
            .apply()
        _notifications.value = next
    }

    /** Size session terminals for this phone; see [dev.loom.remote.data.LoomRepository.resizeTerminal]. */
    var fitToPhone: Boolean
        get() = prefs.getBoolean("fit_to_phone", true)
        set(v) = prefs.edit().putBoolean("fit_to_phone", v).apply()

    var askedNotificationPermission: Boolean
        get() = prefs.getBoolean("asked_post_notifications", false)
        set(v) = prefs.edit().putBoolean("asked_post_notifications", v).apply()
}
