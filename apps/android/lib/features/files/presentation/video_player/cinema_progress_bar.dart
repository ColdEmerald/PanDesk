import 'dart:ui';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../../../app/theme/app_tokens.dart';

/// 影院级超细可拖拽进度条：
/// - 静息态 2.5dp 细滑轨 + 7dp 小白点；
/// - 拖拽态 140ms 平滑增粗至 5.5dp + 13dp 柔光晕滑块 + 上方悬浮磨砂时间气泡；
/// - 拖拽过程零网络抖动，仅在松手或点击抬起时触发一次 `onSeekCommit`。
class CinemaProgressBar extends StatefulWidget {
  const CinemaProgressBar({
    super.key,
    required this.position,
    required this.buffered,
    required this.duration,
    this.enabled = true,
    this.activeColor = Colors.white,
    this.onDragStart,
    this.onDragUpdate,
    required this.onSeekCommit,
  });

  final Duration position;
  final Duration buffered;
  final Duration duration;
  final bool enabled;
  final Color activeColor;
  final ValueChanged<Duration>? onDragStart;
  final ValueChanged<Duration>? onDragUpdate;
  final ValueChanged<Duration> onSeekCommit;

  @override
  State<CinemaProgressBar> createState() => _CinemaProgressBarState();
}

class _CinemaProgressBarState extends State<CinemaProgressBar>
    with SingleTickerProviderStateMixin {
  late final AnimationController _dragAnim = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 140),
  );

  bool _dragging = false;
  double _dragRatio = 0.0;
  Duration _dragOrigin = Duration.zero;
  double _lastWidth = 1.0;

  @override
  void dispose() {
    _dragAnim.dispose();
    super.dispose();
  }

  double get _effectiveRatio {
    final totalMs = widget.duration.inMilliseconds;
    if (totalMs <= 0) return 0.0;
    if (_dragging) return _dragRatio.clamp(0.0, 1.0);
    return (widget.position.inMilliseconds / totalMs).clamp(0.0, 1.0);
  }

  double get _bufferedRatio {
    final totalMs = widget.duration.inMilliseconds;
    if (totalMs <= 0) return 0.0;
    return (widget.buffered.inMilliseconds / totalMs).clamp(0.0, 1.0);
  }

  Duration _ratioToDuration(double ratio) {
    final totalMs = widget.duration.inMilliseconds;
    if (totalMs <= 0) return Duration.zero;
    return Duration(milliseconds: (ratio.clamp(0.0, 1.0) * totalMs).round());
  }

  double _dxToRatio(double dx) {
    if (_lastWidth <= 0) return 0.0;
    return (dx / _lastWidth).clamp(0.0, 1.0);
  }

  void _beginDrag(double dx) {
    if (!widget.enabled || widget.duration <= Duration.zero) return;
    HapticFeedback.selectionClick();
    final ratio = _dxToRatio(dx);
    setState(() {
      _dragging = true;
      _dragOrigin = widget.position;
      _dragRatio = ratio;
    });
    _dragAnim.forward();
    widget.onDragStart?.call(_ratioToDuration(ratio));
  }

  void _updateDrag(double dx) {
    if (!_dragging) return;
    final ratio = _dxToRatio(dx);
    setState(() => _dragRatio = ratio);
    widget.onDragUpdate?.call(_ratioToDuration(ratio));
  }

  void _endDrag() {
    if (!_dragging) return;
    final target = _ratioToDuration(_dragRatio);
    setState(() => _dragging = false);
    _dragAnim.reverse();
    widget.onSeekCommit(target);
  }

  String _fmt(Duration d) {
    final total = d.inSeconds < 0 ? 0 : d.inSeconds;
    final h = total ~/ 3600;
    final m = (total % 3600) ~/ 60;
    final s = total % 60;
    final mm = m.toString().padLeft(2, '0');
    final ss = s.toString().padLeft(2, '0');
    if (h > 0) return '${h.toString().padLeft(2, '0')}:$mm:$ss';
    return '$mm:$ss';
  }

  String _fmtDelta(Duration target, Duration origin) {
    final diffSec = target.inSeconds - origin.inSeconds;
    final sign = diffSec >= 0 ? '+' : '-';
    final absSec = diffSec.abs();
    final m = (absSec ~/ 60).toString().padLeft(2, '0');
    final s = (absSec % 60).toString().padLeft(2, '0');
    return '$sign$m:$s';
  }

  @override
  Widget build(BuildContext context) {
    return LayoutBuilder(
      builder: (_, box) {
        _lastWidth = box.maxWidth > 0 ? box.maxWidth : 1.0;
        final ratio = _effectiveRatio;
        final previewDur = _ratioToDuration(ratio);

        return SizedBox(
          height: 28,
          child: Stack(
            clipBehavior: Clip.none,
            alignment: Alignment.center,
            children: [
              Positioned.fill(
                child: GestureDetector(
                  behavior: HitTestBehavior.opaque,
                  onTapUp: widget.enabled && widget.duration > Duration.zero
                      ? (details) {
                          HapticFeedback.selectionClick();
                          final target = _ratioToDuration(
                            _dxToRatio(details.localPosition.dx),
                          );
                          widget.onSeekCommit(target);
                        }
                      : null,
                  onHorizontalDragStart: (d) => _beginDrag(d.localPosition.dx),
                  onHorizontalDragUpdate: (d) =>
                      _updateDrag(d.localPosition.dx),
                  onHorizontalDragEnd: (_) => _endDrag(),
                  onHorizontalDragCancel: _endDrag,
                  child: AnimatedBuilder(
                    animation: _dragAnim,
                    builder: (_, _) => CustomPaint(
                      size: Size(_lastWidth, 28),
                      painter: _CinemaTrackPainter(
                        playedRatio: ratio,
                        bufferedRatio: _bufferedRatio,
                        dragT: Curves.easeOut.transform(_dragAnim.value),
                        activeColor: widget.activeColor,
                      ),
                    ),
                  ),
                ),
              ),
              if (_dragging && widget.duration > Duration.zero)
                _buildDragBubble(
                  ratio: ratio,
                  maxWidth: _lastWidth,
                  preview: previewDur,
                ),
            ],
          ),
        );
      },
    );
  }

  Widget _buildDragBubble({
    required double ratio,
    required double maxWidth,
    required Duration preview,
  }) {
    const bubbleW = 148.0;
    final rawLeft = ratio * maxWidth - bubbleW / 2;
    final clampedLeft = rawLeft.clamp(
      0.0,
      (maxWidth - bubbleW).clamp(0.0, maxWidth),
    );
    final deltaText = _fmtDelta(preview, _dragOrigin);

    return Positioned(
      left: clampedLeft,
      bottom: 32,
      child: IgnorePointer(
        child: ClipRRect(
          borderRadius: BorderRadius.circular(10),
          child: BackdropFilter(
            filter: ImageFilter.blur(sigmaX: 14, sigmaY: 14),
            child: Container(
              width: bubbleW,
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
              decoration: BoxDecoration(
                color: const Color(0xB809111C),
                borderRadius: BorderRadius.circular(10),
                border: Border.all(
                  color: Colors.white.withValues(alpha: 0.14),
                  width: 0.6,
                ),
              ),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Text(
                    '${_fmt(preview)} / ${_fmt(widget.duration)}',
                    maxLines: 1,
                    style: const TextStyle(
                      color: Colors.white,
                      fontSize: 12,
                      fontWeight: FontWeight.w600,
                      height: 1.15,
                    ).tabular,
                  ),
                  const SizedBox(height: 2),
                  Text(
                    '($deltaText)',
                    maxLines: 1,
                    style: TextStyle(
                      color: Colors.white.withValues(alpha: 0.68),
                      fontSize: 10.5,
                      fontWeight: FontWeight.w500,
                      height: 1.1,
                    ).tabular,
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _CinemaTrackPainter extends CustomPainter {
  _CinemaTrackPainter({
    required this.playedRatio,
    required this.bufferedRatio,
    required this.dragT,
    required this.activeColor,
  });

  final double playedRatio;
  final double bufferedRatio;
  final double dragT;
  final Color activeColor;

  @override
  void paint(Canvas canvas, Size size) {
    final cy = size.height / 2;
    final trackH = lerpDouble(2.5, 5.5, dragT)!;
    final thumbR = lerpDouble(3.5, 6.5, dragT)!;
    final radius = Radius.circular(trackH / 2);

    final fullRect = RRect.fromLTRBR(
      0,
      cy - trackH / 2,
      size.width,
      cy + trackH / 2,
      radius,
    );
    canvas.drawRRect(fullRect, Paint()..color = Colors.white24);

    if (bufferedRatio > 0) {
      final bufW = (size.width * bufferedRatio).clamp(0.0, size.width);
      final bufRect = RRect.fromLTRBR(
        0,
        cy - trackH / 2,
        bufW,
        cy + trackH / 2,
        radius,
      );
      canvas.drawRRect(bufRect, Paint()..color = Colors.white38);
    }

    final playedW = (size.width * playedRatio).clamp(0.0, size.width);
    if (playedW > 0) {
      final playedRect = RRect.fromLTRBR(
        0,
        cy - trackH / 2,
        playedW,
        cy + trackH / 2,
        radius,
      );
      canvas.drawRRect(playedRect, Paint()..color = activeColor);
    }

    final thumbCenter = Offset(playedW.clamp(thumbR, size.width - thumbR), cy);
    if (dragT > 0.02) {
      final glowPaint = Paint()
        ..color = Colors.white.withValues(alpha: 0.45 * dragT)
        ..maskFilter = const MaskFilter.blur(BlurStyle.normal, 8);
      canvas.drawCircle(thumbCenter, thumbR + 4 * dragT, glowPaint);
    }
    canvas.drawCircle(thumbCenter, thumbR, Paint()..color = Colors.white);
  }

  @override
  bool shouldRepaint(covariant _CinemaTrackPainter old) =>
      old.playedRatio != playedRatio ||
      old.bufferedRatio != bufferedRatio ||
      old.dragT != dragT ||
      old.activeColor != activeColor;
}
