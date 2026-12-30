import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:webview_flutter/webview_flutter.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../core/formatters.dart';
import '../../../core/widgets/empty_state_view.dart';
import '../../../src/rust/api.dart' as rust_api;
import '../../../src/rust/dto.dart';

/// Office（DOCX / XLSX / XLS / ODS / PPTX）与 Markdown 实时预览页（Rust 核心解析 + CSP 安全 HTML）。
class DocumentPreviewPage extends StatefulWidget {
  const DocumentPreviewPage({
    super.key,
    required this.entry,
    required this.controller,
  });

  final FileEntryDto entry;
  final AppController controller;

  @override
  State<DocumentPreviewPage> createState() => _DocumentPreviewPageState();
}

class _DocumentPreviewPageState extends State<DocumentPreviewPage> {
  static const int _autoMaxBytes = 20 * 1024 * 1024;
  static const int _hardMaxBytes = 60 * 1024 * 1024;

  late final WebViewController _webCtrl;
  bool _loading = true;
  bool _needsConfirm = false;
  String? _error;
  String? _localPath;
  String? _previewToken;
  List<String> _sheets = const <String>[];
  int _activeSheet = 0;
  String? _notice;

  @override
  void dispose() {
    _releaseSession();
    super.dispose();
  }

  void _releaseSession() {
    final tok = _previewToken;
    _previewToken = null;
    if (tok != null && tok.isNotEmpty) {
      unawaited(rust_api.closeDocumentPreviewSession(token: tok));
    }
  }

  String get _ext {
    final name = widget.entry.name;
    final idx = name.lastIndexOf('.');
    if (idx < 0 || idx == name.length - 1) return '';
    return name.substring(idx + 1).toLowerCase();
  }

  @override
  void initState() {
    super.initState();
    _webCtrl = WebViewController()
      ..setJavaScriptMode(JavaScriptMode.unrestricted)
      ..setNavigationDelegate(
        NavigationDelegate(
          onNavigationRequest: (req) {
            if (req.url.startsWith('about:') ||
                req.url.startsWith('data:') ||
                req.url.startsWith('http://127.0.0.1:')) {
              return NavigationDecision.navigate;
            }
            return NavigationDecision.prevent;
          },
        ),
      );

    final size = widget.entry.sizeBytes.toInt();
    if (size > _hardMaxBytes) {
      _loading = false;
      _error = '文档超过 60 MB 在线预览上限，请下载后使用系统应用打开。';
    } else if (size > _autoMaxBytes) {
      _loading = false;
      _needsConfirm = true;
    } else {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        unawaited(_loadDocument(sheetIndex: 0));
      });
    }
  }

  Future<void> _loadDocument({required int sheetIndex}) async {
    final isDark = Theme.of(context).brightness == Brightness.dark;
    setState(() {
      _loading = true;
      _needsConfirm = false;
      _error = null;
    });
    try {
      final path =
          _localPath ??
          await rust_api.preparePreviewFile(
            remotePath: widget.entry.path,
            fileName: widget.entry.name,
            maxBytes: BigInt.from(_hardMaxBytes),
          );
      _localPath = path;
      final session = await rust_api.registerDocumentPreviewSession(
        localPath: path,
        ext: _ext,
        darkMode: isDark,
        sheetIndex: sheetIndex,
      );
      if (!mounted) {
        unawaited(rust_api.closeDocumentPreviewSession(token: session.token));
        return;
      }
      _releaseSession();
      _previewToken = session.token;
      await _webCtrl.loadRequest(Uri.parse(session.previewUrl));
      setState(() {
        _sheets = session.sheets;
        _activeSheet = sheetIndex;
        _notice = session.notice;
        _loading = false;
      });
    } catch (err) {
      if (!mounted) return;
      setState(() {
        _loading = false;
        _error = err.toString();
      });
    }
  }

  Future<void> _download() async {
    try {
      await widget.controller.enqueueDownload(widget.entry);
      if (!mounted) return;
      ScaffoldMessenger.of(
        context,
      ).showSnackBar(SnackBar(content: Text('已加入下载队列：${widget.entry.name}')));
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('下载失败：$err')));
    }
  }

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final textTheme = Theme.of(context).textTheme;

    return Scaffold(
      appBar: AppBar(
        title: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              widget.entry.name,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: textTheme.titleMedium,
            ),
            Text(
              '${_ext.toUpperCase()} · ${AppFormatters.formatBigBytes(widget.entry.sizeBytes)}',
              style: textTheme.labelSmall
                  ?.copyWith(color: tokens.textDim)
                  .tabular,
            ),
          ],
        ),
        actions: [
          IconButton(
            tooltip: '下载到本地',
            onPressed: _download,
            icon: const Icon(Icons.download_rounded),
          ),
        ],
      ),
      bottomNavigationBar: _sheets.length > 1
          ? Container(
              height: 48,
              decoration: BoxDecoration(
                color: tokens.panel,
                border: Border(top: BorderSide(color: tokens.borderSubtle)),
              ),
              child: SafeArea(
                top: false,
                child: ListView.separated(
                  scrollDirection: Axis.horizontal,
                  padding: const EdgeInsets.symmetric(
                    horizontal: AppSpacing.m,
                    vertical: AppSpacing.xs,
                  ),
                  itemCount: _sheets.length,
                  separatorBuilder: (_, _) =>
                      const SizedBox(width: AppSpacing.s),
                  itemBuilder: (_, idx) {
                    final selected = idx == _activeSheet;
                    return ChoiceChip(
                      label: Text(_sheets[idx]),
                      selected: selected,
                      showCheckmark: false,
                      selectedColor: tokens.accentSoftBg,
                      side: BorderSide(
                        color: selected
                            ? tokens.accentBorder
                            : tokens.borderSubtle,
                      ),
                      labelStyle: TextStyle(
                        color: selected ? tokens.accent : tokens.textSecondary,
                        fontWeight: selected
                            ? FontWeight.w600
                            : FontWeight.w400,
                      ),
                      onSelected: _loading
                          ? null
                          : (_) => unawaited(_loadDocument(sheetIndex: idx)),
                    );
                  },
                ),
              ),
            )
          : null,
      body: Column(
        children: [
          if (_notice != null)
            Container(
              width: double.infinity,
              padding: const EdgeInsets.symmetric(
                horizontal: AppSpacing.l,
                vertical: AppSpacing.s,
              ),
              color: tokens.warning.withValues(alpha: 0.14),
              child: Text(
                _notice!,
                style: textTheme.labelSmall?.copyWith(color: tokens.warning),
              ),
            ),
          Expanded(child: _buildBody(tokens, textTheme)),
        ],
      ),
    );
  }

  Widget _buildBody(AppTokens tokens, TextTheme textTheme) {
    if (_needsConfirm) {
      return EmptyStateView(
        icon: Icons.description_rounded,
        title: '文档体积较大',
        subtitle:
            '当前文件大小为 ${AppFormatters.formatBigBytes(widget.entry.sizeBytes)}，是否临时缓存并在线解析预览？',
        actionLabel: '继续在线预览',
        onAction: () => unawaited(_loadDocument(sheetIndex: 0)),
      );
    }
    if (_loading) {
      return Center(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            const CircularProgressIndicator(),
            const SizedBox(height: AppSpacing.m),
            Text(
              '正在解析文档排版...',
              style: textTheme.bodySmall?.copyWith(color: tokens.textSecondary),
            ),
          ],
        ),
      );
    }
    if (_error != null) {
      return EmptyStateView(
        icon: Icons.description_outlined,
        title: '无法在线预览此文档',
        subtitle: _error!,
        actionLabel: '下载到本地',
        onAction: _download,
      );
    }
    return WebViewWidget(controller: _webCtrl);
  }
}
