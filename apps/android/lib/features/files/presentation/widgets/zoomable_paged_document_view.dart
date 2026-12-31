import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' show lerpDouble;

import 'package:flutter/gestures.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../../../app/theme/app_tokens.dart';

/// 单页元信息（PDF 由原生 `openPdf` 返回真实 pt 尺寸，确保零拉伸排布）。
class DocumentPageMeta {
  const DocumentPageMeta({required this.index, required this.aspectRatio});

  final int index;

  /// 页面宽高比（width / height）。
  final double aspectRatio;
}

/// 高清局部重绘瓦片描述（归一化页面坐标 `[0, 1]`）。
class HighResTileRequest {
  const HighResTileRequest({
    required this.pageIndex,
    required this.normalizedRect,
    required this.targetPixelWidth,
    required this.zoomScale,
  });

  final int pageIndex;
  final Rect normalizedRect;
  final int targetPixelWidth;
  final double zoomScale;

  /// 生成稳定的瓦片缓存键（用于避免重复请求同一视口瓦片）。
  String get cacheKey =>
      '${pageIndex}_${(normalizedRect.left * 1000).round()}_${(normalizedRect.top * 1000).round()}_${(normalizedRect.right * 1000).round()}_${(normalizedRect.bottom * 1000).round()}_$targetPixelWidth';
}

/// 统一边界约束算法（纯函数，供组件与单元测试共用）。
Offset clampDocumentCameraTranslation({
  required double tx,
  required double ty,
  required double scale,
  required Size viewportSize,
  required double totalDocHeight,
}) {
  final double scaledW = viewportSize.width * scale;
  final double scaledH = totalDocHeight * scale;
  final double cx = scaledW <= viewportSize.width
      ? (viewportSize.width - scaledW) * 0.5
      : tx.clamp(viewportSize.width - scaledW, 0.0);
  final double cy = scaledH <= viewportSize.height
      ? (viewportSize.height - scaledH) * 0.5
      : ty.clamp(viewportSize.height - scaledH, 0.0);
  return Offset(cx, cy);
}

/// 外部控制多页文档视口的句柄（跳页 / 复位缩放）。
class ZoomableDocumentController {
  _ZoomablePagedDocumentViewState? _state;

  void _attach(_ZoomablePagedDocumentViewState state) => _state = state;
  void _detach(_ZoomablePagedDocumentViewState state) {
    if (_state == state) _state = null;
  }

  /// 平滑跳转至指定页（0-indexed）。
  void jumpToPage(int pageIndex) => _state?._jumpToPage(pageIndex);

  /// 复位缩放至 `1.0x` 并保持当前阅读位置。
  void resetZoom() => _state?._resetZoom();
}

typedef DocumentPageBuilder = Widget Function(
  BuildContext context,
  int pageIndex,
  Size logicalPageSize,
  HighResTileRequest? activeTileRequest,
);

/// 单相机虚拟化多页文档视口（彻底消除 `InteractiveViewer` 包 `ListView` 的手势冲突）。
///
/// 支持：双指任意锚点缩放、双击落点放大/还原、2D 惯性阻尼滚动、
/// 缩放 `>= 1.6x` 局部高清瓦片调度、以及底部统一页码/缩放 HUD 胶囊。
class ZoomablePagedDocumentView extends StatefulWidget {
  const ZoomablePagedDocumentView({
    super.key,
    required this.pages,
    required this.pageBuilder,
    this.controller,
    this.minScale = 1.0,
    this.maxScale = 4.0,
    this.doubleTapScale = 2.5,
    this.horizontalPadding = 8.0,
    this.pageSpacing = 12.0,
    this.enableHiResTile = true,
    this.onCurrentPageChanged,
    this.onTapPageIndicator,
    this.onSingleTap,
  });

  final List<DocumentPageMeta> pages;
  final DocumentPageBuilder pageBuilder;
  final ZoomableDocumentController? controller;
  final double minScale;
  final double maxScale;
  final double doubleTapScale;
  final double horizontalPadding;
  final double pageSpacing;
  final bool enableHiResTile;
  final ValueChanged<int>? onCurrentPageChanged;
  final VoidCallback? onTapPageIndicator;
  final VoidCallback? onSingleTap;

  @override
  State<ZoomablePagedDocumentView> createState() =>
      _ZoomablePagedDocumentViewState();
}

class _ZoomablePagedDocumentViewState extends State<ZoomablePagedDocumentView>
    with TickerProviderStateMixin {
  static const double _kScaleEpsilon = 0.015;
  static const double _kHiResThreshold = 1.6;
  static const double _kPreloadMarginLogical = 640.0;

  // 相机状态：screen = doc * _scale + (_tx, _ty)
  double _scale = 1.0;
  double _tx = 0.0;
  double _ty = 0.0;
  // 纯平移通知器：滚动/惯性帧仅驱动 Transform.translate，零 setState 重建页面树
  final ValueNotifier<Offset> _cameraOffset = ValueNotifier<Offset>(
    Offset.zero,
  );

  Size _viewportSize = Size.zero;
  List<double> _pageTops = const <double>[];
  List<double> _pageHeights = const <double>[];
  double _totalDocHeight = 0.0;
  int _currentPage = 0;
  int _visibleFirst = 0;
  int _visibleLast = -1;

  // 手势状态
  Offset _lastFocalPoint = Offset.zero;
  double _lastGestureScale = 1.0;
  int _lastPointerCount = 0;
  Offset _doubleTapDownLocalPos = Offset.zero;

  // 缩放动画
  late final AnimationController _zoomAnimCtrl;
  double _animStartScale = 1.0;
  double _animEndScale = 1.0;
  double _animStartTx = 0.0;
  double _animEndTx = 0.0;
  double _animStartTy = 0.0;
  double _animEndTy = 0.0;

  // 2D 原生 Android 惯性 Fling（ClampingScrollSimulation + Ticker）
  late final Ticker _flingTicker;
  ClampingScrollSimulation? _flingSimX;
  ClampingScrollSimulation? _flingSimY;

  // 瓦片节流
  Timer? _tileDebounce;
  Map<int, HighResTileRequest> _activeTiles = const <int, HighResTileRequest>{};

  // HUD 自动隐藏
  bool _showHud = true;
  Timer? _hudHideTimer;

  @override
  void initState() {
    super.initState();
    widget.controller?._attach(this);
    _zoomAnimCtrl = AnimationController(
      vsync: this,
      duration: const Duration(milliseconds: 240),
    )..addListener(_onZoomAnimTick);
    _flingTicker = createTicker(_onFlingTick);
  }

  @override
  void didUpdateWidget(covariant ZoomablePagedDocumentView oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.controller != widget.controller) {
      oldWidget.controller?._detach(this);
      widget.controller?._attach(this);
    }
    if (oldWidget.pages != widget.pages && _viewportSize != Size.zero) {
      _recomputeLayout(_viewportSize, preserveReadingPosition: true);
    }
  }

  @override
  void dispose() {
    widget.controller?._detach(this);
    _tileDebounce?.cancel();
    _hudHideTimer?.cancel();
    _zoomAnimCtrl.dispose();
    _flingTicker.dispose();
    _cameraOffset.dispose();
    super.dispose();
  }

  void _stopAllAnimations() {
    if (_zoomAnimCtrl.isAnimating) _zoomAnimCtrl.stop();
    if (_flingTicker.isActive) _flingTicker.stop();
  }

  void _touchHud() {
    if (!_showHud && mounted) setState(() => _showHud = true);
    _hudHideTimer?.cancel();
    _hudHideTimer = Timer(const Duration(seconds: 3), () {
      if (mounted && _scale <= widget.minScale + _kScaleEpsilon) {
        setState(() => _showHud = false);
      }
    });
  }

  void _recomputeLayout(Size viewport, {bool preserveReadingPosition = false}) {
    final double oldAnchorDocY = preserveReadingPosition && _totalDocHeight > 0
        ? (-_ty + viewport.height * 0.5) / _scale
        : 0.0;
    final double oldTotalH = _totalDocHeight;

    _viewportSize = viewport;
    final double pageLogicalW = math.max(
      1.0,
      viewport.width - widget.horizontalPadding * 2,
    );

    final tops = List<double>.filled(widget.pages.length, 0.0);
    final heights = List<double>.filled(widget.pages.length, 0.0);
    double y = widget.pageSpacing;
    for (int i = 0; i < widget.pages.length; i++) {
      final ratio = widget.pages[i].aspectRatio.clamp(0.2, 5.0);
      final h = pageLogicalW / ratio;
      tops[i] = y;
      heights[i] = h;
      y += h + widget.pageSpacing;
    }
    _pageTops = tops;
    _pageHeights = heights;
    _totalDocHeight = math.max(y, 1.0);

    if (preserveReadingPosition && oldTotalH > 0) {
      final double newAnchorDocY =
          (oldAnchorDocY / oldTotalH) * _totalDocHeight;
      _ty = viewport.height * 0.5 - newAnchorDocY * _scale;
    }
    _clampCamera();
  }

  Offset _clamped(double tx, double ty, double scale) {
    return clampDocumentCameraTranslation(
      tx: tx,
      ty: ty,
      scale: scale,
      viewportSize: _viewportSize,
      totalDocHeight: _totalDocHeight,
    );
  }

  void _clampCamera() {
    final c = _clamped(_tx, _ty, _scale);
    _tx = c.dx;
    _ty = c.dy;
    _updateCurrentPage();
  }

  /// 返回当前缩放与平移下的虚拟化可见页区间 `[first, last]`。
  (int, int) _computeVisibleRange() {
    if (_pageTops.isEmpty || _viewportSize == Size.zero) {
      return (0, -1);
    }
    final double docTop = (-_ty / _scale) - _kPreloadMarginLogical;
    final double docBottom =
        ((_viewportSize.height - _ty) / _scale) + _kPreloadMarginLogical;
    final int first = (_findPageAtDocY(docTop) - 1).clamp(
      0,
      _pageTops.length - 1,
    );
    final int last = (_findPageAtDocY(docBottom) + 1).clamp(
      0,
      _pageTops.length - 1,
    );
    return (first, last);
  }

  bool _updateCurrentPage() {
    if (_pageTops.isEmpty || _viewportSize == Size.zero) return false;
    final double centerDocY = (_viewportSize.height * 0.5 - _ty) / _scale;
    final int idx = _findPageAtDocY(centerDocY);
    if (idx != _currentPage) {
      _currentPage = idx;
      widget.onCurrentPageChanged?.call(idx);
      return true;
    }
    return false;
  }

  /// 应用相机变换：纯滚动/惯性帧仅通知 `_cameraOffset` 驱动 GPU Transform，不重建整棵树。
  void _applyCameraTransform({
    required double tx,
    required double ty,
    required double scale,
    required bool scaleChanged,
  }) {
    final Offset clamped = _clamped(tx, ty, scale);
    _scale = scale;
    _tx = clamped.dx;
    _ty = clamped.dy;

    final bool pageChanged = _updateCurrentPage();
    final (int first, int last) = _computeVisibleRange();
    final bool rangeChanged = first != _visibleFirst || last != _visibleLast;

    if (scaleChanged || pageChanged || rangeChanged) {
      _visibleFirst = first;
      _visibleLast = last;
      setState(() {});
    } else {
      _cameraOffset.value = Offset(_tx, _ty);
    }
  }

  int _findPageAtDocY(double docY) {
    int lo = 0;
    int hi = _pageTops.length - 1;
    while (lo < hi) {
      final mid = (lo + hi + 1) >> 1;
      if (_pageTops[mid] <= docY) {
        lo = mid;
      } else {
        hi = mid - 1;
      }
    }
    return lo.clamp(0, _pageTops.length - 1);
  }

  void _jumpToPage(int pageIndex) {
    if (_pageTops.isEmpty || _viewportSize == Size.zero) return;
    _stopAllAnimations();
    _touchHud();
    final idx = pageIndex.clamp(0, _pageTops.length - 1);
    final targetTy = -(_pageTops[idx] - widget.pageSpacing) * _scale;
    final clamped = _clamped(_tx, targetTy, _scale);
    setState(() {
      _tx = clamped.dx;
      _ty = clamped.dy;
      _currentPage = idx;
    });
    widget.onCurrentPageChanged?.call(idx);
    _scheduleHiResTileUpdate();
  }

  void _resetZoom() {
    if (_viewportSize == Size.zero) return;
    _animateToCamera(
      targetScale: widget.minScale,
      focalPoint: Offset(_viewportSize.width * 0.5, _viewportSize.height * 0.5),
    );
  }

  void _onScaleStart(ScaleStartDetails details) {
    _stopAllAnimations();
    _tileDebounce?.cancel();
    _lastFocalPoint = details.localFocalPoint;
    _lastGestureScale = 1.0;
    _lastPointerCount = details.pointerCount;
    _touchHud();
  }

  void _onScaleUpdate(ScaleUpdateDetails details) {
    if (_viewportSize == Size.zero) return;
    // 双指变单指/单指变双指时重锚焦点，杜绝跳变
    if (details.pointerCount != _lastPointerCount) {
      _lastFocalPoint = details.localFocalPoint;
      _lastGestureScale = details.scale;
      _lastPointerCount = details.pointerCount;
      return;
    }

    final double ratio = _lastGestureScale > 0
        ? (details.scale / _lastGestureScale)
        : 1.0;
    final double newScale = (_scale * ratio).clamp(
      widget.minScale,
      widget.maxScale,
    );
    final double scaleFactor = newScale / _scale;
    final bool scaleChanged = (newScale - _scale).abs() > 1e-5;

    final double rawTx =
        details.localFocalPoint.dx - (_lastFocalPoint.dx - _tx) * scaleFactor;
    final double rawTy =
        details.localFocalPoint.dy - (_lastFocalPoint.dy - _ty) * scaleFactor;

    _lastFocalPoint = details.localFocalPoint;
    _lastGestureScale = details.scale;

    _applyCameraTransform(
      tx: rawTx,
      ty: rawTy,
      scale: newScale,
      scaleChanged: scaleChanged,
    );
  }

  void _onScaleEnd(ScaleEndDetails details) {
    _lastPointerCount = 0;
    // 接近 1.0x 自动吸附归正，杜绝浮点残留
    if (_scale <= widget.minScale + _kScaleEpsilon &&
        _scale != widget.minScale) {
      _resetZoom();
      return;
    }

    final Offset rawV = details.velocity.pixelsPerSecond;
    final double vx = rawV.dx.clamp(-kMaxFlingVelocity, kMaxFlingVelocity);
    final double vy = rawV.dy.clamp(-kMaxFlingVelocity, kMaxFlingVelocity);
    if (Offset(vx, vy).distance > kMinFlingVelocity) {
      _flingSimX = _scale > widget.minScale + _kScaleEpsilon && vx.abs() > 30.0
          ? ClampingScrollSimulation(position: _tx, velocity: vx)
          : null;
      _flingSimY = vy.abs() > 30.0
          ? ClampingScrollSimulation(position: _ty, velocity: vy)
          : null;
      if (_flingSimX != null || _flingSimY != null) {
        _flingTicker.start();
        return;
      }
    }
    _scheduleHiResTileUpdate();
  }

  void _onFlingTick(Duration elapsed) {
    final double t = elapsed.inMicroseconds / Duration.microsecondsPerSecond;
    final double rawTx = _flingSimX?.x(t) ?? _tx;
    final double rawTy = _flingSimY?.x(t) ?? _ty;
    final Offset clamped = _clamped(rawTx, rawTy, _scale);

    final bool vxDone =
        _flingSimX == null ||
        _flingSimX!.isDone(t) ||
        (rawTx - clamped.dx).abs() > 0.01;
    final bool vyDone =
        _flingSimY == null ||
        _flingSimY!.isDone(t) ||
        (rawTy - clamped.dy).abs() > 0.01;

    _applyCameraTransform(
      tx: clamped.dx,
      ty: clamped.dy,
      scale: _scale,
      scaleChanged: false,
    );
    if (vxDone && vyDone) {
      _flingTicker.stop();
      _scheduleHiResTileUpdate();
    }
  }

  void _onDoubleTap() {
    _stopAllAnimations();
    _touchHud();
    final double targetScale = _scale > widget.minScale + 0.05
        ? widget.minScale
        : widget.doubleTapScale.clamp(widget.minScale, widget.maxScale);
    _animateToCamera(
      targetScale: targetScale,
      focalPoint: _doubleTapDownLocalPos,
    );
  }

  void _onPointerSignal(PointerSignalEvent event) {
    if (event is! PointerScrollEvent || _viewportSize == Size.zero) return;
    _stopAllAnimations();
    _touchHud();
    final bool isZoomModifier =
        HardwareKeyboard.instance.isControlPressed ||
        HardwareKeyboard.instance.isMetaPressed;
    if (isZoomModifier) {
      final double factor = math.exp(-event.scrollDelta.dy * 0.0022);
      final double newScale = (_scale * factor).clamp(
        widget.minScale,
        widget.maxScale,
      );
      final double ratio = newScale / _scale;
      final Offset p = event.localPosition;
      _applyCameraTransform(
        tx: p.dx - (p.dx - _tx) * ratio,
        ty: p.dy - (p.dy - _ty) * ratio,
        scale: newScale,
        scaleChanged: (newScale - _scale).abs() > 1e-5,
      );
    } else {
      _applyCameraTransform(
        tx: _tx - event.scrollDelta.dx,
        ty: _ty - event.scrollDelta.dy,
        scale: _scale,
        scaleChanged: false,
      );
    }
    _scheduleHiResTileUpdate();
  }

  void _animateToCamera({
    required double targetScale,
    required Offset focalPoint,
  }) {
    final double docX = (focalPoint.dx - _tx) / _scale;
    final double docY = (focalPoint.dy - _ty) / _scale;
    final Offset targetT = _clamped(
      focalPoint.dx - docX * targetScale,
      focalPoint.dy - docY * targetScale,
      targetScale,
    );
    _animStartScale = _scale;
    _animEndScale = targetScale;
    _animStartTx = _tx;
    _animEndTx = targetT.dx;
    _animStartTy = _ty;
    _animEndTy = targetT.dy;
    _zoomAnimCtrl
        .forward(from: 0.0)
        .whenCompleteOrCancel(_scheduleHiResTileUpdate);
  }

  void _onZoomAnimTick() {
    final double t = Curves.easeOutCubic.transform(_zoomAnimCtrl.value);
    setState(() {
      _scale = lerpDouble(_animStartScale, _animEndScale, t) ?? _scale;
      _tx = lerpDouble(_animStartTx, _animEndTx, t) ?? _tx;
      _ty = lerpDouble(_animStartTy, _animEndTy, t) ?? _ty;
      _updateCurrentPage();
    });
  }

  void _stepZoom(double delta) {
    final double next = ((_scale + delta) * 4).round() / 4.0;
    _animateToCamera(
      targetScale: next.clamp(widget.minScale, widget.maxScale),
      focalPoint: Offset(_viewportSize.width * 0.5, _viewportSize.height * 0.5),
    );
  }

  void _scheduleHiResTileUpdate() {
    if (!widget.enableHiResTile) return;
    _tileDebounce?.cancel();
    if (_scale < _kHiResThreshold) {
      if (_activeTiles.isNotEmpty) {
        setState(() => _activeTiles = const <int, HighResTileRequest>{});
      }
      return;
    }
    _tileDebounce = Timer(const Duration(milliseconds: 180), () {
      if (!mounted || _viewportSize == Size.zero) return;
      final double dpr = MediaQuery.devicePixelRatioOf(context);
      final double pageLogicalW = math.max(
        1.0,
        _viewportSize.width - widget.horizontalPadding * 2,
      );
      final double viewDocL = -_tx / _scale;
      final double viewDocT = -_ty / _scale;
      final double viewDocR = (_viewportSize.width - _tx) / _scale;
      final double viewDocB = (_viewportSize.height - _ty) / _scale;

      final nextTiles = <int, HighResTileRequest>{};
      for (int i = 0; i < widget.pages.length; i++) {
        final double pL = widget.horizontalPadding;
        final double pT = _pageTops[i];
        final double pR = pL + pageLogicalW;
        final double pB = pT + _pageHeights[i];
        if (pB < viewDocT || pT > viewDocB || pR < viewDocL || pL > viewDocR) {
          continue;
        }
        final double rawU0 = ((viewDocL - pL) / pageLogicalW).clamp(0.0, 1.0);
        final double rawU1 = ((viewDocR - pL) / pageLogicalW).clamp(0.0, 1.0);
        final double rawV0 = ((viewDocT - pT) / _pageHeights[i]).clamp(
          0.0,
          1.0,
        );
        final double rawV1 = ((viewDocB - pT) / _pageHeights[i]).clamp(
          0.0,
          1.0,
        );
        final double padU = (rawU1 - rawU0) * 0.15;
        final double padV = (rawV1 - rawV0) * 0.15;
        final Rect normRect = Rect.fromLTRB(
          (rawU0 - padU).clamp(0.0, 1.0),
          (rawV0 - padV).clamp(0.0, 1.0),
          (rawU1 + padU).clamp(0.0, 1.0),
          (rawV1 + padV).clamp(0.0, 1.0),
        );
        final int targetPxW = (pageLogicalW * normRect.width * _scale * dpr)
            .round()
            .clamp(512, 2048);
        nextTiles[i] = HighResTileRequest(
          pageIndex: i,
          normalizedRect: normRect,
          targetPixelWidth: targetPxW,
          zoomScale: _scale,
        );
      }
      setState(() => _activeTiles = nextTiles);
    });
  }

  @override
  Widget build(BuildContext context) {
    return LayoutBuilder(
      builder: (context, constraints) {
        final Size size = constraints.biggest;
        if (size != _viewportSize && size.width > 0 && size.height > 0) {
          _recomputeLayout(
            size,
            preserveReadingPosition: _viewportSize != Size.zero,
          );
        }
        final double pageLogicalW = math.max(
          1.0,
          size.width - widget.horizontalPadding * 2,
        );
        final (int firstVisible, int lastVisible) = _computeVisibleRange();
        _visibleFirst = firstVisible;
        _visibleLast = lastVisible;

        // Positioned 仅使用纯文档坐标，纯滚动/惯性时子页不重建、不重布局
        final double scaledPadX = widget.horizontalPadding * _scale;
        final double scaledWidth = pageLogicalW * _scale;
        final List<Widget> children = <Widget>[];
        for (int i = firstVisible; i <= lastVisible; i++) {
          final double top = _pageTops[i] * _scale;
          final double height = _pageHeights[i] * _scale;
          children.add(
            Positioned(
              key: ValueKey<String>('doc_page_$i'),
              left: scaledPadX,
              top: top,
              width: scaledWidth,
              height: height,
              child: RepaintBoundary(
                child: widget.pageBuilder(
                  context,
                  i,
                  Size(scaledWidth, height),
                  _activeTiles[i],
                ),
              ),
            ),
          );
        }

        final Widget pageLayer = Stack(
          clipBehavior: Clip.none,
          children: children,
        );

        final int zoomPercent = (_scale * 100).round();

        return Listener(
          onPointerDown: (_) => _stopAllAnimations(),
          onPointerSignal: _onPointerSignal,
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            dragStartBehavior: DragStartBehavior.down,
            onTap: () {
              _touchHud();
              widget.onSingleTap?.call();
            },
            onDoubleTapDown: (d) => _doubleTapDownLocalPos = d.localPosition,
            onDoubleTap: _onDoubleTap,
            onScaleStart: _onScaleStart,
            onScaleUpdate: _onScaleUpdate,
            onScaleEnd: _onScaleEnd,
            child: ClipRect(
              child: Stack(
                children: [
                  Positioned.fill(
                    child: ListenableBuilder(
                      listenable: _cameraOffset,
                      builder: (_, child) => Transform.translate(
                        offset: Offset(_tx, _ty),
                        child: child,
                      ),
                      child: pageLayer,
                    ),
                  ),
                  if (widget.pages.isNotEmpty)
                    Positioned(
                      left: 0,
                      right: 0,
                      bottom: AppSpacing.l,
                      child: SafeArea(
                        top: false,
                        child: IgnorePointer(
                          ignoring: !_showHud,
                          child: AnimatedOpacity(
                            opacity: _showHud ? 1.0 : 0.0,
                            duration: AppMotion.fast,
                            child: Center(
                              child: Material(
                                color: const Color(0xE0111824),
                                shape: StadiumBorder(
                                  side: BorderSide(
                                    color: Colors.white.withValues(alpha: 0.16),
                                  ),
                                ),
                                elevation: 4,
                                child: SizedBox(
                                  height: 38,
                                  child: Padding(
                                    padding: const EdgeInsets.symmetric(
                                      horizontal: 10,
                                    ),
                                    child: Row(
                                      mainAxisSize: MainAxisSize.min,
                                      children: [
                                        InkWell(
                                          borderRadius: AppRadius.borderS,
                                          onTap: widget.onTapPageIndicator,
                                          child: Padding(
                                            padding: const EdgeInsets.symmetric(
                                              horizontal: 6,
                                              vertical: 6,
                                            ),
                                            child: Text(
                                              '${_currentPage + 1} / ${widget.pages.length}',
                                              style: Theme.of(context)
                                                  .textTheme
                                                  .labelSmall
                                                  ?.copyWith(
                                                    color: Colors.white,
                                                    fontWeight: FontWeight.w600,
                                                  )
                                                  .tabular,
                                            ),
                                          ),
                                        ),
                                        Container(
                                          width: 1,
                                          height: 14,
                                          margin: const EdgeInsets.symmetric(
                                            horizontal: 6,
                                          ),
                                          color: Colors.white24,
                                        ),
                                        InkWell(
                                          customBorder: const CircleBorder(),
                                          onTap: _scale > widget.minScale + 0.01
                                              ? () => _stepZoom(-0.5)
                                              : null,
                                          child: SizedBox(
                                            width: 30,
                                            height: 30,
                                            child: Icon(
                                              Icons.remove_rounded,
                                              size: 18,
                                              color:
                                                  _scale >
                                                      widget.minScale + 0.01
                                                  ? Colors.white
                                                  : Colors.white38,
                                            ),
                                          ),
                                        ),
                                        InkWell(
                                          borderRadius: AppRadius.borderS,
                                          onTap: _resetZoom,
                                          child: Padding(
                                            padding: const EdgeInsets.symmetric(
                                              horizontal: 6,
                                              vertical: 6,
                                            ),
                                            child: Text(
                                              '$zoomPercent%',
                                              style: Theme.of(context)
                                                  .textTheme
                                                  .labelSmall
                                                  ?.copyWith(
                                                    color: _scale > 1.02
                                                        ? const Color(
                                                            0xFF7DD3FC,
                                                          )
                                                        : Colors.white,
                                                    fontWeight: FontWeight.w600,
                                                  )
                                                  .tabular,
                                            ),
                                          ),
                                        ),
                                        InkWell(
                                          customBorder: const CircleBorder(),
                                          onTap: _scale < widget.maxScale - 0.01
                                              ? () => _stepZoom(0.5)
                                              : null,
                                          child: SizedBox(
                                            width: 30,
                                            height: 30,
                                            child: Icon(
                                              Icons.add_rounded,
                                              size: 18,
                                              color:
                                                  _scale <
                                                      widget.maxScale - 0.01
                                                  ? Colors.white
                                                  : Colors.white38,
                                            ),
                                          ),
                                        ),
                                      ],
                                    ),
                                  ),
                                ),
                              ),
                            ),
                          ),
                        ),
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
