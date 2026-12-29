import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:webview_flutter/webview_flutter.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../core/logger.dart';

/// 基于百度官方移动端登录页的内嵌 WebView 登录页（支持手机短信验证码、密码与安全验证）。
class WebLoginPage extends StatefulWidget {
  /// 构造官方 WebView 登录页。
  const WebLoginPage({super.key, required this.controller});

  /// 全局应用控制器。
  final AppController controller;

  /// 推入官方 WebView 登录页，登录成功后返回提示文案。
  static Future<String?> push(BuildContext context, AppController controller) {
    return Navigator.of(context).push<String>(
      MaterialPageRoute<String>(
        builder: (_) => WebLoginPage(controller: controller),
      ),
    );
  }

  @override
  State<WebLoginPage> createState() => _WebLoginPageState();
}

class _WebLoginPageState extends State<WebLoginPage> {
  static const MethodChannel _cookieChannel = MethodChannel(
    'com.pandesk.app/auth_cookies',
  );
  static final Uri _loginUri = Uri.parse(
    'https://wappass.baidu.com/passport/?login&tpl=netdisk&u=https%3A%2F%2Fpan.baidu.com%2Fwap%2Fhome',
  );

  late final WebViewController _webController;
  int _progress = 0;
  bool _importing = false;
  bool _completed = false;
  String? _statusHint;

  @override
  void initState() {
    super.initState();
    _webController = WebViewController()
      ..setJavaScriptMode(JavaScriptMode.unrestricted)
      ..setNavigationDelegate(
        NavigationDelegate(
          onProgress: (value) {
            if (!mounted) return;
            setState(() => _progress = value);
          },
          onUrlChange: (_) {
            unawaited(_tryAutoImport(manual: false));
          },
          onPageFinished: (_) {
            unawaited(_tryAutoImport(manual: false));
          },
          onNavigationRequest: (request) {
            final uri = Uri.tryParse(request.url);
            if (uri == null) return NavigationDecision.prevent;
            // 仅放行 HTTP/HTTPS 页面，拦截拉起外部 App 的自定义协议避免报错
            if (uri.scheme == 'http' || uri.scheme == 'https') {
              return NavigationDecision.navigate;
            }
            AppLogger.info('拦截非网页跳转协议：${uri.scheme}');
            return NavigationDecision.prevent;
          },
          onWebResourceError: (error) {
            if (error.isForMainFrame == true) {
              AppLogger.warn('登录页面加载异常：${error.description}');
            }
          },
        ),
      )
      ..loadRequest(_loginUri);
  }

  Future<String> _readBaiduCookies() async {
    final raw = await _cookieChannel.invokeMethod<String>('getBaiduCookies');
    return raw?.trim() ?? '';
  }

  Future<void> _clearWebCookies() async {
    try {
      await _cookieChannel.invokeMethod<void>('clearWebCookies');
    } catch (err) {
      AppLogger.warn('清理登录 WebView Cookie 失败：$err');
    }
  }

  bool _hasBduss(String cookieHeader) {
    return cookieHeader.split(';').any((part) {
      final trimmed = part.trim();
      if (!trimmed.startsWith('BDUSS=')) return false;
      return trimmed.length > 'BDUSS='.length;
    });
  }

  Future<void> _tryAutoImport({required bool manual}) async {
    if (_importing || _completed) return;
    String cookies;
    try {
      cookies = await _readBaiduCookies();
    } catch (err) {
      if (manual && mounted) {
        setState(() => _statusHint = '读取登录状态失败：$err');
      }
      return;
    }

    if (!_hasBduss(cookies)) {
      if (manual && mounted) {
        setState(() => _statusHint = '尚未检测到已登录凭证，请先完成短信验证码或密码登录。');
      }
      return;
    }

    setState(() {
      _importing = true;
      _statusHint = '检测到登录状态，正在同步账号信息...';
    });
    AppLogger.info('检测到百度登录凭证，开始导入账号');

    try {
      final notice = await widget.controller.loginWithCookie(cookies);
      _completed = true;
      await _clearWebCookies();
      if (!mounted) return;
      HapticFeedback.lightImpact();
      Navigator.of(context).pop(notice);
    } catch (err) {
      AppLogger.warn('WebView 导入账号失败：$err');
      if (!mounted) return;
      setState(() {
        _importing = false;
        _statusHint = '导入账号失败：$err';
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final textTheme = Theme.of(context).textTheme;

    return Scaffold(
      appBar: AppBar(
        title: const Text('百度官方验证码登录'),
        actions: [
          IconButton(
            tooltip: '刷新页面',
            onPressed: _importing ? null : () => _webController.reload(),
            icon: const Icon(Icons.refresh_rounded),
          ),
          IconButton(
            tooltip: '重置登录环境',
            onPressed: _importing
                ? null
                : () async {
                    await _clearWebCookies();
                    if (!mounted) return;
                    setState(() => _statusHint = '已清理页面缓存，请重新登录。');
                    await _webController.loadRequest(_loginUri);
                  },
            icon: const Icon(Icons.restart_alt_rounded),
          ),
        ],
        bottom: _progress < 100
            ? PreferredSize(
                preferredSize: const Size.fromHeight(2),
                child: LinearProgressIndicator(
                  value: _progress / 100.0,
                  minHeight: 2,
                  backgroundColor: Colors.transparent,
                  color: tokens.accent,
                ),
              )
            : null,
      ),
      body: Column(
        children: [
          Expanded(
            child: Stack(
              children: [
                WebViewWidget(controller: _webController),
                if (_importing)
                  ColoredBox(
                    color: tokens.canvas.withValues(alpha: 0.72),
                    child: Center(
                      child: Column(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          CircularProgressIndicator(color: tokens.accent),
                          const SizedBox(height: AppSpacing.m),
                          Text(
                            '正在导入登录状态...',
                            style: textTheme.bodyMedium?.copyWith(
                              color: tokens.textPrimary,
                            ),
                          ),
                        ],
                      ),
                    ),
                  ),
              ],
            ),
          ),
          Container(
            padding: const EdgeInsets.fromLTRB(
              AppSpacing.l,
              AppSpacing.m,
              AppSpacing.l,
              AppSpacing.l,
            ),
            decoration: BoxDecoration(
              color: tokens.panel,
              border: Border(
                top: BorderSide(color: tokens.borderHairline, width: 1),
              ),
            ),
            child: SafeArea(
              top: false,
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  if (_statusHint != null) ...[
                    Text(
                      _statusHint!,
                      style: textTheme.bodySmall?.copyWith(
                        color: tokens.warning,
                      ),
                    ),
                    const SizedBox(height: AppSpacing.s),
                  ],
                  FilledButton.icon(
                    onPressed: _importing
                        ? null
                        : () => unawaited(_tryAutoImport(manual: true)),
                    icon: const Icon(Icons.verified_user_rounded),
                    label: const Text('我已登录，立即导入'),
                  ),
                ],
              ),
            ),
          ),
        ],
      ),
    );
  }
}
