import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' show lerpDouble;

import 'package:flutter/gestures.dart';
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
              pageSnapping: true,
              // 屏蔽 PageView 自身手势抢夺，由 _ZoomableImage 统一接管多指防误翻与边缘溢出续滑切图
              physics: const NeverScrollableScrollPhysics(
                parent: BouncingScrollPhysics(),
              ),
              itemCount: _gallery.length,
              onPageChanged: (idx) {
                setState(() => _currentIndex = idx);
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
                    pageController: _pageController,
                    onTap: () => setState(() => _immersive = !_immersive),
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

/// 按 `BoxFit.contain` 实际绘制矩形计算的精确边界 Clamp 函数（杜绝双击边缘推出黑屏）。
Offset clampGalleryImageTranslation({
  required double tx,
  required double ty,
  required double scale,
  required Size viewportSize,
  required Size? imageNaturalSize,
}) {
  if (imageNaturalSize == null ||
      imageNaturalSize.width <= 0 ||
      imageNaturalSize.height <= 0 ||
      viewportSize.width <= 0 ||
      viewportSize.height <= 0) {
    final double cx = viewportSize.width * (1 - scale) * 0.5;
    final double cy = viewportSize.height * (1 - scale) * 0.5;
    return Offset(cx, cy);
  }
  final double imgAr = imageNaturalSize.width / imageNaturalSize.height;
  final double vpAr = viewportSize.width / viewportSize.height;
  double fitW;
  double fitH;
  if (imgAr > vpAr) {
    fitW = viewportSize.width;
    fitH = viewportSize.width / imgAr;
  } else {
    fitH = viewportSize.height;
    fitW = viewportSize.height * imgAr;
  }
  final double ox = (viewportSize.width - fitW) * 0.5;
  final double oy = (viewportSize.height - fitH) * 0.5;

  final double scaledW = fitW * scale;
  final double scaledH = fitH * scale;
  final double cx = scaledW <= viewportSize.width
      ? viewportSize.width * (1 - scale) * 0.5
      : tx.clamp(viewportSize.width - (ox + fitW) * scale, -ox * scale);
  final double cy = scaledH <= viewportSize.height
      ? viewportSize.height * (1 - scale) * 0.5
      : ty.clamp(viewportSize.height - (oy + fitH) * scale, -oy * scale);
  return Offset(cx, cy);
}

/// 支持多指防误翻、精确边界 Clamp 双击放大与边缘溢出顺滑切图的图片查看器。
class _ZoomableImage extends StatefulWidget {
  const _ZoomableImage({
    required this.bytes,
    required this.pageController,
    required this.onTap,
  });

  final Uint8List bytes;
  final PageController pageController;
  final VoidCallback onTap;

  @override
  State<_ZoomableImage> createState() => _ZoomableImageState();
}

class _ZoomableImageState extends State<_ZoomableImage>
    with SingleTickerProviderStateMixin {
  static const double _kMinScale = 1.0;
  static const double _kMaxScale = 4.0;
  static const double _kDoubleTapScale = 2.5;
  static const double _kScaleEpsilon = 0.02;

  double _scale = 1.0;
  double _tx = 0.0;
  double _ty = 0.0;
  Size _viewportSize = Size.zero;
  Size? _imageNaturalSize;
  MemoryImage? _imageProvider;
  ImageStream? _imageStream;
  ImageStreamListener? _imageStreamListener;

  final Set<int> _activePointers = <int>{};
  Offset _lastFocalPoint = Offset.zero;
  double _lastGestureScale = 1.0;
  int _lastPointerCount = 0;
  Offset _doubleTapPosition = Offset.zero;
  Drag? _pageDrag;

  late final AnimationController _animCtrl;
  double _startScale = 1.0;
  double _endScale = 1.0;
  double _startTx = 0.0;
  double _endTx = 0.0;
  double _startTy = 0.0;
  double _endTy = 0.0;

  @override
  void initState() {
    super.initState();
    _imageProvider = MemoryImage(widget.bytes);
    _animCtrl = AnimationController(
      vsync: this,
      duration: const Duration(milliseconds: 220),
    )..addListener(_onAnimTick);
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _resolveImageSize();
  }

  @override
  void didUpdateWidget(covariant _ZoomableImage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!identical(oldWidget.bytes, widget.bytes)) {
      _imageProvider = MemoryImage(widget.bytes);
      _scale = 1.0;
      _tx = 0.0;
      _ty = 0.0;
      _resolveImageSize();
    }
  }

  void _resolveImageSize() {
    final provider = _imageProvider;
    if (provider == null) return;
    final stream = provider.resolve(createLocalImageConfiguration(context));
    if (stream.key == _imageStream?.key) return;
    if (_imageStreamListener != null) {
      _imageStream?.removeListener(_imageStreamListener!);
    }
    _imageStream = stream;
    _imageStreamListener = ImageStreamListener((info, _) {
      final sz = Size(
        info.image.width.toDouble(),
        info.image.height.toDouble(),
      );
      if (mounted && _imageNaturalSize != sz) {
        setState(() {
          _imageNaturalSize = sz;
          final c = _clamped(_tx, _ty, _scale);
          _tx = c.dx;
          _ty = c.dy;
        });
      }
    });
    stream.addListener(_imageStreamListener!);
  }

  @override
  void dispose() {
    _pageDrag?.cancel();
    if (_imageStreamListener != null) {
      _imageStream?.removeListener(_imageStreamListener!);
    }
    _animCtrl.dispose();
    super.dispose();
  }

  Offset _clamped(double tx, double ty, double scale) {
    return clampGalleryImageTranslation(
      tx: tx,
      ty: ty,
      scale: scale,
      viewportSize: _viewportSize,
      imageNaturalSize: _imageNaturalSize,
    );
  }

  void _onAnimTick() {
    final double t = Curves.easeOutCubic.transform(_animCtrl.value);
    setState(() {
      _scale = lerpDouble(_startScale, _endScale, t) ?? _scale;
      _tx = lerpDouble(_startTx, _endTx, t) ?? _tx;
      _ty = lerpDouble(_startTy, _endTy, t) ?? _ty;
    });
  }

  void _animateTo({
    required double targetScale,
    required double targetTx,
    required double targetTy,
  }) {
    final c = _clamped(targetTx, targetTy, targetScale);
    _startScale = _scale;
    _endScale = targetScale;
    _startTx = _tx;
    _endTx = c.dx;
    _startTy = _ty;
    _endTy = c.dy;
    unawaited(_animCtrl.forward(from: 0));
  }

  void _handleDoubleTap() {
    _pageDrag?.cancel();
    _pageDrag = null;
    if (_scale > _kMinScale + 0.05) {
      _animateTo(targetScale: _kMinScale, targetTx: 0, targetTy: 0);
    } else {
      final double rawTx = _doubleTapPosition.dx * (1 - _kDoubleTapScale);
      final double rawTy = _doubleTapPosition.dy * (1 - _kDoubleTapScale);
      _animateTo(
        targetScale: _kDoubleTapScale,
        targetTx: rawTx,
        targetTy: rawTy,
      );
    }
  }

  void _forwardToPageDrag(Offset globalPosition, double dx) {
    final pos = widget.pageController.position;
    _pageDrag ??= pos.drag(
      DragStartDetails(globalPosition: globalPosition),
      () {
        _pageDrag = null;
      },
    );
    _pageDrag?.update(
      DragUpdateDetails(
        globalPosition: globalPosition,
        delta: Offset(dx, 0),
        primaryDelta: dx,
      ),
    );
  }

  void _onScaleStart(ScaleStartDetails details) {
    if (_animCtrl.isAnimating) _animCtrl.stop();
    _lastFocalPoint = details.localFocalPoint;
    _lastGestureScale = 1.0;
    _lastPointerCount = details.pointerCount;
    if (details.pointerCount >= 2) {
      _pageDrag?.cancel();
      _pageDrag = null;
    }
  }

  void _onScaleUpdate(ScaleUpdateDetails details) {
    if (_viewportSize == Size.zero) return;
    // 多指变化时重锚焦点并取消外层翻页，杜绝误翻页与瞬移
    if (details.pointerCount != _lastPointerCount) {
      _lastFocalPoint = details.localFocalPoint;
      _lastGestureScale = details.scale;
      _lastPointerCount = details.pointerCount;
      if (details.pointerCount >= 2) {
        _pageDrag?.cancel();
        _pageDrag = null;
      }
      return;
    }

    final Offset delta = details.localFocalPoint - _lastFocalPoint;
    _lastFocalPoint = details.localFocalPoint;

    // 1.0x 单指拖拽直接驱动 PageView 切换
    if (details.pointerCount == 1 && _scale <= _kMinScale + _kScaleEpsilon) {
      if (delta.dx.abs() > 0.5 || _pageDrag != null) {
        _forwardToPageDrag(details.focalPoint, delta.dx);
      }
      return;
    }

    // 已在 PageView 边缘接管拖拽中
    if (_pageDrag != null && details.pointerCount == 1) {
      _forwardToPageDrag(details.focalPoint, delta.dx);
      return;
    }

    final double ratio = _lastGestureScale > 0
        ? (details.scale / _lastGestureScale)
        : 1.0;
    _lastGestureScale = details.scale;

    final double newScale = (_scale * ratio).clamp(_kMinScale, _kMaxScale);
    final double scaleFactor = newScale / _scale;

    final Offset prevFocal = details.localFocalPoint - delta;
    final double rawTx =
        details.localFocalPoint.dx - (prevFocal.dx - _tx) * scaleFactor;
    final double rawTy =
        details.localFocalPoint.dy - (prevFocal.dy - _ty) * scaleFactor;
    final Offset clamped = _clamped(rawTx, rawTy, newScale);

    // 放大状态下横向撞边且水平位移占优 -> 溢出部分无缝接管给 PageView 切图
    final double overflowX = rawTx - clamped.dx;
    if (details.pointerCount == 1 &&
        newScale > _kMinScale + _kScaleEpsilon &&
        overflowX.abs() > 1.5 &&
        delta.dx.abs() > delta.dy.abs() * 1.15) {
      _forwardToPageDrag(details.focalPoint, overflowX);
    }

    setState(() {
      _scale = newScale;
      _tx = clamped.dx;
      _ty = clamped.dy;
    });
  }

  void _onScaleEnd(ScaleEndDetails details) {
    _lastPointerCount = 0;
    final drag = _pageDrag;
    _pageDrag = null;
    if (drag != null) {
      drag.end(
        DragEndDetails(
          velocity: details.velocity,
          primaryVelocity: details.velocity.pixelsPerSecond.dx,
        ),
      );
    }
    if (_scale <= _kMinScale + _kScaleEpsilon &&
        (_scale != _kMinScale || _tx.abs() > 0.5 || _ty.abs() > 0.5)) {
      _animateTo(targetScale: _kMinScale, targetTx: 0, targetTy: 0);
    }
  }

  @override
  Widget build(BuildContext context) {
    return LayoutBuilder(
      builder: (context, constraints) {
        _viewportSize = constraints.biggest;
        final matrix = Matrix4.identity()
          ..setEntry(0, 0, _scale)
          ..setEntry(1, 1, _scale)
          ..setEntry(0, 3, _tx)
          ..setEntry(1, 3, _ty);
        final provider = _imageProvider;
        return Listener(
          onPointerDown: (e) {
            _activePointers.add(e.pointer);
            if (_activePointers.length >= 2) {
              _pageDrag?.cancel();
              _pageDrag = null;
            }
          },
          onPointerUp: (e) => _activePointers.remove(e.pointer),
          onPointerCancel: (e) => _activePointers.remove(e.pointer),
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTap: widget.onTap,
            onDoubleTapDown: (d) => _doubleTapPosition = d.localPosition,
            onDoubleTap: _handleDoubleTap,
            onScaleStart: _onScaleStart,
            onScaleUpdate: _onScaleUpdate,
            onScaleEnd: _onScaleEnd,
            child: ClipRect(
              child: Transform(
                transform: matrix,
                alignment: Alignment.topLeft,
                child: SizedBox(
                  width: math.max(1.0, _viewportSize.width),
                  height: math.max(1.0, _viewportSize.height),
                  child: provider != null
                      ? Image(
                          image: provider,
                          fit: BoxFit.contain,
                          gaplessPlayback: true,
                        )
                      : const SizedBox.shrink(),
                ),
              ),
            ),
          ),
        );
      },
    );
  }
}
