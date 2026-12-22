package com.chaozj.rble

import android.app.Application
import android.os.Handler
import android.os.Looper
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import java.io.File
import java.security.KeyStore
import java.security.MessageDigest
import java.util.concurrent.Executors
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import org.json.JSONObject

class RbleApp : Application() {
    override fun onCreate() {
        super.onCreate()
        Calls.initialize(this)
        Native.initialize(this)
    }
}

/** JNI is private to the application. Only projected state reaches Compose. */
internal object Native {
    private external fun start(app: Application, directory: String, media: String): Boolean
    private external fun fetchUpdate(directory: String, installed: String, version: String, build: Int): String
    fun downloadUpdate(folder: File, source: String): JSONObject {
        check(available)
        return JSONObject(fetchUpdate(folder.absolutePath, source, BuildConfig.VERSION_NAME, BuildConfig.VERSION_CODE))
    }
    private external fun glyph(text: String): ByteArray?
    internal fun emoji(text: String): ByteArray? = if (available && text.length <= 64) glyph(text) else null
    private external fun send(bytes: ByteArray): Boolean
    private val main = Handler(Looper.getMainLooper())
    private val decoder = Executors.newSingleThreadExecutor { Thread(it, "rble-updates") }
    private lateinit var vault: Vault
    private var available = false

    fun initialize(app: Application) {
        vault = Vault(app.noBackupFilesDir)
        available = try {
            System.loadLibrary("rble_desktop")
            start(app, app.noBackupFilesDir.absolutePath, File(app.cacheDir, "Rble").absolutePath)
        } catch (_: LinkageError) {
            false
        } catch (_: RuntimeException) {
            false
        }
        if (!available) Calls.notice("语音核心启动失败，请检查安装包。")
    }

    fun command(op: String, vararg data: Pair<String, Any?>): Boolean {
        val message = JSONObject().put("op", op)
        data.forEach { (key, value) -> message.put(key, value) }
        val bytes = message.toString().toByteArray()
        val accepted = try { available && send(bytes) } finally { bytes.fill(0) }
        if (!accepted) Calls.notice("当前操作未执行，请稍后重试。")
        return accepted
    }

    // JNI callbacks can run on the voice thread. Move all JSON work off it.
    @Suppress("unused")
    fun onUpdate(bytes: ByteArray) {
        decoder.execute {
            try {
                val update = decodeUpdate(JSONObject(bytes.toString(Charsets.UTF_8)))
                if (update != null) main.post { Calls.apply(update) }
            } catch (_: Exception) {
                main.post { Calls.notice("无法读取语音核心的状态。") }
            } finally {
                bytes.fill(0)
            }
        }
    }

    @Suppress("unused")
    fun readCredential(host: String): ByteArray? = runCatching { vault.read(host) }.getOrNull()

    @Suppress("unused")
    fun storeCredential(host: String, bytes: ByteArray): Boolean = try {
        vault.write(host, bytes)
        true
    } catch (_: Exception) {
        false
    } finally {
        bytes.fill(0)
    }
}

/** Only the rotating, per-installation renewal credential is saved. */
internal class Vault(private val directory: File) {
    private val alias = "com.chaozj.rble.renewal.v1"
    private fun key(): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(alias, null) as? SecretKey)?.let { return it }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        generator.init(
            KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build()
        )
        return generator.generateKey()
    }

    private fun file(host: String): AtomicFile {
        val name = MessageDigest.getInstance("SHA-256").digest(host.toByteArray()).toHexString()
        return AtomicFile(File(directory, "renewal-$name"))
    }

    @Synchronized
    fun read(host: String): ByteArray {
        val slot = file(host)
        if (!slot.baseFile.exists()) return ByteArray(0)
        require(slot.baseFile.length() in 29..4096)
        val data = slot.readFully()
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, data, 0, 12))
        cipher.updateAAD(host.toByteArray())
        return cipher.doFinal(data, 12, data.size - 12)
    }

    @Synchronized
    fun write(host: String, bytes: ByteArray) {
        val slot = file(host)
        if (bytes.isEmpty()) {
            slot.delete()
            check(!slot.baseFile.exists())
            return
        }
        require(bytes.size <= 4068)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, key())
        cipher.updateAAD(host.toByteArray())
        val data = cipher.doFinal(bytes)
        check(cipher.iv.size == 12)
        val output = slot.startWrite()
        try {
            output.write(cipher.iv)
            output.write(data)
            slot.finishWrite(output)
        } catch (e: Exception) {
            slot.failWrite(output)
            throw e
        }
    }
}
