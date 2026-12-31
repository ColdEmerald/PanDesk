import 'dart:ui';

import 'package:material_ui/material_ui.dart';

import 'player_icons.dart';

/// 画面中轴「无框悬浮 -15s — 克制毛玻璃播放/暂停 — 无框悬浮 +15s」三键播控组。
/// 缓冲或未初始化时中心圆钮原地切换为细线加载环，避免双圈重叠。
class PlayerCenterControls extends StatefulWidget {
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
  State<PlayerCenterControls> createState() => _PlayerCenterControlsState();
}

class _PlayerCenterControlsState extends State<PlayerCenterControls> {
  bool _centerPressed = false;

  @override
  Widget build(BuildContext context) {
    final showSpinner = !widget.isInitialized || widget.isBuffering;

    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        SeekSecondsButton(
          isForward: false,
          size: widget.skipIconSize + 10,
          hitSize: widget.skipSize + 12,
          enabled: widget.isInitialized,
          onTap: widget.onSkipBackward,
        ),
        SizedBox(width: widget.gap),
        GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTapDown: widget.isInitialized
              ? (_) => setState(() => _centerPressed = true)
              : null,
          onTapUp: widget.isInitialized
              ? (_) {
                  setState(() => _centerPressed = false);
                  widget.onTogglePlay();
                }
              : null,
          onTapCancel: () {
            if (_centerPressed) setState(() => _centerPressed = false);
          },
          child: AnimatedScale(
            scale: _centerPressed ? 0.90 : 1.0,
            duration: const Duration(milliseconds: 110),
            curve: Curves.easeOutCubic,
            child: ClipOval(
              child: BackdropFilter(
                filter: ImageFilter.blur(sigmaX: 12, sigmaY: 12),
                child: Container(
                  width: widget.centerSize,
                  height: widget.centerSize,
                  decoration: BoxDecoration(
                    shape: BoxShape.circle,
                    color: const Color(0x42000000),
                    border: Border.all(
                      color: Colors.white.withValues(alpha: 0.12),
                      width: 0.6,
                    ),
                  ),
                  child: Center(
                    child: showSpinner
                        ? SizedBox(
                            width: widget.centerIconSize * 0.82,
                            height: widget.centerIconSize * 0.82,
                            child: const CircularProgressIndicator(
                              strokeWidth: 2.2,
                              color: Colors.white,
                            ),
                          )
                        : MorphingPlayPauseIcon(
                            isPlaying: widget.isPlaying,
                            size: widget.centerIconSize,
                            color: Colors.white,
                            withShadow: true,
                          ),
                  ),
                ),
              ),
            ),
          ),
        ),
        SizedBox(width: widget.gap),
        SeekSecondsButton(
          isForward: true,
          size: widget.skipIconSize + 10,
          hitSize: widget.skipSize + 12,
          enabled: widget.isInitialized,
          onTap: widget.onSkipForward,
        ),
      ],
    );
  }
}
