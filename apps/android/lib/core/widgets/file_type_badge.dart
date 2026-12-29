import 'package:material_ui/material_ui.dart';

import '../../app/theme/app_tokens.dart';

/// 依据共享核心的文件分类标识渲染一致的柔和底色图标徽章。
class FileTypeBadge extends StatelessWidget {
  /// 构造文件类型徽章。
  const FileTypeBadge({
    super.key,
    required this.category,
    required this.isDir,
    this.isEncrypted = false,
    this.size = 42,
  });

  final String category;
  final bool isDir;
  final bool isEncrypted;
  final double size;

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final (IconData icon, Color tint) = _resolveVisual(tokens);

    return Container(
      width: size,
      height: size,
      decoration: BoxDecoration(
        color: tint.withValues(alpha: 0.14),
        borderRadius: AppRadius.borderM,
      ),
      child: Icon(icon, color: tint, size: size * 0.52),
    );
  }

  (IconData, Color) _resolveVisual(AppTokens tokens) {
    if (isEncrypted || category == 'encrypted') {
      return (Icons.enhanced_encryption_rounded, tokens.warning);
    }
    if (isDir || category == 'folder') {
      return (Icons.folder_rounded, tokens.brand);
    }
    return switch (category) {
      'image' => (Icons.image_rounded, tokens.info),
      'video' => (Icons.smart_display_rounded, tokens.accent),
      'audio' => (Icons.audiotrack_rounded, tokens.success),
      'document' => (Icons.description_rounded, tokens.brand),
      'archive' => (Icons.folder_zip_rounded, tokens.warning),
      _ => (Icons.insert_drive_file_rounded, tokens.textSecondary),
    };
  }
}
