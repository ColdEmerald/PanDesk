import 'package:material_ui/material_ui.dart';

import '../../app/theme/app_tokens.dart';

/// disktree 风格多段分类容量条（超过 85% 自动切换警示色）。
class SegmentedQuotaBar extends StatelessWidget {
  const SegmentedQuotaBar({super.key, required this.ratio, this.height = 6});

  final double ratio;
  final double height;

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final clamped = ratio.clamp(0.0, 1.0);
    final radius = BorderRadius.all(Radius.circular(height / 2));

    if (clamped >= 0.85) {
      final fillColor = clamped >= 0.95 ? tokens.danger : tokens.warning;
      return ClipRRect(
        borderRadius: radius,
        child: SizedBox(
          height: height,
          child: ColoredBox(
            color: tokens.surfaceActive,
            child: Align(
              alignment: Alignment.centerLeft,
              child: FractionallySizedBox(
                widthFactor: clamped,
                heightFactor: 1.0,
                child: ColoredBox(color: fillColor),
              ),
            ),
          ),
        ),
      );
    }

    return ClipRRect(
      borderRadius: radius,
      child: SizedBox(
        height: height,
        child: ColoredBox(
          color: tokens.surfaceActive,
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (clamped > 0.002)
                Expanded(
                  flex: (clamped * 1000).round().clamp(1, 1000),
                  child: Row(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      Expanded(
                        flex: 44,
                        child: ColoredBox(color: tokens.quotaVideo),
                      ),
                      const SizedBox(width: 1.5),
                      Expanded(
                        flex: 24,
                        child: ColoredBox(color: tokens.quotaImage),
                      ),
                      const SizedBox(width: 1.5),
                      Expanded(
                        flex: 17,
                        child: ColoredBox(color: tokens.quotaDoc),
                      ),
                      const SizedBox(width: 1.5),
                      Expanded(
                        flex: 15,
                        child: ColoredBox(color: tokens.quotaOther),
                      ),
                    ],
                  ),
                ),
              if (clamped < 0.998)
                Expanded(
                  flex: ((1.0 - clamped) * 1000).round().clamp(1, 1000),
                  child: const SizedBox.shrink(),
                ),
            ],
          ),
        ),
      ),
    );
  }
}

/// Argus / FluxDown 风格轻量实时传输速率火花柱图。
class SpeedSparkBarChart extends StatelessWidget {
  const SpeedSparkBarChart({
    super.key,
    required this.samples,
    this.width = 112,
    this.height = 38,
  });

  final List<int> samples;
  final double width;
  final double height;

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    return RepaintBoundary(
      child: SizedBox(
        width: width,
        height: height,
        child: CustomPaint(
          painter: _SparkBarPainter(
            samples: samples,
            activeColor: tokens.accent,
            idleColor: tokens.borderHairline,
          ),
        ),
      ),
    );
  }
}

class _SparkBarPainter extends CustomPainter {
  const _SparkBarPainter({
    required this.samples,
    required this.activeColor,
    required this.idleColor,
  });

  final List<int> samples;
  final Color activeColor;
  final Color idleColor;

  @override
  void paint(Canvas canvas, Size size) {
    const count = 28;
    const gap = 1.5;
    final barWidth = (size.width - gap * (count - 1)) / count;
    if (barWidth <= 0) return;

    var peak = 1024;
    for (final v in samples) {
      if (v > peak) peak = v;
    }

    final activePaint = Paint()
      ..shader = LinearGradient(
        begin: Alignment.topCenter,
        end: Alignment.bottomCenter,
        colors: <Color>[activeColor, activeColor.withValues(alpha: 0.25)],
      ).createShader(Offset.zero & size);
    final idlePaint = Paint()..color = idleColor;

    final startOffset = samples.length >= count ? samples.length - count : 0;
    final padCount = count - (samples.length - startOffset);

    for (var i = 0; i < count; i++) {
      final value = i < padCount ? 0 : samples[startOffset + i - padCount];
      final barHeight = value <= 0
          ? 3.0
          : ((value / peak) * (size.height - 2)).clamp(4.0, size.height);
      final left = i * (barWidth + gap);
      final rect = RRect.fromRectAndCorners(
        Rect.fromLTWH(left, size.height - barHeight, barWidth, barHeight),
        topLeft: const Radius.circular(1.5),
        topRight: const Radius.circular(1.5),
      );
      canvas.drawRRect(rect, value <= 0 ? idlePaint : activePaint);
    }
  }

  @override
  bool shouldRepaint(covariant _SparkBarPainter oldDelegate) {
    if (oldDelegate.activeColor != activeColor ||
        oldDelegate.idleColor != idleColor) {
      return true;
    }
    if (oldDelegate.samples.length != samples.length) return true;
    for (var i = 0; i < samples.length; i++) {
      if (oldDelegate.samples[i] != samples[i]) return true;
    }
    return false;
  }
}
