import 'dart:math' as math;

import 'package:material_ui/material_ui.dart';

/// 影院级 ±15s 无框悬浮细矢量跳转按钮（290° 开口圆弧 + 人字形箭头 + 光学居中数字 + 点击弹性甩动）。
class SeekSecondsButton extends StatefulWidget {
  const SeekSecondsButton({
    super.key,
    required this.isForward,
    this.seconds = 15,
    this.size = 36,
    this.hitSize = 56,
    this.enabled = true,
    this.color = Colors.white,
    this.withShadow = true,
    required this.onTap,
  });

  final bool isForward;
  final int seconds;
  final double size;
  final double hitSize;
  final bool enabled;
  final Color color;
  final bool withShadow;
  final VoidCallback onTap;

  @override
  State<SeekSecondsButton> createState() => _SeekSecondsButtonState();
}

class _SeekSecondsButtonState extends State<SeekSecondsButton>
    with SingleTickerProviderStateMixin {
  late final AnimationController _ctrl = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 280),
  );

  late final Animation<double> _arcTurn = TweenSequence<double>(
    <TweenSequenceItem<double>>[
      TweenSequenceItem<double>(
        tween: Tween<double>(
          begin: 0.0,
          end: widget.isForward ? 0.42 : -0.42,
        ).chain(CurveTween(curve: Curves.easeOutCubic)),
        weight: 45,
      ),
      TweenSequenceItem<double>(
        tween: Tween<double>(
          begin: widget.isForward ? 0.42 : -0.42,
          end: 0.0,
        ).chain(CurveTween(curve: Curves.easeOutBack)),
        weight: 55,
      ),
    ],
  ).animate(_ctrl);

  late final Animation<double> _textScale = TweenSequence<double>(
    <TweenSequenceItem<double>>[
      TweenSequenceItem<double>(
        tween: Tween<double>(begin: 1.0, end: 1.16),
        weight: 40,
      ),
      TweenSequenceItem<double>(
        tween: Tween<double>(begin: 1.16, end: 1.0),
        weight: 60,
      ),
    ],
  ).animate(CurvedAnimation(parent: _ctrl, curve: Curves.easeOut));

  @override
  void dispose() {
    _ctrl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final effectiveHit = math.max(widget.hitSize, 48.0);
    return Semantics(
      button: true,
      enabled: widget.enabled,
      label: widget.isForward
          ? '前进 ${widget.seconds} 秒'
          : '后退 ${widget.seconds} 秒',
      child: Opacity(
        opacity: widget.enabled ? 1.0 : 0.35,
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: widget.enabled
              ? () {
                  _ctrl.forward(from: 0);
                  widget.onTap();
                }
              : null,
          child: SizedBox(
            width: effectiveHit,
            height: effectiveHit,
            child: Center(
              child: AnimatedBuilder(
                animation: _ctrl,
                builder: (_, _) => CustomPaint(
                  size: Size.square(widget.size),
                  painter: _SeekSecondsPainter(
                    isForward: widget.isForward,
                    seconds: widget.seconds,
                    arcRotation: _arcTurn.value,
                    textScale: _textScale.value,
                    color: widget.color,
                    withShadow: widget.withShadow,
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _SeekSecondsPainter extends CustomPainter {
  _SeekSecondsPainter({
    required this.isForward,
    required this.seconds,
    required this.arcRotation,
    required this.textScale,
    required this.color,
    required this.withShadow,
  });

  final bool isForward;
  final int seconds;
  final double arcRotation;
  final double textScale;
  final Color color;
  final bool withShadow;

  @override
  void paint(Canvas canvas, Size size) {
    final center = Offset(size.width / 2, size.height / 2);
    final radius = size.width * 0.38;
    final strokeW = size.width * 0.058;
    final arrowLen = size.width * 0.145;

    final rect = Rect.fromCircle(center: center, radius: radius);
    const sweep = 290 * math.pi / 180;

    void drawVector(Paint paint) {
      canvas.save();
      canvas.translate(center.dx, center.dy);
      canvas.rotate(arcRotation);
      canvas.translate(-center.dx, -center.dy);

      canvas.drawArc(
        rect,
        -math.pi / 2,
        isForward ? -sweep : sweep,
        false,
        paint,
      );

      final dir = isForward ? 1.0 : -1.0;
      final tip = Offset(center.dx + dir * 1.2, center.dy - radius);
      final arrowPath = Path()
        ..moveTo(tip.dx - dir * arrowLen * 0.82, tip.dy - arrowLen * 0.62)
        ..lineTo(tip.dx, tip.dy)
        ..lineTo(tip.dx - dir * arrowLen * 0.82, tip.dy + arrowLen * 0.62);
      canvas.drawPath(arrowPath, paint);
      canvas.restore();
    }

    if (withShadow) {
      final shadowPaint = Paint()
        ..color = Colors.black.withValues(alpha: 0.48)
        ..style = PaintingStyle.stroke
        ..strokeWidth = strokeW + 1.0
        ..strokeCap = StrokeCap.round
        ..strokeJoin = StrokeJoin.round
        ..maskFilter = const MaskFilter.blur(BlurStyle.normal, 4.5);
      drawVector(shadowPaint);
    }

    final fgPaint = Paint()
      ..color = color.withValues(alpha: 0.95)
      ..style = PaintingStyle.stroke
      ..strokeWidth = strokeW
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round;
    drawVector(fgPaint);

    final tp = TextPainter(
      text: TextSpan(
        text: '$seconds',
        style: TextStyle(
          color: color.withValues(alpha: 0.96),
          fontSize: size.width * 0.30,
          fontWeight: FontWeight.w600,
          letterSpacing: -0.4,
          height: 1.0,
          fontFeatures: const <FontFeature>[FontFeature.tabularFigures()],
          shadows: withShadow
              ? const <Shadow>[Shadow(color: Color(0x80000000), blurRadius: 6)]
              : null,
        ),
      ),
      textDirection: TextDirection.ltr,
    )..layout();

    canvas.save();
    canvas.translate(center.dx, center.dy + size.height * 0.035);
    canvas.scale(textScale);
    tp.paint(canvas, Offset(-tp.width / 2, -tp.height / 2));
    canvas.restore();
  }

  @override
  bool shouldRepaint(covariant _SeekSecondsPainter old) =>
      old.arcRotation != arcRotation ||
      old.textScale != textScale ||
      old.isForward != isForward ||
      old.seconds != seconds ||
      old.color != color ||
      old.withShadow != withShadow;
}

/// 圆角几何形变 Play/Pause 绘制器（`progress`: 0.0 = 播放三角形, 1.0 = 暂停双竖条）。
class RoundedPlayPausePainter extends CustomPainter {
  const RoundedPlayPausePainter({
    required this.progress,
    this.color = Colors.white,
    this.withShadow = true,
  });

  final double progress;
  final Color color;
  final bool withShadow;

  @override
  void paint(Canvas canvas, Size size) {
    final t = progress.clamp(0.0, 1.0);
    final w = size.width;
    final h = size.height;
    final cy = h / 2;

    final playL = w * 0.24;
    final playR = w * 0.84;
    final playM = (playL + playR) / 2;
    final playT = h * 0.16;
    final playB = h * 0.84;
    final halfH = (playB - playT) / 2;

    final pT = h * 0.18;
    final pB = h * 0.82;

    Offset lerpO(Offset a, Offset b) => Offset.lerp(a, b, t)!;

    final leftOverlap = t < 0.05 ? 0.6 : 0.0;
    final p1a = lerpO(Offset(playL, playT), Offset(w * 0.22, pT));
    final p1b = lerpO(
      Offset(playM + leftOverlap, cy - halfH / 2),
      Offset(w * 0.39, pT),
    );
    final p1c = lerpO(
      Offset(playM + leftOverlap, cy + halfH / 2),
      Offset(w * 0.39, pB),
    );
    final p1d = lerpO(Offset(playL, playB), Offset(w * 0.22, pB));
    final p1 = Path()
      ..moveTo(p1a.dx, p1a.dy)
      ..lineTo(p1b.dx, p1b.dy)
      ..lineTo(p1c.dx, p1c.dy)
      ..lineTo(p1d.dx, p1d.dy)
      ..close();

    final p2a = lerpO(Offset(playM, cy - halfH / 2), Offset(w * 0.61, pT));
    final p2b = lerpO(Offset(playR, cy), Offset(w * 0.78, pT));
    final p2c = lerpO(Offset(playR, cy), Offset(w * 0.78, pB));
    final p2d = lerpO(Offset(playM, cy + halfH / 2), Offset(w * 0.61, pB));
    final p2 = Path()
      ..moveTo(p2a.dx, p2a.dy)
      ..lineTo(p2b.dx, p2b.dy)
      ..lineTo(p2c.dx, p2c.dy)
      ..lineTo(p2d.dx, p2d.dy)
      ..close();

    final roundStroke = w * 0.085;

    if (withShadow) {
      final shadow = Paint()
        ..color = Colors.black.withValues(alpha: 0.42)
        ..style = PaintingStyle.stroke
        ..strokeWidth = roundStroke + 2
        ..strokeJoin = StrokeJoin.round
        ..maskFilter = const MaskFilter.blur(BlurStyle.normal, 7);
      canvas.drawPath(p1, shadow);
      canvas.drawPath(p2, shadow);
    }

    final fill = Paint()
      ..color = color
      ..style = PaintingStyle.fill;
    final stroke = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = roundStroke
      ..strokeJoin = StrokeJoin.round;

    canvas.drawPath(p1, fill);
    canvas.drawPath(p1, stroke);
    canvas.drawPath(p2, fill);
    canvas.drawPath(p2, stroke);
  }

  @override
  bool shouldRepaint(covariant RoundedPlayPausePainter old) =>
      old.progress != progress ||
      old.color != color ||
      old.withShadow != withShadow;
}

/// 带 220ms 丝滑形变动画的圆角播放/暂停图标组件。
class MorphingPlayPauseIcon extends StatefulWidget {
  const MorphingPlayPauseIcon({
    super.key,
    required this.isPlaying,
    this.size = 32,
    this.color = Colors.white,
    this.withShadow = true,
  });

  final bool isPlaying;
  final double size;
  final Color color;
  final bool withShadow;

  @override
  State<MorphingPlayPauseIcon> createState() => _MorphingPlayPauseIconState();
}

class _MorphingPlayPauseIconState extends State<MorphingPlayPauseIcon>
    with SingleTickerProviderStateMixin {
  late final AnimationController _ctrl = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 220),
    value: widget.isPlaying ? 1.0 : 0.0,
  );

  late final Animation<double> _curved = CurvedAnimation(
    parent: _ctrl,
    curve: Curves.easeOutCubic,
  );

  @override
  void didUpdateWidget(covariant MorphingPlayPauseIcon oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.isPlaying != oldWidget.isPlaying) {
      if (widget.isPlaying) {
        _ctrl.forward();
      } else {
        _ctrl.reverse();
      }
    }
  }

  @override
  void dispose() {
    _ctrl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return AnimatedBuilder(
      animation: _curved,
      builder: (_, _) => CustomPaint(
        size: Size.square(widget.size),
        painter: RoundedPlayPausePainter(
          progress: _curved.value,
          color: widget.color,
          withShadow: widget.withShadow,
        ),
      ),
    );
  }
}
