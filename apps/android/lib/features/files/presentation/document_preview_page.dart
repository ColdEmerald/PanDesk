import 'dart:async';
import 'dart:collection';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:webview_flutter/webview_flutter.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../core/formatters.dart';
import '../../../core/widgets/empty_state_view.dart';
import '../../../src/rust/api.dart' as rust_api;
import '../../../src/rust/dto.dart';

enum _DocPdfTheme { white, sepia, darkInvert }

/// Office（DOC / DOCX / XLSX / XLS / ODS / PPT / PPTX）与 Markdown / 代码实时预览页。
///
/// 对 Word / PPT 默认优先接入百度云端原版 PDF 渲染（100% 还原公式、表格与分页），
/// 并支持一键切换至本地安全 HTML「重排阅读」（小屏调字号、页内搜索、复制文字）；
/// 云端不可用时自动无感降级至本地重排引擎。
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
  static const MethodChannel _pdfChannel = MethodChannel('com.pandesk.app/pdf');
  static const Set<String> _cloudPdfExts = <String>{
    'doc',
    'docx',
    'ppt',
    'pptx',
  };
  static const int _autoMaxBytes = 20 * 1024 * 1024;
  static const int _hardMaxBytes = 60 * 1024 * 1024;
  static const int _maxCachedPages = 5;

  static const ColorFilter _sepiaFilter = ColorFilter.matrix(<double>[
    0.96,
    0.0,
    0.0,
    0.0,
    8,
    0.0,
    0.92,
    0.0,
    0.0,
    4,
    0.0,
    0.0,
    0.80,
    0.0,
    -8,
    0.0,
    0.0,
    0.0,
    1.0,
    0.0,
  ]);
  static const ColorFilter _darkInvertFilter = ColorFilter.matrix(<double>[
    -0.88,
    0.0,
    0.0,
    0.0,
    232,
    0.0,
    -0.86,
    0.0,
    0.0,
    236,
    0.0,
    0.0,
    -0.82,
    0.0,
    244,
    0.0,
    0.0,
    0.0,
    1.0,
    0.0,
  ]);

  late final WebViewController _webCtrl;
  final ScrollController _pdfScrollCtrl = ScrollController();
  final LinkedHashMap<int, String> _pageCache = LinkedHashMap<int, String>();
  final Set<int> _renderingPages = <int>{};

  bool _loading = true;
  bool _needsConfirm = false;
  String? _error;

  // 本地重排模式状态
  String? _localPath;
  String? _previewToken;
  List<String> _sheets = const <String>[];
  int _activeSheet = 0;
  String? _notice;

  // 原版排版（云端 PDF）模式状态
  bool _useCloudPdf = false;
  bool _cloudPdfUnavailable = false;
  String? _cloudPdfPath;
  int? _pdfSessionId;
  int _pageCount = 0;
  int _currentPage = 1;
  _DocPdfTheme _pdfTheme = _DocPdfTheme.white;

  String get _ext {
    final name = widget.entry.name;
    final idx = name.lastIndexOf('.');
    if (idx < 0 || idx == name.length - 1) return '';
    return name.substring(idx + 1).toLowerCase();
  }

  bool get _supportsCloudPdf => _cloudPdfExts.contains(_ext);

  @override
  void initState() {
    super.initState();
    _useCloudPdf = _supportsCloudPdf;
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
        unawaited(_loadEntry());
      });
    }
  }

  @override
  void dispose() {
    _releaseHtmlSession();
    _releasePdfSession();
    _pdfScrollCtrl.dispose();
    super.dispose();
  }

  void _releaseHtmlSession() {
    final tok = _previewToken;
    _previewToken = null;
    if (tok != null && tok.isNotEmpty) {
      unawaited(rust_api.closeDocumentPreviewSession(token: tok));
    }
  }

  void _releasePdfSession() {
    final sid = _pdfSessionId;
    _pdfSessionId = null;
    if (sid != null) {
      unawaited(
        _pdfChannel
            .invokeMethod<void>('closePdf', <String, dynamic>{'sessionId': sid})
            .catchError((_) {}),
      );
    }
    _pageCache.clear();
    _renderingPages.clear();
  }

  Future<void> _loadEntry() async {
    if (_useCloudPdf) {
      await _loadCloudPdf();
    } else {
      await _loadDocument(sheetIndex: _activeSheet);
    }
  }

  Future<void> _loadCloudPdf() async {
    setState(() {
      _loading = true;
      _needsConfirm = false;
      _error = null;
      _notice = null;
    });
    try {
      final pdfPath =
          _cloudPdfPath ??
          await rust_api.prepareCloudPdfPreview(
            remotePath: widget.entry.path,
            fileName: widget.entry.name,
            maxBytes: BigInt.from(_hardMaxBytes),
          );
      if (!mounted) return;
      if (pdfPath == null || pdfPath.isEmpty) {
        // 云端原版转码不可用时自动无感降级到本地重排引擎。
        _cloudPdfUnavailable = true;
        _useCloudPdf = false;
        await _loadDocument(sheetIndex: 0);
        return;
      }
      _cloudPdfPath = pdfPath;
      if (_pdfSessionId == null) {
        final meta = await _pdfChannel.invokeMapMethod<String, dynamic>(
          'openPdf',
          <String, dynamic>{'path': pdfPath},
        );
        if (!mounted) return;
        final sid = meta?['sessionId'] as int?;
        final count = meta?['pageCount'] as int? ?? 0;
        if (sid == null || count <= 0) {
          _cloudPdfUnavailable = true;
          _useCloudPdf = false;
          await _loadDocument(sheetIndex: 0);
          return;
        }
        _pdfSessionId = sid;
        _pageCount = count;
        _currentPage = 1;
      }
      setState(() {
        _useCloudPdf = true;
        _loading = false;
      });
      unawaited(_ensurePageRendered(0));
    } catch (_) {
      if (!mounted) return;
      _cloudPdfUnavailable = true;
      _useCloudPdf = false;
      await _loadDocument(sheetIndex: 0);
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
      _releaseHtmlSession();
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

  Future<void> _ensurePageRendered(int pageIndex) async {
    final sid = _pdfSessionId;
    if (sid == null ||
        _pageCache.containsKey(pageIndex) ||
        _renderingPages.contains(pageIndex)) {
      return;
    }
    _renderingPages.add(pageIndex);
    try {
      final widthPx =
          (MediaQuery.sizeOf(context).width *
                  MediaQuery.devicePixelRatioOf(context))
              .round()
              .clamp(640, 1440);
      final meta = await _pdfChannel.invokeMapMethod<String, dynamic>(
        'renderPage',
        <String, dynamic>{
          'sessionId': sid,
          'pageIndex': pageIndex,
          'maxWidth': widthPx,
        },
      );
      final filePath = meta?['path'] as String?;
      if (!mounted || filePath == null || filePath.isEmpty) return;
      setState(() {
        _pageCache.remove(pageIndex);
        _pageCache[pageIndex] = filePath;
        while (_pageCache.length > _maxCachedPages) {
          final oldestKey = _pageCache.keys.first;
          final oldestPath = _pageCache.remove(oldestKey);
          if (oldestPath != null) {
            unawaited(FileImage(File(oldestPath)).evict());
          }
        }
      });
    } catch (_) {
      // 忽略快速滚动时的已关闭会话渲染异常
    } finally {
      _renderingPages.remove(pageIndex);
    }
  }

  Future<void> _promptJumpPage() async {
    final ctrl = TextEditingController(text: '$_currentPage');
    final target = await showDialog<int>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('跳转到指定页'),
        content: TextField(
          controller: ctrl,
          keyboardType: TextInputType.number,
          autofocus: true,
          decoration: InputDecoration(hintText: '输入 1 ~ $_pageCount'),
          onSubmitted: (v) => Navigator.of(ctx).pop(int.tryParse(v.trim())),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () =>
                Navigator.of(ctx).pop(int.tryParse(ctrl.text.trim())),
            child: const Text('跳转'),
          ),
        ],
      ),
    );
    ctrl.dispose();
    if (target == null || !mounted || _pageCount <= 0) return;
    final clamped = target.clamp(1, _pageCount);
    final estPageHeight = MediaQuery.sizeOf(context).width * 1.414 + 12;
    unawaited(
      _pdfScrollCtrl.animateTo(
        (clamped - 1) * estPageHeight,
        duration: AppMotion.fast,
        curve: AppMotion.standard,
      ),
    );
    setState(() => _currentPage = clamped);
  }

  void _togglePreviewMode() {
    if (_loading) return;
    final nextCloud = !_useCloudPdf;
    setState(() => _useCloudPdf = nextCloud);
    if (nextCloud) {
      unawaited(_loadCloudPdf());
    } else {
      unawaited(_loadDocument(sheetIndex: _activeSheet));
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
    final subtitle = _useCloudPdf && _pageCount > 0
        ? '原版排版 · 共 $_pageCount 页 · ${AppFormatters.formatBigBytes(widget.entry.sizeBytes)}'
        : '${_ext.toUpperCase()} · ${_useCloudPdf ? '原版排版' : '重排阅读'} · ${AppFormatters.formatBigBytes(widget.entry.sizeBytes)}';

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
              subtitle,
              style: textTheme.labelSmall
                  ?.copyWith(color: tokens.textDim)
                  .tabular,
            ),
          ],
        ),
        actions: [
          if (_supportsCloudPdf && !_cloudPdfUnavailable && !_needsConfirm)
            TextButton(
              onPressed: _loading ? null : _togglePreviewMode,
              child: Text(
                _useCloudPdf ? '重排' : '原版',
                style: textTheme.labelMedium?.copyWith(
                  color: tokens.accent,
                  fontWeight: FontWeight.w600,
                ),
              ),
            ),
          if (_useCloudPdf && _pageCount > 0)
            PopupMenuButton<_DocPdfTheme>(
              tooltip: '阅读主题',
              icon: const Icon(Icons.brightness_6_rounded),
              onSelected: (t) => setState(() => _pdfTheme = t),
              itemBuilder: (_) => const <PopupMenuEntry<_DocPdfTheme>>[
                PopupMenuItem<_DocPdfTheme>(
                  value: _DocPdfTheme.white,
                  child: Text('白纸模式'),
                ),
                PopupMenuItem<_DocPdfTheme>(
                  value: _DocPdfTheme.sepia,
                  child: Text('护眼羊皮纸'),
                ),
                PopupMenuItem<_DocPdfTheme>(
                  value: _DocPdfTheme.darkInvert,
                  child: Text('深池暗色反色'),
                ),
              ],
            ),
          IconButton(
            tooltip: '下载到本地',
            onPressed: _download,
            icon: const Icon(Icons.download_rounded),
          ),
        ],
      ),
      bottomNavigationBar: !_useCloudPdf && _sheets.length > 1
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
      body: Stack(
        children: [
          Column(
            children: [
              if (!_useCloudPdf && _notice != null)
                Container(
                  width: double.infinity,
                  padding: const EdgeInsets.symmetric(
                    horizontal: AppSpacing.l,
                    vertical: AppSpacing.s,
                  ),
                  color: tokens.warning.withValues(alpha: 0.14),
                  child: Text(
                    _notice!,
                    style: textTheme.labelSmall?.copyWith(
                      color: tokens.warning,
                    ),
                  ),
                ),
              Expanded(child: _buildBody(tokens, textTheme)),
            ],
          ),
          if (_useCloudPdf && _pageCount > 0 && !_loading && _error == null)
            Positioned(
              right: AppSpacing.l,
              bottom: AppSpacing.l,
              child: SafeArea(
                child: Material(
                  color: tokens.overlay.withValues(alpha: 0.92),
                  shape: StadiumBorder(side: BorderSide(color: tokens.border)),
                  child: InkWell(
                    customBorder: const StadiumBorder(),
                    onTap: _promptJumpPage,
                    child: Padding(
                      padding: const EdgeInsets.symmetric(
                        horizontal: AppSpacing.m,
                        vertical: AppSpacing.s,
                      ),
                      child: Text(
                        '$_currentPage / $_pageCount',
                        style: textTheme.labelSmall
                            ?.copyWith(
                              color: tokens.textPrimary,
                              fontWeight: FontWeight.w600,
                            )
                            .tabular,
                      ),
                    ),
                  ),
                ),
              ),
            ),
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
        onAction: () => unawaited(_loadEntry()),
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
              _useCloudPdf ? '正在加载原版排版预览...' : '正在解析文档排版...',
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
    if (_useCloudPdf) {
      return _buildCloudPdfBody(textTheme);
    }
    return WebViewWidget(controller: _webCtrl);
  }

  Widget _buildCloudPdfBody(TextTheme textTheme) {
    final estHeight = MediaQuery.sizeOf(context).width * 1.414;
    return InteractiveViewer(
      minScale: 1.0,
      maxScale: 4.0,
      child: NotificationListener<ScrollNotification>(
        onNotification: (n) {
          if (n is ScrollUpdateNotification && _pageCount > 0) {
            final est = estHeight + 12;
            final idx =
                ((_pdfScrollCtrl.offset + est * 0.35) / est).floor() + 1;
            final clamped = idx.clamp(1, _pageCount);
            if (clamped != _currentPage) {
              setState(() => _currentPage = clamped);
            }
          }
          return false;
        },
        child: ListView.builder(
          controller: _pdfScrollCtrl,
          padding: const EdgeInsets.fromLTRB(
            AppSpacing.s,
            AppSpacing.s,
            AppSpacing.s,
            AppSpacing.xxxl,
          ),
          itemCount: _pageCount,
          itemBuilder: (_, idx) {
            final pagePath = _pageCache[idx];
            if (pagePath == null) {
              unawaited(_ensurePageRendered(idx));
            }
            Widget? img;
            if (pagePath != null) {
              img = Image.file(
                File(pagePath),
                fit: BoxFit.fitWidth,
                gaplessPlayback: true,
              );
              if (_pdfTheme == _DocPdfTheme.sepia) {
                img = ColorFiltered(colorFilter: _sepiaFilter, child: img);
              } else if (_pdfTheme == _DocPdfTheme.darkInvert) {
                img = ColorFiltered(colorFilter: _darkInvertFilter, child: img);
              }
            }
            return Padding(
              padding: const EdgeInsets.only(bottom: AppSpacing.m),
              child: ClipRRect(
                borderRadius: AppRadius.borderS,
                child: Container(
                  constraints: BoxConstraints(minHeight: estHeight * 0.9),
                  color: _pdfTheme == _DocPdfTheme.darkInvert
                      ? const Color(0xFF121A24)
                      : _pdfTheme == _DocPdfTheme.sepia
                      ? const Color(0xFFF3E9D2)
                      : Colors.white,
                  child:
                      img ??
                      Center(
                        child: Text(
                          '正在渲染第 ${idx + 1} 页...',
                          style: textTheme.bodySmall?.copyWith(
                            color: _pdfTheme == _DocPdfTheme.darkInvert
                                ? Colors.white60
                                : Colors.black54,
                          ),
                        ),
                      ),
                ),
              ),
            );
          },
        ),
      ),
    );
  }
}
