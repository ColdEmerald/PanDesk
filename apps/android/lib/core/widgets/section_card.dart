import 'package:material_ui/material_ui.dart';

import '../../app/theme/app_tokens.dart';

/// 遵循 8pt 网格与 `AppTokens` 的标准移动端卡片容器。
class SectionCard extends StatelessWidget {
  /// 构造分组卡片。
  const SectionCard({
    super.key,
    required this.child,
    this.padding = const EdgeInsets.all(AppSpacing.l),
  });

  final Widget child;
  final EdgeInsetsGeometry padding;

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    return DecoratedBox(
      decoration: BoxDecoration(
        color: tokens.surface,
        borderRadius: AppRadius.borderL,
        border: Border.all(color: tokens.border, width: 1),
      ),
      child: Padding(padding: padding, child: child),
    );
  }
}
