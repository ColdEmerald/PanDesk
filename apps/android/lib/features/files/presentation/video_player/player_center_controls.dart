import 'package:material_ui/material_ui.dart';

import '../../../../app/theme/app_tokens.dart';

/// 零依赖锐利 `-15s` / `+15s` 圆形跳转按钮（基于 `Icons.replay_rounded` 水平镜像绘制）。
class Skip15Button extends StatelessWidget {
  const Skip15Button({
    super.key,
    required this.isForward,
    required this.size,
    required this.iconSize,
    required this.enabled,
    required this.onTap,
  });

  final bool isForward;
  final double size;
  final double iconSize;
  final bool enabled;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final arrowIcon = Icon(
      Icons.replay_rounded,
      color: Colors.white,
      size: iconSize,
    );
    return Opacity(
      opacity: enabled ? 1.0 : 0.35,
      child: Material(
        color: const Color(0x8C09111C),
        shape: CircleBorder(
          side: BorderSide(
            color: Colors.white.withValues(alpha: 0.16),
            width: 1,
          ),
        ),
        child: InkWell(
          customBorder: const CircleBorder(),
          onTap: enabled ? onTap : null,
          child: SizedBox(
            width: size,
            height: size,
            child: Stack(
              alignment: Alignment.center,
              children: [
                isForward
                    ? Transform.flip(flipX: true, child: arrowIcon)
                    : arrowIcon,
                Padding(
                  padding: const EdgeInsets.only(top: 2),
                  child: Text(
                    '15',
                    style: TextStyle(
                      color: Colors.white,
                      fontSize: iconSize * 0.36,
                      fontWeight: FontWeight.w800,
                      height: 1.0,
                      fontFeatures: const <FontFeature>[
                        FontFeature.tabularFigures(),
                      ],
                    ),
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// 画面中轴「后退 15s — 播放/暂停大圆钮 — 前进 15s」三键播控组。
/// 缓冲/未初始化时中心圆钮原地切换为加载圈，避免双圈重叠。
class PlayerCenterControls extends StatelessWidget {
  const PlayerCenterControls({
    super.key,
    required this.isPlaying,
    required this.isBuffering,
    required this.isInitialized,
    required this.centerSize,
    required this.centerIconSize,
    required this.skipSize,
    required this.skipIconSize,
    required this.gap,
    required this.onTogglePlay,
    required this.onSkipBackward,
    required this.onSkipForward,
  });

  final bool isPlaying;
  final bool isBuffering;
  final bool isInitialized;
  final double centerSize;
  final double centerIconSize;
  final double skipSize;
  final double skipIconSize;
  final double gap;
  final VoidCallback onTogglePlay;
  final VoidCallback onSkipBackward;
  final VoidCallback onSkipForward;

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final showSpinner = !isInitialized || isBuffering;

    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        Skip15Button(
          isForward: false,
          size: skipSize,
          iconSize: skipIconSize,
          enabled: isInitialized,
          onTap: onSkipBackward,
        ),
        SizedBox(width: gap),
        Material(
          color: const Color(0x9909111C),
          shape: CircleBorder(
            side: BorderSide(
              color: Colors.white.withValues(alpha: 0.22),
              width: 1.2,
            ),
          ),
          child: InkWell(
            customBorder: const CircleBorder(),
            onTap: isInitialized ? onTogglePlay : null,
            child: SizedBox(
              width: centerSize,
              height: centerSize,
              child: Center(
                child: showSpinner
                    ? SizedBox(
                        width: centerIconSize * 0.85,
                        height: centerIconSize * 0.85,
                        child: CircularProgressIndicator(
                          strokeWidth: 2.5,
                          color: tokens.accent,
                        ),
                      )
                    : Icon(
                        isPlaying
                            ? Icons.pause_rounded
                            : Icons.play_arrow_rounded,
                        color: Colors.white,
                        size: centerIconSize,
                      ),
              ),
            ),
          ),
        ),
        SizedBox(width: gap),
        Skip15Button(
          isForward: true,
          size: skipSize,
          iconSize: skipIconSize,
          enabled: isInitialized,
          onTap: onSkipForward,
        ),
      ],
    );
  }
}
