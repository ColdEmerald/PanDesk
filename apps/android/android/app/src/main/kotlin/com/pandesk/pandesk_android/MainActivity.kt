package com.pandesk.pandesk_android

import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.pdf.PdfRenderer
import android.media.AudioManager
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.view.WindowManager
import android.webkit.CookieManager
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.concurrent.Executors
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/** PanDesk Android 主 Activity：提供官方登录 Cookie、原生 PdfRenderer 与播放器设备控制通道。 */
class MainActivity : FlutterActivity() {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val pdfExecutor = Executors.newSingleThreadExecutor()
    private val pdfSessions = HashMap<Int, PdfSession>()
    private var nextPdfSessionId = 1

    private class PdfSession(
        val descriptor: ParcelFileDescriptor,
        val renderer: PdfRenderer,
    ) {
        fun closeQuietly() {
            runCatching { renderer.close() }
            runCatching { descriptor.close() }
        }
    }

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        val messenger = flutterEngine.dartExecutor.binaryMessenger

        MethodChannel(messenger, AUTH_COOKIE_CHANNEL).setMethodCallHandler { call, result ->
            when (call.method) {
                "getBaiduCookies" -> {
                    val manager = CookieManager.getInstance()
                    manager.flush()
                    val merged = linkedMapOf<String, String>()
                    for (domainUrl in BAIDU_COOKIE_URLS) {
                        val raw = manager.getCookie(domainUrl) ?: continue
                        raw.split(';').forEach { segment ->
                            val trimmed = segment.trim()
                            val idx = trimmed.indexOf('=')
                            if (idx > 0) {
                                val key = trimmed.substring(0, idx).trim()
                                val value = trimmed.substring(idx + 1).trim()
                                if (key.isNotEmpty() && value.isNotEmpty()) {
                                    merged[key] = value
                                }
                            }
                        }
                    }
                    result.success(merged.entries.joinToString("; ") { "${it.key}=${it.value}" })
                }

                "clearWebCookies" -> {
                    val manager = CookieManager.getInstance()
                    manager.removeAllCookies {
                        manager.flush()
                        result.success(null)
                    }
                }

                else -> result.notImplemented()
            }
        }

        MethodChannel(messenger, PDF_CHANNEL).setMethodCallHandler { call, result ->
            when (call.method) {
                "openPdf" -> {
                    val path = call.argument<String>("path")
                    if (path.isNullOrBlank()) {
                        result.error("INVALID_ARG", "PDF 文件路径为空", null)
                        return@setMethodCallHandler
                    }
                    pdfExecutor.execute {
                        try {
                            val file = File(path)
                            if (!file.exists()) {
                                mainHandler.post { result.error("NOT_FOUND", "PDF 缓存文件不存在", null) }
                                return@execute
                            }
                            val pfd = ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
                            val renderer = PdfRenderer(pfd)
                            val sessionId = nextPdfSessionId++
                            pdfSessions[sessionId] = PdfSession(pfd, renderer)
                            val count = renderer.pageCount
                            mainHandler.post {
                                result.success(mapOf("sessionId" to sessionId, "pageCount" to count))
                            }
                        } catch (e: SecurityException) {
                            mainHandler.post { result.error("ENCRYPTED", "该 PDF 已加密，暂不支持直接预览", null) }
                        } catch (e: Exception) {
                            mainHandler.post { result.error("OPEN_FAILED", e.message ?: "无法打开 PDF", null) }
                        }
                    }
                }

                "renderPage" -> {
                    val sessionId = call.argument<Int>("sessionId") ?: -1
                    val pageIndex = call.argument<Int>("pageIndex") ?: 0
                    val maxWidth = (call.argument<Int>("maxWidth") ?: 1080).coerceIn(320, 1440)
                    pdfExecutor.execute {
                        val session = pdfSessions[sessionId]
                        if (session == null) {
                            mainHandler.post { result.error("NO_SESSION", "PDF 会话已关闭", null) }
                            return@execute
                        }
                        if (pageIndex < 0 || pageIndex >= session.renderer.pageCount) {
                            mainHandler.post { result.error("OUT_OF_RANGE", "页码越界", null) }
                            return@execute
                        }
                        var page: PdfRenderer.Page? = null
                        var bitmap: Bitmap? = null
                        try {
                            page = session.renderer.openPage(pageIndex)
                            val ratio = maxWidth.toFloat() / max(1, page.width)
                            val outW = min(maxWidth, max(1, (page.width * ratio).roundToInt()))
                            val outH = min(2048, max(1, (page.height * ratio).roundToInt()))
                            bitmap = Bitmap.createBitmap(outW, outH, Bitmap.Config.ARGB_8888)
                            // 强制填充白底，防止深色主题下透明底 PDF 文字不可见
                            bitmap.eraseColor(Color.WHITE)
                            page.render(bitmap, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                            val out = ByteArrayOutputStream()
                            val format = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                                Bitmap.CompressFormat.WEBP_LOSSY
                            } else {
                                @Suppress("DEPRECATION")
                                Bitmap.CompressFormat.WEBP
                            }
                            bitmap.compress(format, 90, out)
                            val pageDir = File(cacheDir, "pdf_pages")
                            if (!pageDir.exists()) pageDir.mkdirs()
                            val outFile = File(pageDir, "s${sessionId}_p${pageIndex}_w${maxWidth}.webp")
                            outFile.writeBytes(out.toByteArray())
                            mainHandler.post {
                                result.success(
                                    mapOf(
                                        "path" to outFile.absolutePath,
                                        "width" to outW,
                                        "height" to outH,
                                    )
                                )
                            }
                        } catch (e: Exception) {
                            mainHandler.post { result.error("RENDER_FAILED", e.message ?: "渲染 PDF 页面失败", null) }
                        } finally {
                            runCatching { page?.close() }
                            runCatching { bitmap?.recycle() }
                        }
                    }
                }

                "closePdf" -> {
                    val sessionId = call.argument<Int>("sessionId") ?: -1
                    pdfExecutor.execute {
                        pdfSessions.remove(sessionId)?.closeQuietly()
                        File(cacheDir, "pdf_pages")
                            .listFiles { f -> f.name.startsWith("s${sessionId}_") }
                            ?.forEach { runCatching { it.delete() } }
                        mainHandler.post { result.success(null) }
                    }
                }

                else -> result.notImplemented()
            }
        }

        MethodChannel(messenger, PLAYER_DEVICE_CHANNEL).setMethodCallHandler { call, result ->
            when (call.method) {
                "getBrightness" -> {
                    val cur = window.attributes.screenBrightness
                    val value = if (cur < 0f) 0.5f else cur.coerceIn(0.01f, 1.0f)
                    result.success(value.toDouble())
                }

                "setBrightness" -> {
                    val value = (call.argument<Double>("value") ?: -1.0).toFloat()
                    val lp = window.attributes
                    lp.screenBrightness = if (value < 0f) {
                        WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE
                    } else {
                        value.coerceIn(0.01f, 1.0f)
                    }
                    window.attributes = lp
                    result.success(null)
                }

                "getVolume" -> {
                    val audio = getSystemService(Context.AUDIO_SERVICE) as AudioManager
                    val cur = audio.getStreamVolume(AudioManager.STREAM_MUSIC)
                    val maxVol = max(1, audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC))
                    result.success(cur.toDouble() / maxVol.toDouble())
                }

                "setVolume" -> {
                    val value = (call.argument<Double>("value") ?: 0.5).coerceIn(0.0, 1.0)
                    val audio = getSystemService(Context.AUDIO_SERVICE) as AudioManager
                    val maxVol = max(1, audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC))
                    val target = (value * maxVol).roundToInt().coerceIn(0, maxVol)
                    // flag=0 隐藏系统原生 HUD，仅展示 PanDesk 自定义居中 OSD
                    audio.setStreamVolume(AudioManager.STREAM_MUSIC, target, 0)
                    result.success(null)
                }

                "openExternalMedia" -> {
                    val url = call.argument<String>("url") ?: ""
                    val mime = call.argument<String>("mimeType") ?: "video/*"
                    if (!url.startsWith("http://127.0.0.1:")) {
                        result.error("INVALID_URL", "仅允许传递本地回环流地址", null)
                        return@setMethodCallHandler
                    }
                    try {
                        val intent = Intent(Intent.ACTION_VIEW).apply {
                            setDataAndType(Uri.parse(url), mime)
                            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                        }
                        startActivity(Intent.createChooser(intent, "选择外部播放器打开"))
                        result.success(true)
                    } catch (e: Exception) {
                        result.error("NO_APP", "未找到可播放此格式的外部应用", null)
                    }
                }

                else -> result.notImplemented()
            }
        }
    }

    override fun onDestroy() {
        pdfExecutor.execute {
            pdfSessions.values.forEach { it.closeQuietly() }
            pdfSessions.clear()
            runCatching { File(cacheDir, "pdf_pages").deleteRecursively() }
        }
        pdfExecutor.shutdown()
        super.onDestroy()
    }

    private companion object {
        const val AUTH_COOKIE_CHANNEL = "com.pandesk.app/auth_cookies"
        const val PDF_CHANNEL = "com.pandesk.app/pdf"
        const val PLAYER_DEVICE_CHANNEL = "com.pandesk.app/player_device"
        val BAIDU_COOKIE_URLS = listOf(
            "https://baidu.com",
            "https://passport.baidu.com",
            "https://wappass.baidu.com",
            "https://pan.baidu.com",
        )
    }
}
