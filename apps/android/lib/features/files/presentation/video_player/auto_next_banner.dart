import 'package:material_ui/material_ui.dart';

import '../../../../app/theme/app_tokens.dart';

/// 播放完当前集后在控制条上方展示的 3 秒自动连播倒计时提示条。
class AutoNextBanner extends StatelessWidget {
  const AutoNextBanner({
    super.key,
    required this.nextTitle,
    required this.countdownSeconds,
    required this.onPlayNow,
    required this.onCancel,
  });

  final String nextTitle;
  final int countdownSeconds;
  final VoidCallback onPlayNow;
  final VoidCallback onCancel;

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    return Material(
      color: const Color(0xE60D1520),
      shape: RoundedRectangleBorder(
        borderRadius: AppRadius.borderM,
        side: BorderSide(color: tokens.accentBorder.withValues(alpha: 0.7)),
      ),
      child: Padding(
        padding: const EdgeInsets.fromLTRB(
          AppSpacing.m,
          AppSpacing.xs,
          AppSpacing.xs,
          AppSpacing.xs,
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Icon(Icons.skip_next_rounded, size: 18, color: tokens.accent),
            const SizedBox(width: AppSpacing.xs),
            Flexible(
              child: Text(
                '${countdownSeconds}s 后播放下一集：$nextTitle',
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: const TextStyle(
                  color: Colors.white,
                  fontSize: 12.5,
                  fontWeight: FontWeight.w500,
                ).tabular,
              ),
            ),
            const SizedBox(width: AppSpacing.s),
            TextButton(
              style: TextButton.styleFrom(
                visualDensity: VisualDensity.compact,
                foregroundColor: tokens.accent,
                padding: const EdgeInsets.symmetric(horizontal: AppSpacing.s),
              ),
              onPressed: onPlayNow,
              child: const Text(
                '立即播放',
                style: TextStyle(fontSize: 12.5, fontWeight: FontWeight.w600),
              ),
            ),
            TextButton(
              style: TextButton.styleFrom(
                visualDensity: VisualDensity.compact,
                foregroundColor: Colors.white70,
                padding: const EdgeInsets.symmetric(horizontal: AppSpacing.s),
              ),
              onPressed: onCancel,
              child: const Text('取消', style: TextStyle(fontSize: 12.5)),
            ),
          ],
        ),
      ),
    );
  }
}
