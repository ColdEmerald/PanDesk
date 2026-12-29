import 'package:material_ui/material_ui.dart';

/// 严格对齐 `tokens/design-tokens.json` 的全局间距常量（8pt 网格）。
abstract final class AppSpacing {
  static const double xs = 4;
  static const double s = 8;
  static const double m = 12;
  static const double l = 16;
  static const double xl = 24;
  static const double xxl = 32;
  static const double xxxl = 48;

  /// Android 无障碍最小触控热区（48×48dp）。
  static const double minTouchTarget = 48;

  /// 移动端底部导航栏高度。
  static const double bottomNavHeight = 64;

  /// 移动端顶部栏高度。
  static const double topAppBarHeight = 56;
}

/// 严格对齐 `tokens/design-tokens.json` 的圆角常量。
abstract final class AppRadius {
  static const double xs = 4;
  static const double s = 6;
  static const double m = 8;
  static const double l = 12;
  static const double xl = 16;
  static const double pill = 999;

  static const BorderRadius borderXs = BorderRadius.all(Radius.circular(xs));
  static const BorderRadius borderS = BorderRadius.all(Radius.circular(s));
  static const BorderRadius borderM = BorderRadius.all(Radius.circular(m));
  static const BorderRadius borderL = BorderRadius.all(Radius.circular(l));
  static const BorderRadius borderXl = BorderRadius.all(Radius.circular(xl));
  static const BorderRadius borderPill = BorderRadius.all(
    Radius.circular(pill),
  );
}

/// 严格对齐 `tokens/design-tokens.json` 与 `MOTION_DESIGN.md` 的动效常量。
abstract final class AppMotion {
  static const Duration instant = Duration(milliseconds: 100);
  static const Duration fast = Duration(milliseconds: 160);
  static const Duration normal = Duration(milliseconds: 280);
  static const Duration slow = Duration(milliseconds: 380);
  static const Duration toastLifetime = Duration(milliseconds: 3200);

  static const Curve standard = Cubic(0.2, 0.0, 0.0, 1.0);
  static const Curve decelerate = Cubic(0.0, 0.0, 0.2, 1.0);
  static const Curve accelerate = Cubic(0.4, 0.0, 1.0, 1.0);

  /// 遵循 Reduced Motion：系统禁用动画时返回零时长。
  static Duration resolveDuration(BuildContext context, Duration target) {
    return MediaQuery.disableAnimationsOf(context) ? Duration.zero : target;
  }
}

/// 严格映射 `tokens/design-tokens.json` 与同源 GPUI 标杆项目的双端统一语义色板。
@immutable
class AppTokens extends ThemeExtension<AppTokens> {
  /// 构造一套完整的 PanDesk 语义色板。
  const AppTokens({
    required this.canvas,
    required this.panel,
    required this.surface,
    required this.surfaceHover,
    required this.surfaceActive,
    required this.surfaceSelected,
    required this.overlay,
    required this.border,
    required this.borderSubtle,
    required this.borderHairline,
    required this.borderHighlight,
    required this.textPrimary,
    required this.textSecondary,
    required this.textDim,
    required this.brand,
    required this.accent,
    required this.onAccent,
    required this.accentSoftBg,
    required this.accentBorder,
    required this.success,
    required this.warning,
    required this.danger,
    required this.info,
    required this.quotaVideo,
    required this.quotaImage,
    required this.quotaDoc,
    required this.quotaOther,
  });

  /// Deep Pool 深色主题（默认）。
  static const AppTokens dark = AppTokens(
    canvas: Color(0xFF0F1114),
    panel: Color(0xFF15181C),
    surface: Color(0xFF1D2127),
    surfaceHover: Color(0xFF262B33),
    surfaceActive: Color(0xFF2F353F),
    surfaceSelected: Color(0x1E4F8EF7),
    overlay: Color(0xFF22272E),
    border: Color(0xFF232830),
    borderSubtle: Color(0x0FFFFFFF),
    borderHairline: Color(0x0AFFFFFF),
    borderHighlight: Color(0x0CFFFFFF),
    textPrimary: Color(0xFFEEF2F7),
    textSecondary: Color(0xFF9AA4B2),
    textDim: Color(0xFF667080),
    brand: Color(0xFF4F8EF7),
    accent: Color(0xFF4F8EF7),
    onAccent: Color(0xFF0F1114),
    accentSoftBg: Color(0x1F4F8EF7),
    accentBorder: Color(0x4D4F8EF7),
    success: Color(0xFF34C77B),
    warning: Color(0xFFE5A53E),
    danger: Color(0xFFE85D5D),
    info: Color(0xFF56B4E9),
    quotaVideo: Color(0xFF4F8EF7),
    quotaImage: Color(0xFF34C77B),
    quotaDoc: Color(0xFF8B7CF6),
    quotaOther: Color(0xFF586272),
  );

  /// 浅色主题（品牌蓝微压深以保障白底 WCAG AA 对比度）。
  static const AppTokens light = AppTokens(
    canvas: Color(0xFFF1F3F6),
    panel: Color(0xFFFFFFFF),
    surface: Color(0xFFFFFFFF),
    surfaceHover: Color(0xFFE3E6EB),
    surfaceActive: Color(0xFFD7DBE1),
    surfaceSelected: Color(0x173B7DF0),
    overlay: Color(0xFFFFFFFF),
    border: Color(0xFFDCE1E8),
    borderSubtle: Color(0x140F1114),
    borderHairline: Color(0x0A0F1114),
    borderHighlight: Color(0xCCFFFFFF),
    textPrimary: Color(0xFF11161D),
    textSecondary: Color(0xFF4E5968),
    textDim: Color(0xFF828D9C),
    brand: Color(0xFF3B7DF0),
    accent: Color(0xFF3B7DF0),
    onAccent: Color(0xFFFFFFFF),
    accentSoftBg: Color(0x1A3B7DF0),
    accentBorder: Color(0x473B7DF0),
    success: Color(0xFF1E9E5D),
    warning: Color(0xFFC98218),
    danger: Color(0xFFD64545),
    info: Color(0xFF2589C7),
    quotaVideo: Color(0xFF3B7DF0),
    quotaImage: Color(0xFF1E9E5D),
    quotaDoc: Color(0xFF7363E8),
    quotaOther: Color(0xFF9AA4B2),
  );

  final Color canvas;
  final Color panel;
  final Color surface;
  final Color surfaceHover;
  final Color surfaceActive;
  final Color surfaceSelected;
  final Color overlay;
  final Color border;
  final Color borderSubtle;
  final Color borderHairline;
  final Color borderHighlight;
  final Color textPrimary;
  final Color textSecondary;
  final Color textDim;
  final Color brand;
  final Color accent;
  final Color onAccent;
  final Color accentSoftBg;
  final Color accentBorder;
  final Color success;
  final Color warning;
  final Color danger;
  final Color info;
  final Color quotaVideo;
  final Color quotaImage;
  final Color quotaDoc;
  final Color quotaOther;

  @override
  AppTokens copyWith({
    Color? canvas,
    Color? panel,
    Color? surface,
    Color? surfaceHover,
    Color? surfaceActive,
    Color? surfaceSelected,
    Color? overlay,
    Color? border,
    Color? borderSubtle,
    Color? borderHairline,
    Color? borderHighlight,
    Color? textPrimary,
    Color? textSecondary,
    Color? textDim,
    Color? brand,
    Color? accent,
    Color? onAccent,
    Color? accentSoftBg,
    Color? accentBorder,
    Color? success,
    Color? warning,
    Color? danger,
    Color? info,
    Color? quotaVideo,
    Color? quotaImage,
    Color? quotaDoc,
    Color? quotaOther,
  }) {
    return AppTokens(
      canvas: canvas ?? this.canvas,
      panel: panel ?? this.panel,
      surface: surface ?? this.surface,
      surfaceHover: surfaceHover ?? this.surfaceHover,
      surfaceActive: surfaceActive ?? this.surfaceActive,
      surfaceSelected: surfaceSelected ?? this.surfaceSelected,
      overlay: overlay ?? this.overlay,
      border: border ?? this.border,
      borderSubtle: borderSubtle ?? this.borderSubtle,
      borderHairline: borderHairline ?? this.borderHairline,
      borderHighlight: borderHighlight ?? this.borderHighlight,
      textPrimary: textPrimary ?? this.textPrimary,
      textSecondary: textSecondary ?? this.textSecondary,
      textDim: textDim ?? this.textDim,
      brand: brand ?? this.brand,
      accent: accent ?? this.accent,
      onAccent: onAccent ?? this.onAccent,
      accentSoftBg: accentSoftBg ?? this.accentSoftBg,
      accentBorder: accentBorder ?? this.accentBorder,
      success: success ?? this.success,
      warning: warning ?? this.warning,
      danger: danger ?? this.danger,
      info: info ?? this.info,
      quotaVideo: quotaVideo ?? this.quotaVideo,
      quotaImage: quotaImage ?? this.quotaImage,
      quotaDoc: quotaDoc ?? this.quotaDoc,
      quotaOther: quotaOther ?? this.quotaOther,
    );
  }

  @override
  AppTokens lerp(covariant ThemeExtension<AppTokens>? other, double t) {
    if (other is! AppTokens) return this;
    return AppTokens(
      canvas: Color.lerp(canvas, other.canvas, t) ?? canvas,
      panel: Color.lerp(panel, other.panel, t) ?? panel,
      surface: Color.lerp(surface, other.surface, t) ?? surface,
      surfaceHover:
          Color.lerp(surfaceHover, other.surfaceHover, t) ?? surfaceHover,
      surfaceActive:
          Color.lerp(surfaceActive, other.surfaceActive, t) ?? surfaceActive,
      surfaceSelected:
          Color.lerp(surfaceSelected, other.surfaceSelected, t) ??
          surfaceSelected,
      overlay: Color.lerp(overlay, other.overlay, t) ?? overlay,
      border: Color.lerp(border, other.border, t) ?? border,
      borderSubtle:
          Color.lerp(borderSubtle, other.borderSubtle, t) ?? borderSubtle,
      borderHairline:
          Color.lerp(borderHairline, other.borderHairline, t) ?? borderHairline,
      borderHighlight:
          Color.lerp(borderHighlight, other.borderHighlight, t) ??
          borderHighlight,
      textPrimary: Color.lerp(textPrimary, other.textPrimary, t) ?? textPrimary,
      textSecondary:
          Color.lerp(textSecondary, other.textSecondary, t) ?? textSecondary,
      textDim: Color.lerp(textDim, other.textDim, t) ?? textDim,
      brand: Color.lerp(brand, other.brand, t) ?? brand,
      accent: Color.lerp(accent, other.accent, t) ?? accent,
      onAccent: Color.lerp(onAccent, other.onAccent, t) ?? onAccent,
      accentSoftBg:
          Color.lerp(accentSoftBg, other.accentSoftBg, t) ?? accentSoftBg,
      accentBorder:
          Color.lerp(accentBorder, other.accentBorder, t) ?? accentBorder,
      success: Color.lerp(success, other.success, t) ?? success,
      warning: Color.lerp(warning, other.warning, t) ?? warning,
      danger: Color.lerp(danger, other.danger, t) ?? danger,
      info: Color.lerp(info, other.info, t) ?? info,
      quotaVideo: Color.lerp(quotaVideo, other.quotaVideo, t) ?? quotaVideo,
      quotaImage: Color.lerp(quotaImage, other.quotaImage, t) ?? quotaImage,
      quotaDoc: Color.lerp(quotaDoc, other.quotaDoc, t) ?? quotaDoc,
      quotaOther: Color.lerp(quotaOther, other.quotaOther, t) ?? quotaOther,
    );
  }
}

/// 等宽数字排版扩展（对标 Argus / FluxDown 遥测数字对齐规范）。
extension TabularTextStyle on TextStyle {
  TextStyle get tabular =>
      copyWith(fontFeatures: const <FontFeature>[FontFeature.tabularFigures()]);
}

/// 便捷访问当前上下文的 `AppTokens`。
extension AppTokensContext on BuildContext {
  /// 读取当前主题的 `AppTokens` 扩展，未注册时回退深色主题。
  AppTokens get tokens =>
      Theme.of(this).extension<AppTokens>() ?? AppTokens.dark;
}
