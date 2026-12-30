import 'dart:math' as math;

import 'package:material_ui/material_ui.dart';

/// 当前播放集使用的 3 柱呼吸音律条（独立 RepaintBoundary，零外部依赖）。
class PlayingEqualizerBars extends StatefulWidget {
  const PlayingEqualizerBars({
    super.key,
    required this.isPlaying,
    required this.color,
    this.size = 16,
  });

  final bool isPlaying;
  final Color color;
  final double size;

  @override
  State<PlayingEqualizerBars> createState() => _PlayingEqualizerBarsState();
}

class _PlayingEqualizerBarsState extends State<PlayingEqualizerBars>
    with SingleTickerProviderStateMixin {
  late final AnimationController _controller;

  @override
  void initState() {
    super.initState();
    _controller = AnimationController(
      vsync: this,
      duration: const Duration(milliseconds: 780),
    );
    if (widget.isPlaying) {
      _controller.repeat();
    }
  }

  @override
  void didUpdateWidget(covariant PlayingEqualizerBars oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.isPlaying != oldWidget.isPlaying) {
      if (widget.isPlaying) {
        _controller.repeat();
      } else {
        _controller.stop();
      }
    }
  }

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return RepaintBoundary(
      child: SizedBox(
        width: widget.size,
        height: widget.size,
        child: AnimatedBuilder(
          animation: _controller,
          builder: (_, _) {
            final t = _controller.value * 2 * math.pi;
            final factors = widget.isPlaying
                ? <double>[
                    0.35 + 0.65 * (0.5 + 0.5 * math.sin(t)),
                    0.30 + 0.70 * (0.5 + 0.5 * math.sin(t + 2.1)),
                    0.35 + 0.65 * (0.5 + 0.5 * math.sin(t + 4.2)),
                  ]
                : const <double>[0.32, 0.52, 0.28];
            return Row(
              mainAxisAlignment: MainAxisAlignment.spaceBetween,
              crossAxisAlignment: CrossAxisAlignment.end,
              children: factors
                  .map(
                    (f) => Container(
                      width: (widget.size * 0.18).clamp(2.2, 3.0),
                      height: (widget.size * f).clamp(3.0, widget.size),
                      decoration: BoxDecoration(
                        color: widget.color,
                        borderRadius: BorderRadius.circular(2),
                      ),
                    ),
                  )
                  .toList(growable: false),
            );
          },
        ),
      ),
    );
  }
}
