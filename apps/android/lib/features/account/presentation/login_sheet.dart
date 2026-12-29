import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../core/logger.dart';
import '../../../src/rust/api.dart' as rust_api;
import 'web_login_page.dart';

/// 移动端三模式账号登录底部弹窗（官方验证码登录 / Cookie 导入 / 扫码登录）。
class LoginBottomSheet extends StatefulWidget {
  /// 构造登录弹窗。
  const LoginBottomSheet({super.key, required this.controller});

  /// 全局应用控制器。
  final AppController controller;

  /// 以圆角底部弹窗形式展示登录页，成功登录时返回提示文案。
  static Future<String?> show(BuildContext context, AppController controller) {
    return showModalBottomSheet<String>(
      context: context,
      isScrollControlled: true,
      useSafeArea: true,
      showDragHandle: true,
      builder: (_) => LoginBottomSheet(controller: controller),
    );
  }

  @override
  State<LoginBottomSheet> createState() => _LoginBottomSheetState();
}

class _LoginBottomSheetState extends State<LoginBottomSheet>
    with WidgetsBindingObserver {
  int _tabIndex = 0; // 0 = 验证码登录（默认）, 1 = Cookie 导入, 2 = 扫码登录
  final TextEditingController _cookieController = TextEditingController();

  bool _qrLoading = false;
  Uint8List? _qrBytes;
  BigInt? _qrGeneration;
  String _qrStatusText = '切换至此标签后自动生成登录二维码';
  bool _qrExpiredOrFailed = false;
  Timer? _pollTimer;

  bool _submittingCookie = false;
  String? _cookieError;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed &&
        _tabIndex == 2 &&
        _qrGeneration != null) {
      unawaited(_pollOnce());
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _pollTimer?.cancel();
    if (_qrGeneration != null) {
      unawaited(rust_api.cancelQrLogin());
    }
    _cookieController.dispose();
    super.dispose();
  }

  void _onSelectTab(int nextIndex) {
    if (_tabIndex == nextIndex) return;
    setState(() => _tabIndex = nextIndex);
    if (nextIndex == 2) {
      if (_qrBytes == null && !_qrLoading) {
        unawaited(_startQrSession());
      }
    } else {
      _pollTimer?.cancel();
    }
  }

  Future<void> _openWebLogin() async {
    final notice = await WebLoginPage.push(context, widget.controller);
    if (!mounted || notice == null) return;
    Navigator.of(context).pop(notice);
  }

  Future<void> _startQrSession() async {
    _pollTimer?.cancel();
    setState(() {
      _qrLoading = true;
      _qrExpiredOrFailed = false;
      _qrStatusText = '正在生成安全登录二维码...';
    });
    try {
      final challenge = await rust_api.startQrLogin();
      if (!mounted) return;
      setState(() {
        _qrBytes = challenge.pngBytes;
        _qrGeneration = challenge.generation;
        _qrLoading = false;
        _qrStatusText = '请使用另一台设备的百度网盘 App 扫描二维码';
      });
      _pollTimer = Timer.periodic(
        const Duration(milliseconds: 1200),
        (_) => unawaited(_pollOnce()),
      );
    } catch (err) {
      if (!mounted) return;
      setState(() {
        _qrLoading = false;
        _qrExpiredOrFailed = true;
        _qrStatusText = '生成二维码失败：$err';
      });
    }
  }

  Future<void> _pollOnce() async {
    final gen = _qrGeneration;
    if (gen == null) return;
    try {
      final res = await rust_api.pollQrStatus(generation: gen);
      if (!mounted) return;
      setState(() {
        _qrStatusText = res.message;
        _qrExpiredOrFailed = res.state == 'expired' || res.state == 'failed';
      });
      if (res.state == 'confirmed' && res.auth != null) {
        _pollTimer?.cancel();
        HapticFeedback.lightImpact();
        widget.controller.applyAuthSnapshot(res.auth!);
        Navigator.of(context).pop(res.message);
      } else if (_qrExpiredOrFailed) {
        _pollTimer?.cancel();
      }
    } catch (err) {
      AppLogger.warn('轮询扫码状态异常：$err');
    }
  }

  Future<void> _submitCookie() async {
    final raw = _cookieController.text.trim();
    if (raw.isEmpty) {
      setState(() => _cookieError = '请粘贴包含 BDUSS 的完整 Cookie');
      return;
    }
    setState(() {
      _submittingCookie = true;
      _cookieError = null;
    });
    try {
      final notice = await widget.controller.loginWithCookie(raw);
      if (!mounted) return;
      HapticFeedback.lightImpact();
      Navigator.of(context).pop(notice);
    } catch (err) {
      if (!mounted) return;
      setState(() {
        _submittingCookie = false;
        _cookieError = err.toString();
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final textTheme = Theme.of(context).textTheme;
    final bottomInset = MediaQuery.viewInsetsOf(context).bottom;

    return Padding(
      padding: EdgeInsets.fromLTRB(
        AppSpacing.xl,
        AppSpacing.s,
        AppSpacing.xl,
        AppSpacing.xl + bottomInset,
      ),
      child: SingleChildScrollView(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text('登录百度网盘账号', style: textTheme.headlineSmall),
            const SizedBox(height: AppSpacing.xs),
            Text(
              '凭证仅保存在本机应用私有目录，直连官方接口不经过第三方中转。',
              style: textTheme.bodySmall?.copyWith(color: tokens.textDim),
            ),
            const SizedBox(height: AppSpacing.l),
            SegmentedButton<int>(
              showSelectedIcon: false,
              segments: const <ButtonSegment<int>>[
                ButtonSegment<int>(value: 0, label: Text('验证码登录')),
                ButtonSegment<int>(value: 1, label: Text('Cookie 导入')),
                ButtonSegment<int>(value: 2, label: Text('扫码登录')),
              ],
              selected: <int>{_tabIndex},
              onSelectionChanged: (next) => _onSelectTab(next.first),
            ),
            const SizedBox(height: AppSpacing.xl),
            if (_tabIndex == 0) _buildSmsWebPane(tokens, textTheme),
            if (_tabIndex == 1) _buildCookiePane(tokens, textTheme),
            if (_tabIndex == 2) _buildQrPane(tokens, textTheme),
          ],
        ),
      ),
    );
  }

  Widget _buildSmsWebPane(AppTokens tokens, TextTheme textTheme) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Container(
          padding: const EdgeInsets.all(AppSpacing.l),
          decoration: BoxDecoration(
            color: tokens.surface,
            borderRadius: AppRadius.borderL,
            border: Border.all(color: tokens.borderHairline),
          ),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Container(
                width: 40,
                height: 40,
                decoration: BoxDecoration(
                  color: tokens.accentSoftBg,
                  borderRadius: AppRadius.borderM,
                  border: Border.all(color: tokens.accentBorder),
                ),
                child: Icon(Icons.sms_rounded, color: tokens.accent, size: 22),
              ),
              const SizedBox(width: AppSpacing.m),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text('推荐：官方手机号验证码登录', style: textTheme.titleMedium),
                    const SizedBox(height: AppSpacing.xs),
                    Text(
                      '直接打开百度官方移动登录页（wappass.baidu.com），无需切换 App 扫码；登录完成后自动提取会话并清空页面缓存。',
                      style: textTheme.bodySmall?.copyWith(
                        color: tokens.textSecondary,
                      ),
                    ),
                  ],
                ),
              ),
            ],
          ),
        ),
        const SizedBox(height: AppSpacing.l),
        FilledButton.icon(
          onPressed: _openWebLogin,
          icon: const Icon(Icons.open_in_new_rounded),
          label: const Text('打开官方登录页'),
        ),
      ],
    );
  }

  Widget _buildQrPane(AppTokens tokens, TextTheme textTheme) {
    return Column(
      children: [
        Container(
          width: 220,
          height: 220,
          padding: const EdgeInsets.all(AppSpacing.m),
          decoration: BoxDecoration(
            color: Colors.white,
            borderRadius: AppRadius.borderL,
            border: Border.all(color: tokens.border),
          ),
          child: _qrLoading
              ? const Center(child: CircularProgressIndicator())
              : _qrBytes != null
              ? Image.memory(_qrBytes!, fit: BoxFit.contain)
              : Center(
                  child: Icon(
                    Icons.qr_code_2_rounded,
                    size: 64,
                    color: tokens.textDim,
                  ),
                ),
        ),
        const SizedBox(height: AppSpacing.l),
        Text(
          _qrStatusText,
          textAlign: TextAlign.center,
          style: textTheme.bodyMedium?.copyWith(
            color: _qrExpiredOrFailed ? tokens.warning : tokens.textSecondary,
          ),
        ),
        const SizedBox(height: AppSpacing.l),
        OutlinedButton.icon(
          onPressed: _qrLoading ? null : _startQrSession,
          icon: const Icon(Icons.refresh_rounded),
          label: const Text('刷新二维码'),
        ),
      ],
    );
  }

  Widget _buildCookiePane(AppTokens tokens, TextTheme textTheme) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        TextField(
          controller: _cookieController,
          maxLines: 4,
          minLines: 3,
          decoration: const InputDecoration(
            hintText: '粘贴 BDUSS=...; STOKEN=... 或完整网页版 Cookie',
          ),
        ),
        if (_cookieError != null) ...[
          const SizedBox(height: AppSpacing.s),
          Text(
            _cookieError!,
            style: textTheme.bodySmall?.copyWith(color: tokens.danger),
          ),
        ],
        const SizedBox(height: AppSpacing.l),
        Row(
          children: [
            Expanded(
              child: OutlinedButton.icon(
                onPressed: _submittingCookie
                    ? null
                    : () async {
                        final clip = await Clipboard.getData('text/plain');
                        if (!mounted) return;
                        if (clip?.text != null &&
                            clip!.text!.trim().isNotEmpty) {
                          _cookieController.text = clip.text!.trim();
                        }
                      },
                icon: const Icon(Icons.content_paste_rounded),
                label: const Text('粘贴剪贴板'),
              ),
            ),
            const SizedBox(width: AppSpacing.m),
            Expanded(
              child: FilledButton(
                onPressed: _submittingCookie ? null : _submitCookie,
                child: _submittingCookie
                    ? const SizedBox(
                        width: 18,
                        height: 18,
                        child: CircularProgressIndicator(strokeWidth: 2),
                      )
                    : const Text('验证并登录'),
              ),
            ),
          ],
        ),
      ],
    );
  }
}
