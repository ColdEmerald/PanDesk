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

/// 基于 Android 原生 `PdfRenderer` 的零体积增量 PDF 实时预览页（含 5 页 LRU 防 OOM 与跳页）。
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
  static const int _maxCachedPages = 5;

  final ScrollController _scrollCtrl = ScrollController();
  final LinkedHashMap<int, String> _pageCache = LinkedHashMap<int, String>();
  final Set<int> _renderingPages = <int>{};

  bool _loading = true;
  String? _error;
  int? _sessionId;
  int _pageCount = 0;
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
    _scrollCtrl.dispose();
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
      setState(() {
        _sessionId = sid;
        _pageCount = count;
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
      _scrollCtrl.animateTo(
        (clamped - 1) * estPageHeight,
        duration: AppMotion.fast,
        curve: AppMotion.standard,
      ),
    );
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
      body: Stack(
        children: [
          _buildBody(tokens, textTheme),
          if (_pageCount > 0 && !_loading && _error == null)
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

    final estHeight = MediaQuery.sizeOf(context).width * 1.414;
    return InteractiveViewer(
      minScale: 1.0,
      maxScale: 4.0,
      child: NotificationListener<ScrollNotification>(
        onNotification: (n) {
          if (n is ScrollUpdateNotification && _pageCount > 0) {
            final est = estHeight + 12;
            final idx = ((_scrollCtrl.offset + est * 0.35) / est).floor() + 1;
            final clamped = idx.clamp(1, _pageCount);
            if (clamped != _currentPage) {
              setState(() => _currentPage = clamped);
            }
          }
          return false;
        },
        child: ListView.builder(
          controller: _scrollCtrl,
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
              if (_pdfTheme == _PdfTheme.sepia) {
                img = ColorFiltered(colorFilter: _sepiaFilter, child: img);
              } else if (_pdfTheme == _PdfTheme.darkInvert) {
                img = ColorFiltered(colorFilter: _darkInvertFilter, child: img);
              }
            }
            return Padding(
              padding: const EdgeInsets.only(bottom: AppSpacing.m),
              child: ClipRRect(
                borderRadius: AppRadius.borderS,
                child: Container(
                  constraints: BoxConstraints(minHeight: estHeight * 0.9),
                  color: _pdfTheme == _PdfTheme.darkInvert
                      ? const Color(0xFF121A24)
                      : _pdfTheme == _PdfTheme.sepia
                      ? const Color(0xFFF3E9D2)
                      : Colors.white,
                  child:
                      img ??
                      Center(
                        child: Text(
                          '正在渲染第 ${idx + 1} 页...',
                          style: textTheme.bodySmall?.copyWith(
                            color: _pdfTheme == _PdfTheme.darkInvert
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
