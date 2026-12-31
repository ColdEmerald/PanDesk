import 'dart:ui';

import 'package:material_ui/material_ui.dart';

import '../../../../app/theme/app_tokens.dart';

/// 顶部居中轻盈磨砂胶囊 HUD（支持纯文案胶囊与亮度/音量进度条模式，绝不遮挡画面中心人脸）。
class TopFrostedPillHud extends StatelessWidget {
  const TopFrostedPillHud({
    super.key,
    required this.text,
    this.icon,
    this.iconColor,
    this.progress,
  });

  final String text;
  final IconData? icon;
  final Color? iconColor;

  /// 若非空（0.0 ~ 1.0），在图标与文字之间绘制一条 88dp 圆角细进度条（用于亮度/音量）。
  final double? progress;

  @override
  Widget build(BuildContext context) {
    final effectiveProgress = progress?.clamp(0.0, 1.0);
    return IgnorePointer(
      child: ClipRRect(
        borderRadius: BorderRadius.circular(999),
        child: BackdropFilter(
          filter: ImageFilter.blur(sigmaX: 14, sigmaY: 14),
          child: Container(
            height: 36,
            padding: const EdgeInsets.symmetric(horizontal: 14),
            decoration: BoxDecoration(
              color: const Color(0x9E0B111A),
              borderRadius: BorderRadius.circular(999),
              border: Border.all(
                color: Colors.white.withValues(alpha: 0.12),
                width: 0.6,
              ),
            ),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                if (icon != null) ...[
                  Icon(icon, size: 17, color: iconColor ?? Colors.white),
                  const SizedBox(width: 7),
                ],
                if (effectiveProgress != null) ...[
                  SizedBox(
                    width: 88,
                    height: 4,
                    child: ClipRRect(
                      borderRadius: BorderRadius.circular(999),
                      child: Stack(
                        children: [
                          const Positioned.fill(
                            child: ColoredBox(color: Colors.white24),
                          ),
                          Positioned.fill(
                            child: FractionallySizedBox(
                              alignment: Alignment.centerLeft,
                              widthFactor: effectiveProgress,
                              child: const ColoredBox(color: Colors.white),
                            ),
                          ),
                        ],
                      ),
                    ),
                  ),
                  const SizedBox(width: 8),
                ],
                Text(
                  text,
                  maxLines: 1,
                  style: const TextStyle(
                    color: Colors.white,
                    fontSize: 12.5,
                    fontWeight: FontWeight.w600,
                    height: 1.0,
                  ).tabular,
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// 左/右侧双击快退/快进时的半透明弧形柔光涟漪提示。
class DoubleTapSeekRipple extends StatelessWidget {
  const DoubleTapSeekRipple({
    super.key,
    required this.isForward,
    required this.secondsText,
  });

  final bool isForward;
  final String secondsText;

  @override
  Widget build(BuildContext context) {
    return IgnorePointer(
      child: Align(
        alignment: isForward ? Alignment.centerRight : Alignment.centerLeft,
        child: FractionallySizedBox(
          widthFactor: 0.36,
          heightFactor: 1.0,
          child: Container(
            decoration: BoxDecoration(
              gradient: RadialGradient(
                center: isForward
                    ? Alignment.centerRight
                    : Alignment.centerLeft,
                radius: 1.05,
                colors: <Color>[
                  Colors.white.withValues(alpha: 0.16),
                  Colors.white.withValues(alpha: 0.06),
                  Colors.transparent,
                ],
              ),
              borderRadius: isForward
                  ? const BorderRadius.horizontal(left: Radius.circular(180))
                  : const BorderRadius.horizontal(right: Radius.circular(180)),
            ),
            child: Center(
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Icon(
                    isForward
                        ? Icons.fast_forward_rounded
                        : Icons.fast_rewind_rounded,
                    color: Colors.white.withValues(alpha: 0.92),
                    size: 28,
                  ),
                  const SizedBox(height: 4),
                  Text(
                    secondsText,
                    style: const TextStyle(
                      color: Colors.white,
                      fontSize: 13,
                      fontWeight: FontWeight.w600,
                      shadows: <Shadow>[
                        Shadow(color: Color(0x88000000), blurRadius: 6),
                      ],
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
