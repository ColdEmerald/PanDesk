package com.pandesk.pandesk_android

import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.pdf.PdfRenderer
import android.graphics.pdf.RenderParams
import android.media.AudioManager
import android.net.Uri
import android.os.BatteryManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.view.WindowManager
import android.webkit.CookieManager
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.io.File
import java.io.FileOutputStream
import java.util.concurrent.Executors
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/** PanDesk Android 主 Activity：提供官方登录 Cookie、原生 PdfRenderer（含等比/去脏 Alpha/局部高清瓦片）与播放器设备控制通道。 */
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
                            val count = renderer.pageCount
                            val pages = ArrayList<Map<String, Int>>(count)
                            for (i in 0 until count) {
                                renderer.openPage(i).use { page ->
                                    pages.add(
                                        mapOf(
                                            "width" to max(1, page.width),
                                            "height" to max(1, page.height),
                                        )
                                    )
                                }
                            }
                            val sessionId = nextPdfSessionId++
                            pdfSessions[sessionId] = PdfSession(pfd, renderer)
                            mainHandler.post {
                                result.success(
                                    mapOf(
                                        "sessionId" to sessionId,
                                        "pageCount" to count,
                                        "pages" to pages,
                                    )
                                )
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
                    val maxWidth = (call.argument<Int>("maxWidth") ?: 1440).coerceIn(320, 2400)
                    val maxHeight = (call.argument<Int>("maxHeight") ?: 3600).coerceIn(320, 4096)
                    val renderMode = call.argument<String>("renderMode") ?: "print"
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
                        try {
                            page = session.renderer.openPage(pageIndex)
                            val pageW = max(1, page.width)
                            val pageH = max(1, page.height)
                            // 严格统一缩放比，避免单独截断高度造成纵向压扁与 SMask 错位
                            val scale = min(
                                maxWidth.toFloat() / pageW.toFloat(),
                                maxHeight.toFloat() / pageH.toFloat(),
                            ).coerceAtLeast(0.1f)
                            val outW = max(1, (pageW * scale).roundToInt())
                            val outH = max(1, (pageH * scale).roundToInt())
                            val matrix = Matrix().apply {
                                setScale(outW.toFloat() / pageW.toFloat(), outH.toFloat() / pageH.toFloat())
                            }
                            val clip = Rect(0, 0, outW, outH)
                            val pageDir = File(cacheDir, "pdf_pages").apply { mkdirs() }
                            val outFile = File(pageDir, "s${sessionId}_p${pageIndex}_w${outW}_${renderMode}.webp")
                            renderAndWriteFlattened(
                                page = page,
                                outW = outW,
                                outH = outH,
                                destClip = clip,
                                transform = matrix,
                                renderMode = renderMode,
                                outFile = outFile,
                                quality = 90,
                            )
                            mainHandler.post {
                                result.success(
                                    mapOf(
                                        "path" to outFile.absolutePath,
                                        "width" to outW,
                                        "height" to outH,
                                        "pageWidth" to pageW,
                                        "pageHeight" to pageH,
                                    )
                                )
                            }
                        } catch (e: Exception) {
                            mainHandler.post { result.error("RENDER_FAILED", e.message ?: "渲染 PDF 页面失败", null) }
                        } finally {
                            runCatching { page?.close() }
                        }
                    }
                }

                "renderRegion" -> {
                    val sessionId = call.argument<Int>("sessionId") ?: -1
                    val pageIndex = call.argument<Int>("pageIndex") ?: 0
                    val u0 = (call.argument<Double>("u0") ?: 0.0).toFloat().coerceIn(0f, 0.99f)
                    val v0 = (call.argument<Double>("v0") ?: 0.0).toFloat().coerceIn(0f, 0.99f)
                    val u1 = (call.argument<Double>("u1") ?: 1.0).toFloat().coerceIn(u0 + 0.01f, 1f)
                    val v1 = (call.argument<Double>("v1") ?: 1.0).toFloat().coerceIn(v0 + 0.01f, 1f)
                    val targetTileWidth = (call.argument<Int>("targetTileWidth") ?: 1440).coerceIn(320, 2048)
                    val renderMode = call.argument<String>("renderMode") ?: "print"
                    val maxTileDim = 2048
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
                        try {
                            page = session.renderer.openPage(pageIndex)
                            val pageW = max(1, page.width).toFloat()
                            val pageH = max(1, page.height).toFloat()
                            val regionW = pageW * (u1 - u0)
                            val regionH = pageH * (v1 - v0)
                            val rawScale = targetTileWidth.toFloat() / regionW
                            val maxScale = min(maxTileDim.toFloat() / regionW, maxTileDim.toFloat() / regionH)
                            val scale = min(rawScale, maxScale).coerceAtLeast(0.5f)
                            val tileW = max(1, (regionW * scale).roundToInt())
                            val tileH = max(1, (regionH * scale).roundToInt())
                            val matrix = Matrix().apply {
                                setScale(scale, scale)
                                postTranslate(-u0 * pageW * scale, -v0 * pageH * scale)
                            }
                            val clip = Rect(0, 0, tileW, tileH)
                            val pageDir = File(cacheDir, "pdf_pages").apply { mkdirs() }
                            val tag = "${(u0 * 1000).roundToInt()}_${(v0 * 1000).roundToInt()}_${(u1 * 1000).roundToInt()}_${(v1 * 1000).roundToInt()}"
                            // 删除同一会话同一页的旧瓦片，控制缓存占用
                            pageDir.listFiles { f ->
                                f.name.startsWith("s${sessionId}_t${pageIndex}_")
                            }?.forEach { runCatching { it.delete() } }
                            val outFile = File(pageDir, "s${sessionId}_t${pageIndex}_${tag}_${tileW}_${renderMode}.webp")
                            renderAndWriteFlattened(
                                page = page,
                                outW = tileW,
                                outH = tileH,
                                destClip = clip,
                                transform = matrix,
                                renderMode = renderMode,
                                outFile = outFile,
                                quality = 92,
                            )
                            mainHandler.post {
                                result.success(
                                    mapOf(
                                        "path" to outFile.absolutePath,
                                        "width" to tileW,
                                        "height" to tileH,
                                        "u0" to u0.toDouble(),
                                        "v0" to v0.toDouble(),
                                        "u1" to u1.toDouble(),
                                        "v1" to v1.toDouble(),
                                    )
                                )
                            }
                        } catch (e: Exception) {
                            mainHandler.post { result.error("TILE_FAILED", e.message ?: "渲染高清区域失败", null) }
                        } finally {
                            runCatching { page?.close() }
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

                "getBatteryStatus" -> {
                    val info = runCatching {
                        val bm = getSystemService(Context.BATTERY_SERVICE) as BatteryManager
                        val level = bm.getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY).coerceIn(0, 100)
                        val batteryIntent = registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
                        val status = batteryIntent?.getIntExtra(BatteryManager.EXTRA_STATUS, -1) ?: -1
                        val charging = status == BatteryManager.BATTERY_STATUS_CHARGING ||
                            status == BatteryManager.BATTERY_STATUS_FULL
                        mapOf("level" to level, "charging" to charging)
                    }.getOrElse {
                        mapOf("level" to -1, "charging" to false)
                    }
                    result.success(info)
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

    private fun renderAndWriteFlattened(
        page: PdfRenderer.Page,
        outW: Int,
        outH: Int,
        destClip: Rect,
        transform: Matrix,
        renderMode: String,
        outFile: File,
        quality: Int,
    ) {
        val rawBitmap = Bitmap.createBitmap(outW, outH, Bitmap.Config.ARGB_8888)
        var flattened: Bitmap? = null
        try {
            // 渲染前铺纯白纸张底色
            rawBitmap.eraseColor(Color.WHITE)

            // 默认使用 RENDER_MODE_FOR_PRINT，避免 Android 15/16 DISPLAY 模式渲染非打印遮罩层与 OLED 彩边
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.VANILLA_ICE_CREAM) {
                val builder = when (renderMode) {
                    "display_annot" -> RenderParams.Builder(RenderParams.RENDER_MODE_FOR_DISPLAY)
                        .setRenderFlags(
                            RenderParams.FLAG_RENDER_HIGHLIGHT_ANNOTATIONS or
                                RenderParams.FLAG_RENDER_TEXT_ANNOTATIONS
                        )
                    "display" -> RenderParams.Builder(RenderParams.RENDER_MODE_FOR_DISPLAY)
                        .setRenderFlags(0)
                    else -> RenderParams.Builder(RenderParams.RENDER_MODE_FOR_PRINT)
                }
                page.render(rawBitmap, destClip, transform, builder.build())
            } else {
                val modeInt = if (renderMode.startsWith("display")) {
                    PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY
                } else {
                    PdfRenderer.Page.RENDER_MODE_FOR_PRINT
                }
                page.render(rawBitmap, destClip, transform, modeInt)
            }

            // 渲染后强制白底二次拍平并 setHasAlpha(false)，阻断 PDFium 脏 Alpha 透传造成灰棕块遮挡
            flattened = Bitmap.createBitmap(outW, outH, Bitmap.Config.ARGB_8888).apply {
                val canvas = Canvas(this)
                canvas.drawColor(Color.WHITE)
                canvas.drawBitmap(rawBitmap, 0f, 0f, Paint(Paint.FILTER_BITMAP_FLAG))
                setHasAlpha(false)
            }

            val tmpFile = File(outFile.parentFile, "${outFile.name}.tmp")
            FileOutputStream(tmpFile).use { fos ->
                val format = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    Bitmap.CompressFormat.WEBP_LOSSY
                } else {
                    @Suppress("DEPRECATION")
                    Bitmap.CompressFormat.WEBP
                }
                flattened.compress(format, quality, fos)
            }
            if (!tmpFile.renameTo(outFile)) {
                tmpFile.copyTo(outFile, overwrite = true)
                tmpFile.delete()
            }
        } finally {
            rawBitmap.recycle()
            flattened?.recycle()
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
