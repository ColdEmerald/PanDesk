package com.pandesk.pandesk_android

import android.webkit.CookieManager
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel

/** PanDesk Android 主 Activity，额外提供官方登录 WebView 的 Cookie 读取与清理通道。 */
class MainActivity : FlutterActivity() {
    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        MethodChannel(
            flutterEngine.dartExecutor.binaryMessenger,
            AUTH_COOKIE_CHANNEL,
        ).setMethodCallHandler { call, result ->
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
                    val combined = merged.entries.joinToString("; ") { "${it.key}=${it.value}" }
                    result.success(combined)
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
    }

    private companion object {
        const val AUTH_COOKIE_CHANNEL = "com.pandesk.app/auth_cookies"
        val BAIDU_COOKIE_URLS = listOf(
            "https://baidu.com",
            "https://passport.baidu.com",
            "https://wappass.baidu.com",
            "https://pan.baidu.com",
        )
    }
}
