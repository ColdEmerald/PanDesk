import 'dart:async';
import 'dart:collection';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../core/formatters.dart';
import '../../../core/widgets/empty_state_view.dart';
import '../../../src/rust/api.dart' as rust_api;
import '../../../src/rust/dto.dart';
import 'widgets/zoomable_paged_document_view.dart';

class _RenderedRegionTile {
  const _RenderedRegionTile({
    required this.path,
    required this.rect,
    required this.cacheKey,
  });

  final String path;
  final Rect rect;
  final String cacheKey;
}

/// 基于 Android 原生 `PdfRenderer` 的零体积增量 PDF 实时预览页。
///
/// 采用 `ZoomablePagedDocumentView` 单相机虚拟化视口：彻底消除手势冲突，
/// 默认 `RENDER_MODE_FOR_PRINT` + 白底拍平防止遮挡块，并在放大 `>= 1.6x` 时叠加高清局部瓦片。
class PdfPreviewPage extends StatefulWidget {
  const PdfPreviewPage({
    super.key,
    required this.entry,
    required this.controller,
  });

  final FileEntryDto entry;
  final AppController controller;

  @override
  State<PdfPreviewPage> createState() => _PdfPreviewPageState();
}

enum _PdfTheme { white, sepia, darkInvert }

class _PdfPreviewPageState extends State<PdfPreviewPage> {
  static const MethodChannel _pdfChannel = MethodChannel('com.pandesk.app/pdf');
  static const int _autoPreviewMaxBytes = 30 * 1024 * 1024;
  static const int _hardPreviewMaxBytes = 150 * 1024 * 1024;
  static const int _maxCachedPages = 6;

  final ZoomableDocumentController _docCtrl = ZoomableDocumentController();
  final LinkedHashMap<int, String> _pageCache = LinkedHashMap<int, String>();
  final Set<int> _renderingPages = <int>{};
  final Map<int, _RenderedRegionTile> _tileCache = <int, _RenderedRegionTile>{};
  final Set<String> _renderingTileKeys = <String>{};

  bool _loading = true;
  String? _error;
  int? _sessionId;
  List<DocumentPageMeta> _pages = const <DocumentPageMeta>[];
  int _currentPage = 1;
  bool _needsConfirm = false;
  _PdfTheme _pdfTheme = _PdfTheme.white;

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

  int get _pageCount => _pages.length;

  @override
  void initState() {
    super.initState();
    final size = widget.entry.sizeBytes.toInt();
    if (size > _hardPreviewMaxBytes) {
      _loading = false;
      _error = '该 PDF 超过 150 MB 在线预览上限，请下载后使用系统阅读器打开。';
    } else if (size > _autoPreviewMaxBytes) {
      _loading = false;
      _needsConfirm = true;
    } else {
      unawaited(_openPdf());
    }
  }

  @override
  void dispose() {
    final sid = _sessionId;
    if (sid != null) {
      unawaited(
        _pdfChannel
            .invokeMethod<void>('closePdf', <String, dynamic>{'sessionId': sid})
            .catchError((_) {}),
      );
    }
    _pageCache.clear();
    _tileCache.clear();
    super.dispose();
  }

  Future<void> _openPdf() async {
    setState(() {
      _loading = true;
      _needsConfirm = false;
      _error = null;
    });
    try {
      final localPath = await rust_api.preparePreviewFile(
        remotePath: widget.entry.path,
        fileName: widget.entry.name,
        maxBytes: BigInt.from(_hardPreviewMaxBytes),
      );
      final meta = await _pdfChannel.invokeMapMethod<String, dynamic>(
        'openPdf',
        <String, dynamic>{'path': localPath},
      );
      if (!mounted) return;
      final sid = meta?['sessionId'] as int?;
      final count = meta?['pageCount'] as int? ?? 0;
      if (sid == null || count <= 0) {
        setState(() {
          _loading = false;
          _error = 'PDF 文件为空或无法解析页面';
        });
        return;
      }
      final rawPages = meta?['pages'] as List<dynamic>?;
      final parsedPages = List<DocumentPageMeta>.generate(count, (i) {
        double ratio = 1 / 1.414;
        if (rawPages != null && i < rawPages.length) {
          final entry = rawPages[i] as Map<dynamic, dynamic>?;
          final w = (entry?['width'] as num?)?.toDouble() ?? 0;
          final h = (entry?['height'] as num?)?.toDouble() ?? 0;
          if (w > 0 && h > 0) ratio = w / h;
        }
        return DocumentPageMeta(index: i, aspectRatio: ratio);
      });
      setState(() {
        _sessionId = sid;
        _pages = parsedPages;
        _currentPage = 1;
        _loading = false;
      });
      unawaited(_ensurePageRendered(0));
    } on PlatformException catch (e) {
      if (!mounted) return;
      setState(() {
        _loading = false;
        _error = e.message ?? '打开 PDF 失败';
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
    final sid = _sessionId;
    if (sid == null ||
        _pageCache.containsKey(pageIndex) ||
        _renderingPages.contains(pageIndex)) {
      return;
    }
    _renderingPages.add(pageIndex);
    try {
      final widthPx =
          (MediaQuery.sizeOf(context).width *
                  MediaQuery.devicePixelRatioOf(context) *
                  1.25)
              .round()
              .clamp(1080, 1800);
      final meta = await _pdfChannel.invokeMapMethod<String, dynamic>(
        'renderPage',
        <String, dynamic>{
          'sessionId': sid,
          'pageIndex': pageIndex,
          'maxWidth': widthPx,
          'renderMode': 'print',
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
          _tileCache.remove(oldestKey);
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

  Future<void> _ensureTileRendered(HighResTileRequest req) async {
    final sid = _sessionId;
    if (sid == null) return;
    final key = req.cacheKey;
    if (_tileCache[req.pageIndex]?.cacheKey == key ||
        _renderingTileKeys.contains(key)) {
      return;
    }
    _renderingTileKeys.add(key);
    try {
      final meta = await _pdfChannel.invokeMapMethod<String, dynamic>(
        'renderRegion',
        <String, dynamic>{
          'sessionId': sid,
          'pageIndex': req.pageIndex,
          'u0': req.normalizedRect.left,
          'v0': req.normalizedRect.top,
          'u1': req.normalizedRect.right,
          'v1': req.normalizedRect.bottom,
          'targetTileWidth': req.targetPixelWidth,
          'renderMode': 'print',
        },
      );
      final path = meta?['path'] as String?;
      if (!mounted || path == null || path.isEmpty) return;
      final old = _tileCache[req.pageIndex];
      if (old != null && old.path != path) {
        unawaited(FileImage(File(old.path)).evict());
      }
      setState(() {
        _tileCache[req.pageIndex] = _RenderedRegionTile(
          path: path,
          rect: Rect.fromLTRB(
            (meta?['u0'] as num?)?.toDouble() ?? req.normalizedRect.left,
            (meta?['v0'] as num?)?.toDouble() ?? req.normalizedRect.top,
            (meta?['u1'] as num?)?.toDouble() ?? req.normalizedRect.right,
            (meta?['v1'] as num?)?.toDouble() ?? req.normalizedRect.bottom,
          ),
          cacheKey: key,
        );
      });
    } catch (_) {
      // 忽略快速缩放时的瞬态瓦片错误
    } finally {
      _renderingTileKeys.remove(key);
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
    _docCtrl.jumpToPage(clamped - 1);
    setState(() => _currentPage = clamped);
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

  Widget _applyThemeFilter(Widget child) {
    if (_pdfTheme == _PdfTheme.sepia) {
      return ColorFiltered(colorFilter: _sepiaFilter, child: child);
    }
    if (_pdfTheme == _PdfTheme.darkInvert) {
      return ColorFiltered(colorFilter: _darkInvertFilter, child: child);
    }
    return child;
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
              _pageCount > 0
                  ? '共 $_pageCount 页 · ${AppFormatters.formatBigBytes(widget.entry.sizeBytes)}'
                  : AppFormatters.formatBigBytes(widget.entry.sizeBytes),
              style: textTheme.labelSmall
                  ?.copyWith(color: tokens.textDim)
                  .tabular,
            ),
          ],
        ),
        actions: [
          PopupMenuButton<_PdfTheme>(
            tooltip: '阅读主题',
            icon: const Icon(Icons.brightness_6_rounded),
            onSelected: (t) => setState(() => _pdfTheme = t),
            itemBuilder: (_) => const <PopupMenuEntry<_PdfTheme>>[
              PopupMenuItem<_PdfTheme>(
                value: _PdfTheme.white,
                child: Text('白纸模式'),
              ),
              PopupMenuItem<_PdfTheme>(
                value: _PdfTheme.sepia,
                child: Text('护眼羊皮纸'),
              ),
              PopupMenuItem<_PdfTheme>(
                value: _PdfTheme.darkInvert,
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
      body: _buildBody(tokens, textTheme),
    );
  }

  Widget _buildBody(AppTokens tokens, TextTheme textTheme) {
    if (_needsConfirm) {
      return EmptyStateView(
        icon: Icons.picture_as_pdf_rounded,
        title: 'PDF 文件较大',
        subtitle:
            '当前文件大小为 ${AppFormatters.formatBigBytes(widget.entry.sizeBytes)}，在线预览将临时缓存至本机，是否继续加载？',
        actionLabel: '继续在线预览',
        onAction: _openPdf,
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
              '正在加载 PDF 预览...',
              style: textTheme.bodySmall?.copyWith(color: tokens.textSecondary),
            ),
          ],
        ),
      );
    }
    if (_error != null) {
      return EmptyStateView(
        icon: Icons.picture_as_pdf_outlined,
        title: '无法在线预览 PDF',
        subtitle: _error!,
        actionLabel: '下载到本地',
        onAction: _download,
      );
    }

    return ZoomablePagedDocumentView(
      controller: _docCtrl,
      pages: _pages,
      onCurrentPageChanged: (idx) {
        if (mounted) setState(() => _currentPage = idx + 1);
      },
      onTapPageIndicator: _promptJumpPage,
      pageBuilder: (_, idx, logicalSize, tileReq) {
        final pagePath = _pageCache[idx];
        if (pagePath == null) {
          unawaited(_ensurePageRendered(idx));
        }
        if (tileReq != null) {
          unawaited(_ensureTileRendered(tileReq));
        }
        final tile = tileReq != null ? _tileCache[idx] : null;
        final bg = _pdfTheme == _PdfTheme.darkInvert
            ? const Color(0xFF121A24)
            : _pdfTheme == _PdfTheme.sepia
            ? const Color(0xFFF3E9D2)
            : Colors.white;
        return ClipRRect(
          borderRadius: AppRadius.borderS,
          child: Container(
            color: bg,
            child: pagePath == null
                ? Center(
                    child: Text(
                      '正在渲染第 ${idx + 1} 页...',
                      style: textTheme.bodySmall?.copyWith(
                        color: _pdfTheme == _PdfTheme.darkInvert
                            ? Colors.white60
                            : Colors.black54,
                      ),
                    ),
                  )
                : _applyThemeFilter(
                    Stack(
                      fit: StackFit.expand,
                      children: [
                        Image.file(
                          File(pagePath),
                          fit: BoxFit.fill,
                          gaplessPlayback: true,
                        ),
                        if (tile != null)
                          Positioned(
                            left: tile.rect.left * logicalSize.width,
                            top: tile.rect.top * logicalSize.height,
                            width: tile.rect.width * logicalSize.width,
                            height: tile.rect.height * logicalSize.height,
                            child: Image.file(
                              File(tile.path),
                              fit: BoxFit.fill,
                              gaplessPlayback: true,
                            ),
                          ),
                      ],
                    ),
                  ),
          ),
        );
      },
    );
  }
}
