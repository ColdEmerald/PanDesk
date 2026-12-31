import 'dart:async';
import 'dart:io';

import 'package:material_ui/material_ui.dart';

import '../../../../app/theme/app_tokens.dart';
import '../../../../core/formatters.dart';
import '../../../../core/widgets/file_type_badge.dart';
import '../../../../src/rust/api.dart' as rust_api;
import '../../../../src/rust/dto.dart';

/// 网格卡片缩略图视觉类别（与 Rust 核心 `classify_thumb_eligibility` 保持一致）。
enum GridThumbKind {
  /// 图片：全幅顶贴封面。
  image,

  /// 视频：全幅顶贴封面 + 右下角播放角标。
  video,

  /// 文档/设计稿：浅底纸张内嵌封面 + 右下角格式角标。
  document,
}

const Set<String> _kImageExts = <String>{
  'jpg',
  'jpeg',
  'png',
  'webp',
  'gif',
  'bmp',
  'heic',
  'heif',
  'avif',
  'tif',
  'tiff',
  'dng',
  'raw',
};

const Set<String> _kVideoExts = <String>{
  'mp4',
  'mkv',
  'mov',
  'avi',
  'flv',
  'wmv',
  'webm',
  'm4v',
  'ts',
  'rmvb',
};

const Set<String> _kDocExts = <String>{
  'pdf',
  'doc',
  'docx',
  'ppt',
  'pptx',
  'xls',
  'xlsx',
  'psd',
  'ai',
  'epub',
};

const Set<String> _kBadgeFormats = <String>{
  'gif',
  'heic',
  'heif',
  'raw',
  'dng',
  'avif',
};

String _extractExt(String name) {
  final idx = name.lastIndexOf('.');
  if (idx <= 0 || idx == name.length - 1) return '';
  return name.substring(idx + 1).toLowerCase();
}

/// 判定文件是否应拉取网格缩略图（加密文件、目录与静态占位图标一律返回 `null`）。
GridThumbKind? classifyGridThumbKind(FileEntryDto entry) {
  if (entry.isDir || entry.isEncrypted || entry.sizeBytes == BigInt.zero) {
    return null;
  }
  final url = entry.thumbUrl?.trim() ?? '';
  if (!(url.startsWith('https://') || url.startsWith('http://'))) {
    return null;
  }
  if (url.contains('/static/') || url.contains('default_icon')) {
    return null;
  }
  final ext = _extractExt(entry.name);
  if (_kImageExts.contains(ext)) return GridThumbKind.image;
  if (_kVideoExts.contains(ext)) return GridThumbKind.video;
  if (_kDocExts.contains(ext)) return GridThumbKind.document;
  return null;
}

typedef ThumbLoadedCallback = void Function(
  BigInt fsId,
  String path,
  bool isLarge,
  int dirEpoch,
);

/// 支持真图缩略图（图片全幅、视频角标、文档纸张内嵌）与 500 图甩滑防抖的网格卡片组件。
class FileGridCard extends StatefulWidget {
  const FileGridCard({
    super.key,
    required this.entry,
    required this.large,
    required this.selected,
    required this.inSelectionMode,
    required this.dirEpoch,
    this.cachedPath,
    this.cachedIsLarge = false,
    required this.onThumbLoaded,
    required this.onTap,
    required this.onLongPress,
    required this.onMoreTap,
  });

  final FileEntryDto entry;
  final bool large;
  final bool selected;
  final bool inSelectionMode;
  final int dirEpoch;
  final String? cachedPath;
  final bool cachedIsLarge;
  final ThumbLoadedCallback onThumbLoaded;
  final VoidCallback onTap;
  final VoidCallback onLongPress;
  final VoidCallback onMoreTap;

  @override
  State<FileGridCard> createState() => _FileGridCardState();
}

class _FileGridCardState extends State<FileGridCard> {
  Timer? _deferTimer;
  bool _fetching = false;
  bool _failed = false;
  bool _loadedFromNetwork = false;
  bool _fadeShown = false;

  GridThumbKind? get _thumbKind => classifyGridThumbKind(widget.entry);

  bool get _needsFetch {
    if (_thumbKind == null || _failed || _fetching) return false;
    if (widget.cachedPath == null) return true;
    // 大图模式下若仅命中低清网格缓存，后台静默升级一次
    return widget.large && !widget.cachedIsLarge;
  }

  @override
  void initState() {
    super.initState();
    _fadeShown = widget.cachedPath != null;
    if (_needsFetch) {
      WidgetsBinding.instance.addPostFrameCallback((_) => _scheduleFetch());
    }
  }

  @override
  void didUpdateWidget(covariant FileGridCard oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.entry.fsId != widget.entry.fsId ||
        oldWidget.dirEpoch != widget.dirEpoch) {
      _deferTimer?.cancel();
      _fetching = false;
      _failed = false;
      _loadedFromNetwork = false;
      _fadeShown = widget.cachedPath != null;
      if (_needsFetch) {
        WidgetsBinding.instance.addPostFrameCallback((_) => _scheduleFetch());
      }
      return;
    }
    if (oldWidget.cachedPath == null && widget.cachedPath != null) {
      _fadeShown = !_loadedFromNetwork;
      if (_loadedFromNetwork && !_fadeShown) {
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (mounted) setState(() => _fadeShown = true);
        });
      }
    }
    if (oldWidget.large != widget.large && _needsFetch) {
      _scheduleFetch();
    }
  }

  @override
  void dispose() {
    _deferTimer?.cancel();
    super.dispose();
  }

  void _scheduleFetch() {
    if (!mounted || !_needsFetch) return;
    _deferTimer?.cancel();
    // 高速甩滑时延迟拉取，防止 500 张相册产生大量无效出屏请求
    if (Scrollable.recommendDeferredLoadingForContext(context)) {
      _deferTimer = Timer(const Duration(milliseconds: 120), _scheduleFetch);
      return;
    }
    unawaited(_startFetch());
  }

  Future<void> _startFetch() async {
    if (!mounted || !_needsFetch) return;
    final entry = widget.entry;
    final large = widget.large;
    final epoch = widget.dirEpoch;
    final hadCached = widget.cachedPath != null;
    _fetching = true;
    try {
      final path = await rust_api.fetchGridThumbnail(
        entry: entry,
        largeGrid: large,
      );
      if (!mounted ||
          epoch != widget.dirEpoch ||
          entry.fsId != widget.entry.fsId) {
        return;
      }
      if (path != null && path.isNotEmpty) {
        _loadedFromNetwork = !hadCached;
        widget.onThumbLoaded(entry.fsId, path, large, epoch);
        if (!hadCached) {
          WidgetsBinding.instance.addPostFrameCallback((_) {
            if (mounted) setState(() => _fadeShown = true);
          });
        }
      } else {
        _failed = true;
      }
    } catch (_) {
      _failed = true;
    } finally {
      _fetching = false;
    }
  }

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final textTheme = Theme.of(context).textTheme;
    final isDark = Theme.of(context).brightness == Brightness.dark;
    final entry = widget.entry;
    final large = widget.large;
    final kind = _thumbKind;
    final thumbPath = kind != null ? widget.cachedPath : null;
    final hasThumb = thumbPath != null && thumbPath.isNotEmpty;
    final ext = _extractExt(entry.name);

    final metaText = entry.isDir
        ? AppFormatters.formatUnixSeconds(entry.modifiedAt).split(' ').first
        : large
        ? '${AppFormatters.formatBigBytes(entry.sizeBytes)} · ${AppFormatters.formatUnixSeconds(entry.modifiedAt).split(' ').first}'
        : AppFormatters.formatBigBytes(entry.sizeBytes);

    final double badgeSize = large ? 54 : 42;
    final stageBg = isDark ? const Color(0xFF1F232B) : const Color(0xFFEEF1F5);

    Widget thumbLayer = const SizedBox.shrink();
    if (hasThumb && kind != null) {
      Widget imgWidget = Image.file(
        File(thumbPath),
        fit: kind == GridThumbKind.document ? BoxFit.contain : BoxFit.cover,
        cacheWidth: large ? 640 : 360,
        gaplessPlayback: true,
        filterQuality: FilterQuality.low,
        errorBuilder: (_, _, _) => const SizedBox.shrink(),
      );
      if (_loadedFromNetwork) {
        // 缓存命中 0ms 直出；网络新回填 150ms 轻淡入，且绝不包裹 Positioned（避免 Stack ParentDataWidget 异常）
        imgWidget = AnimatedOpacity(
          opacity: _fadeShown ? 1.0 : 0.0,
          duration: const Duration(milliseconds: 150),
          curve: Curves.easeOut,
          child: imgWidget,
        );
      }
      if (kind == GridThumbKind.document) {
        thumbLayer = Positioned.fill(
          child: Padding(
            padding: EdgeInsets.all(large ? 10 : 7),
            child: Center(
              child: DecoratedBox(
                decoration: BoxDecoration(
                  color: Colors.white,
                  borderRadius: BorderRadius.circular(5),
                  border: Border.all(
                    color: Colors.black.withValues(alpha: 0.12),
                    width: 0.5,
                  ),
                  boxShadow: [
                    BoxShadow(
                      color: Colors.black.withValues(alpha: 0.18),
                      blurRadius: 4,
                      offset: const Offset(0, 1),
                    ),
                  ],
                ),
                child: ClipRRect(
                  borderRadius: BorderRadius.circular(5),
                  child: imgWidget,
                ),
              ),
            ),
          ),
        );
      } else {
        thumbLayer = Positioned.fill(child: imgWidget);
      }
    }

    return Material(
      color: widget.selected ? tokens.accentSoftBg : tokens.panel,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(large ? 14 : 12),
        side: BorderSide(
          color: widget.selected ? tokens.accentBorder : tokens.borderSubtle,
          width: widget.selected ? 1.5 : 1.0,
        ),
      ),
      clipBehavior: Clip.antiAlias,
      child: InkWell(
        splashColor: tokens.accent.withValues(alpha: 0.10),
        onTap: widget.onTap,
        onLongPress: widget.onLongPress,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            AspectRatio(
              aspectRatio: 4 / 3,
              child: ColoredBox(
                color: stageBg,
                child: Stack(
                  fit: StackFit.expand,
                  children: [
                    Center(
                      child: FileTypeBadge(
                        category: entry.category,
                        isDir: entry.isDir,
                        isEncrypted: entry.isEncrypted,
                        size: badgeSize,
                      ),
                    ),
                    if (hasThumb) thumbLayer,
                    // 特殊图片格式左上角微标（GIF / HEIC / RAW）
                    if (hasThumb &&
                        kind == GridThumbKind.image &&
                        _kBadgeFormats.contains(ext))
                      Positioned(
                        top: 5,
                        left: 5,
                        child: Container(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 5,
                            vertical: 2,
                          ),
                          decoration: BoxDecoration(
                            color: const Color(0xA6000000),
                            borderRadius: BorderRadius.circular(4),
                          ),
                          child: Text(
                            ext.toUpperCase(),
                            style: const TextStyle(
                              color: Colors.white,
                              fontSize: 9,
                              fontWeight: FontWeight.w700,
                              height: 1.0,
                            ),
                          ),
                        ),
                      ),
                    // 视频封面右下角磨砂播放角标
                    if (hasThumb && kind == GridThumbKind.video)
                      Positioned(
                        right: 6,
                        bottom: 6,
                        child: Container(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 5,
                            vertical: 3,
                          ),
                          decoration: BoxDecoration(
                            color: const Color(0x9E000000),
                            borderRadius: BorderRadius.circular(999),
                          ),
                          child: const Icon(
                            Icons.play_arrow_rounded,
                            size: 14,
                            color: Colors.white,
                          ),
                        ),
                      ),
                    // 文档内嵌封面右下角格式徽章
                    if (hasThumb && kind == GridThumbKind.document)
                      Positioned(
                        right: 5,
                        bottom: 5,
                        child: _buildDocMiniBadge(ext),
                      ),
                    // 右上角多选对勾或更多菜单
                    Positioned(
                      top: 4,
                      right: 4,
                      child: widget.selected
                          ? Container(
                              width: 22,
                              height: 22,
                              decoration: BoxDecoration(
                                color: tokens.accent,
                                shape: BoxShape.circle,
                                border: Border.all(
                                  color: Colors.white.withValues(alpha: 0.7),
                                  width: 1,
                                ),
                              ),
                              child: Icon(
                                Icons.check_rounded,
                                color: tokens.onAccent,
                                size: 14,
                              ),
                            )
                          : (!widget.inSelectionMode
                                ? Material(
                                    color: hasThumb
                                        ? const Color(0x8A000000)
                                        : Colors.transparent,
                                    shape: const CircleBorder(),
                                    child: InkWell(
                                      customBorder: const CircleBorder(),
                                      onTap: widget.onMoreTap,
                                      child: Padding(
                                        padding: const EdgeInsets.all(4),
                                        child: Icon(
                                          Icons.more_horiz_rounded,
                                          size: 17,
                                          color: hasThumb
                                              ? Colors.white
                                              : tokens.textDim,
                                        ),
                                      ),
                                    ),
                                  )
                                : const SizedBox.shrink()),
                    ),
                  ],
                ),
              ),
            ),
            Expanded(
              child: Padding(
                padding: EdgeInsets.fromLTRB(
                  large ? 10 : 7,
                  large ? 8 : 6,
                  large ? 10 : 7,
                  large ? 8 : 6,
                ),
                child: Column(
                  mainAxisAlignment: MainAxisAlignment.center,
                  children: [
                    Text(
                      entry.name,
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                      textAlign: TextAlign.center,
                      style:
                          (large ? textTheme.bodySmall : textTheme.labelMedium)
                              ?.copyWith(
                                color: tokens.textPrimary,
                                fontSize: large ? 12 : 11,
                                fontWeight: FontWeight.w500,
                                height: 1.2,
                              ),
                    ),
                    const SizedBox(height: 2),
                    Text(
                      metaText,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      textAlign: TextAlign.center,
                      style: textTheme.labelSmall
                          ?.copyWith(
                            color: tokens.textDim,
                            fontSize: large ? 10.5 : 10,
                          )
                          .tabular,
                    ),
                  ],
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildDocMiniBadge(String ext) {
    final (String label, Color bg) = switch (ext) {
      'pdf' => ('P', const Color(0xFFE03E3E)),
      'doc' || 'docx' => ('W', const Color(0xFF2B6CB0)),
      'ppt' || 'pptx' => ('S', const Color(0xFFDD6B20)),
      'xls' || 'xlsx' => ('X', const Color(0xFF2F855A)),
      'psd' => ('Ps', const Color(0xFF3182CE)),
      'ai' => ('Ai', const Color(0xFFC05621)),
      _ => ('D', const Color(0xFF4A5568)),
    };
    return Container(
      width: 20,
      height: 20,
      alignment: Alignment.center,
      decoration: BoxDecoration(
        color: bg,
        borderRadius: BorderRadius.circular(5),
        boxShadow: [
          BoxShadow(color: Colors.black.withValues(alpha: 0.28), blurRadius: 3),
        ],
      ),
      child: Text(
        label,
        style: const TextStyle(
          color: Colors.white,
          fontSize: 10,
          fontWeight: FontWeight.w700,
          height: 1.0,
        ),
      ),
    );
  }
}
