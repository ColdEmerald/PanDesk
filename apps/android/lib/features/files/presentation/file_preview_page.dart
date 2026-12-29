import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../core/formatters.dart';
import '../../../core/widgets/empty_state_view.dart';
import '../../../src/rust/api.dart' as rust_api;
import '../../../src/rust/dto.dart';

/// 移动端在线文件预览页（图片双击缩放 / 单击沉浸 / 同目录左右切图、文本复制与换行切换）。
class FilePreviewPage extends StatefulWidget {
  const FilePreviewPage({
    super.key,
    required this.entry,
    required this.controller,
    this.siblingImages,
    this.initialIndex = 0,
  });

  final FileEntryDto entry;
  final AppController controller;

  /// 同目录图片列表（非空时支持左右滑动切换上一张/下一张）。
  final List<FileEntryDto>? siblingImages;

  /// 初始图片下标。
  final int initialIndex;

  @override
  State<FilePreviewPage> createState() => _FilePreviewPageState();
}

class _FilePreviewPageState extends State<FilePreviewPage> {
  late final List<FileEntryDto> _gallery;
  late int _currentIndex;
  late final PageController _pageController;

  bool _immersive = false;
  bool _pageLocked = false;
  bool _wrapText = true;
  bool _copied = false;
  Timer? _copiedTimer;

  bool _loading = true;
  bool _loadingOriginal = false;
  final Map<String, FilePreviewDto> _cache = <String, FilePreviewDto>{};
  String? _error;

  FileEntryDto get _currentEntry => _gallery[_currentIndex];
  FilePreviewDto? get _currentPreview => _cache[_currentEntry.path];

  @override
  void initState() {
    super.initState();
    final imgs = widget.siblingImages;
    if (imgs != null && imgs.isNotEmpty) {
      _gallery = imgs;
      _currentIndex = widget.initialIndex.clamp(0, imgs.length - 1);
    } else {
      _gallery = <FileEntryDto>[widget.entry];
      _currentIndex = 0;
    }
    _pageController = PageController(initialPage: _currentIndex);
    unawaited(_loadPreview(_currentEntry, originalImage: false));
  }

  @override
  void dispose() {
    _copiedTimer?.cancel();
    _pageController.dispose();
    super.dispose();
  }

  Future<void> _loadPreview(
    FileEntryDto entry, {
    required bool originalImage,
  }) async {
    if (!originalImage && _cache.containsKey(entry.path)) {
      setState(() {
        _loading = false;
        _error = null;
      });
      return;
    }
    setState(() {
      if (originalImage) {
        _loadingOriginal = true;
      } else {
        _loading = true;
      }
      _error = null;
    });
    try {
      final res = await rust_api.previewFile(
        entry: entry,
        originalImage: originalImage,
      );
      if (!mounted) return;
      setState(() {
        _cache[entry.path] = res;
        if (entry.path == _currentEntry.path) {
          _loading = false;
          _loadingOriginal = false;
        }
      });
    } catch (err) {
      if (!mounted) return;
      setState(() {
        if (entry.path == _currentEntry.path) {
          _error = err.toString();
          _loading = false;
          _loadingOriginal = false;
        }
      });
    }
  }

  Future<void> _enqueueDownload() async {
    try {
      await widget.controller.enqueueDownload(_currentEntry);
      if (!mounted) return;
      HapticFeedback.lightImpact();
      ScaffoldMessenger.of(
        context,
      ).showSnackBar(SnackBar(content: Text('已加入下载队列：${_currentEntry.name}')));
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('下载入队失败：$err')));
    }
  }

  Future<void> _copyText(String text) async {
    await Clipboard.setData(ClipboardData(text: text));
    if (!mounted) return;
    HapticFeedback.selectionClick();
    _copiedTimer?.cancel();
    setState(() => _copied = true);
    ScaffoldMessenger.of(context)
        .showSnackBar(const SnackBar(content: Text('已复制全部预览文本')));
    _copiedTimer = Timer(const Duration(milliseconds: 1500), () {
      if (mounted) setState(() => _copied = false);
    });
  }

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final textTheme = Theme.of(context).textTheme;
    final preview = _currentPreview;
    final isImageGallery =
        widget.siblingImages != null && widget.siblingImages!.isNotEmpty;
    final isText =
        preview != null &&
        (preview.kind == 'text' || preview.kind == 'archive') &&
        preview.textContent != null;

    final subtitle = isImageGallery && _gallery.length > 1
        ? '${_currentIndex + 1} / ${_gallery.length} · ${AppFormatters.formatBigBytes(_currentEntry.sizeBytes)}'
        : AppFormatters.formatBigBytes(_currentEntry.sizeBytes);

    final topBar = AppBar(
      backgroundColor: isImageGallery
          ? Colors.black.withValues(alpha: 0.55)
          : tokens.canvas,
      title: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            _currentEntry.name,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: textTheme.titleMedium?.copyWith(
              color: isImageGallery ? Colors.white : tokens.textPrimary,
            ),
          ),
          Text(
            subtitle,
            style: textTheme.labelSmall
                ?.copyWith(
                  color: isImageGallery ? Colors.white70 : tokens.textDim,
                )
                .tabular,
          ),
        ],
      ),
      iconTheme: isImageGallery
          ? const IconThemeData(color: Colors.white)
          : null,
      actions: [
        if (preview != null && preview.kind == 'image' && preview.isThumbnail)
          TextButton(
            onPressed: _loadingOriginal
                ? null
                : () => _loadPreview(_currentEntry, originalImage: true),
            child: _loadingOriginal
                ? const SizedBox(
                    width: 16,
                    height: 16,
                    child: CircularProgressIndicator(strokeWidth: 2),
                  )
                : const Text('原图'),
          ),
        if (isText) ...[
          IconButton(
            tooltip: _wrapText ? '切换横向滚动' : '切换自动换行',
            icon: Icon(
              _wrapText ? Icons.wrap_text_rounded : Icons.segment_rounded,
            ),
            onPressed: () => setState(() => _wrapText = !_wrapText),
          ),
          IconButton(
            tooltip: '复制全部文本',
            icon: Icon(
              _copied ? Icons.check_rounded : Icons.copy_rounded,
              color: _copied ? tokens.success : null,
            ),
            onPressed: () => unawaited(_copyText(preview.textContent!)),
          ),
        ],
        IconButton(
          tooltip: '下载到本地',
          onPressed: _enqueueDownload,
          icon: const Icon(Icons.download_rounded),
        ),
      ],
    );

    if (isImageGallery) {
      return Scaffold(
        backgroundColor: Colors.black,
        body: Stack(
          children: [
            PageView.builder(
              controller: _pageController,
              physics: _pageLocked
                  ? const NeverScrollableScrollPhysics()
                  : const PageScrollPhysics(),
              itemCount: _gallery.length,
              onPageChanged: (idx) {
                setState(() {
                  _currentIndex = idx;
                  _pageLocked = false;
                });
                unawaited(_loadPreview(_gallery[idx], originalImage: false));
              },
              itemBuilder: (_, idx) {
                final item = _gallery[idx];
                final cached = _cache[item.path];
                if (cached != null &&
                    cached.kind == 'image' &&
                    cached.imageBytes.isNotEmpty) {
                  return _ZoomableImage(
                    bytes: cached.imageBytes,
                    onTap: () => setState(() => _immersive = !_immersive),
                    onZoomChanged: (zoomed) {
                      if (_pageLocked != zoomed) {
                        setState(() => _pageLocked = zoomed);
                      }
                    },
                  );
                }
                if (idx == _currentIndex && _error != null) {
                  return EmptyStateView(
                    icon: Icons.error_outline_rounded,
                    title: '无法加载预览',
                    subtitle: _error!,
                    actionLabel: '重试',
                    onAction: () => _loadPreview(item, originalImage: false),
                  );
                }
                return const Center(
                  child: CircularProgressIndicator(color: Colors.white),
                );
              },
            ),
            Positioned(
              top: 0,
              left: 0,
              right: 0,
              child: IgnorePointer(
                ignoring: _immersive,
                child: AnimatedOpacity(
                  opacity: _immersive ? 0.0 : 1.0,
                  duration: AppMotion.resolveDuration(context, AppMotion.fast),
                  child: DecoratedBox(
                    decoration: BoxDecoration(
                      gradient: LinearGradient(
                        begin: Alignment.topCenter,
                        end: Alignment.bottomCenter,
                        colors: <Color>[
                          Colors.black.withValues(alpha: 0.72),
                          Colors.transparent,
                        ],
                      ),
                    ),
                    child: topBar,
                  ),
                ),
              ),
            ),
          ],
        ),
      );
    }

    return Scaffold(
      appBar: topBar,
      body: SafeArea(child: _buildNonGalleryBody(tokens, textTheme)),
    );
  }

  Widget _buildNonGalleryBody(AppTokens tokens, TextTheme textTheme) {
    if (_loading) {
      return const Center(child: CircularProgressIndicator());
    }
    if (_error != null) {
      return EmptyStateView(
        icon: Icons.error_outline_rounded,
        title: '无法加载预览',
        subtitle: _error!,
        actionLabel: '重试',
        onAction: () => _loadPreview(_currentEntry, originalImage: false),
      );
    }
    final preview = _currentPreview;
    if (preview == null) {
      return const EmptyStateView(
        icon: Icons.visibility_off_rounded,
        title: '暂无预览内容',
        subtitle: '可直接点击右上角按钮下载到本地查看。',
      );
    }

    if ((preview.kind == 'text' || preview.kind == 'archive') &&
        preview.textContent != null) {
      final textWidget = SelectableText(
        preview.textContent!,
        style: textTheme.bodySmall?.copyWith(
          fontFamily: 'monospace',
          color: tokens.textPrimary,
          height: 1.55,
        ),
      );
      return SingleChildScrollView(
        padding: const EdgeInsets.all(AppSpacing.l),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (preview.truncated)
              Padding(
                padding: const EdgeInsets.only(bottom: AppSpacing.m),
                child: Text(
                  '仅展示头部片段预览，完整内容请下载后查看。',
                  style: textTheme.labelSmall?.copyWith(color: tokens.warning),
                ),
              ),
            Container(
              padding: const EdgeInsets.all(AppSpacing.l),
              decoration: BoxDecoration(
                color: tokens.surface,
                borderRadius: AppRadius.borderL,
                border: Border.all(color: tokens.borderSubtle),
              ),
              child: _wrapText
                  ? textWidget
                  : SingleChildScrollView(
                      scrollDirection: Axis.horizontal,
                      child: textWidget,
                    ),
            ),
          ],
        ),
      );
    }

    return EmptyStateView(
      icon: Icons.insert_drive_file_rounded,
      title: '暂不支持在线预览此格式',
      subtitle: preview.message ?? '您可以将其加入多线程下载队列保存至本机。',
      actionLabel: '下载到本地',
      onAction: _enqueueDownload,
    );
  }
}

/// 支持双指缩放与双击落点平滑放缩（1.0x ↔ 2.5x）的图片查看器。
class _ZoomableImage extends StatefulWidget {
  const _ZoomableImage({
    required this.bytes,
    required this.onTap,
    required this.onZoomChanged,
  });

  final Uint8List bytes;
  final VoidCallback onTap;
  final ValueChanged<bool> onZoomChanged;

  @override
  State<_ZoomableImage> createState() => _ZoomableImageState();
}

class _ZoomableImageState extends State<_ZoomableImage>
    with SingleTickerProviderStateMixin {
  final TransformationController _transformCtrl = TransformationController();
  late final AnimationController _animCtrl;
  Animation<Matrix4>? _matrixAnim;
  Offset _doubleTapPosition = Offset.zero;

  @override
  void initState() {
    super.initState();
    _animCtrl =
        AnimationController(
          vsync: this,
          duration: const Duration(milliseconds: 200),
        )..addListener(() {
          final anim = _matrixAnim;
          if (anim != null) {
            _transformCtrl.value = anim.value;
            widget.onZoomChanged(_currentScale > 1.02);
          }
        });
    _transformCtrl.addListener(() {
      widget.onZoomChanged(_currentScale > 1.02);
    });
  }

  @override
  void dispose() {
    _animCtrl.dispose();
    _transformCtrl.dispose();
    super.dispose();
  }

  double get _currentScale => _transformCtrl.value.getMaxScaleOnAxis();

  void _handleDoubleTap() {
    final target = _currentScale > 1.05
        ? Matrix4.identity()
        : (Matrix4.identity()
            ..translateByDouble(
              -_doubleTapPosition.dx * 1.5,
              -_doubleTapPosition.dy * 1.5,
              0,
              1,
            )
            ..scaleByDouble(2.5, 2.5, 1, 1));
    _matrixAnim = Matrix4Tween(
      begin: _transformCtrl.value,
      end: target,
    ).animate(CurvedAnimation(parent: _animCtrl, curve: Curves.easeOutCubic));
    unawaited(_animCtrl.forward(from: 0));
  }

  @override
  Widget build(BuildContext context) {
    return GestureDetector(
      onTap: widget.onTap,
      onDoubleTapDown: (details) => _doubleTapPosition = details.localPosition,
      onDoubleTap: _handleDoubleTap,
      child: InteractiveViewer(
        transformationController: _transformCtrl,
        minScale: 1.0,
        maxScale: 4.0,
        child: Center(
          child: Image.memory(
            widget.bytes,
            fit: BoxFit.contain,
            gaplessPlayback: true,
          ),
        ),
      ),
    );
  }
}
