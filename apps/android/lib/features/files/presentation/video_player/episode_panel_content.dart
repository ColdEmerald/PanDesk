import 'package:material_ui/material_ui.dart';

import '../../../../app/theme/app_tokens.dart';
import '../../../../core/formatters.dart';
import '../../../../src/rust/dto.dart';
import 'episode_sorter.dart';
import 'playing_equalizer_bars.dart';

/// 横竖屏共享的核心选集面板（列表 / 宫格双视图、自然排序正倒序、连播策略、搜索筛选与分段快跳）。
class EpisodePanelContent extends StatelessWidget {
  const EpisodePanelContent({
    super.key,
    required this.episodes,
    required this.displayIndexByPath,
    required this.totalCount,
    required this.currentPath,
    required this.watchedPaths,
    required this.isPlaying,
    required this.isCompactDrawer,
    required this.isReversed,
    required this.viewMode,
    required this.playMode,
    required this.searchQuery,
    required this.showSearchBar,
    required this.scrollController,
    required this.searchController,
    required this.searchFocusNode,
    required this.onSelectEpisode,
    required this.onToggleReverse,
    required this.onToggleViewMode,
    required this.onCyclePlayMode,
    required this.onLocateCurrent,
    required this.onToggleSearch,
    required this.onSearchChanged,
    this.onClose,
  });

  final List<FileEntryDto> episodes;
  final Map<String, int> displayIndexByPath;
  final int totalCount;
  final String currentPath;
  final Set<String> watchedPaths;
  final bool isPlaying;
  final bool isCompactDrawer;
  final bool isReversed;
  final EpisodeViewMode viewMode;
  final EpisodePlayMode playMode;
  final String searchQuery;
  final bool showSearchBar;
  final ScrollController scrollController;
  final TextEditingController searchController;
  final FocusNode searchFocusNode;
  final ValueChanged<FileEntryDto> onSelectEpisode;
  final VoidCallback onToggleReverse;
  final VoidCallback onToggleViewMode;
  final VoidCallback onCyclePlayMode;
  final VoidCallback onLocateCurrent;
  final VoidCallback onToggleSearch;
  final ValueChanged<String> onSearchChanged;
  final VoidCallback? onClose;

  static const int segmentSize = 30;
  static const double gridTileHeight = 48.0;
  static const double gridSpacing = 8.0;

  double get _listItemExtent => isCompactDrawer ? 58.0 : 68.0;
  int get _gridCrossAxisCount => isCompactDrawer ? 4 : 5;

  void _jumpToSegment(int segmentIndex) {
    if (!scrollController.hasClients) return;
    final targetItem = segmentIndex * segmentSize;
    final row = targetItem ~/ _gridCrossAxisCount;
    const pitch = gridTileHeight + gridSpacing;
    final rawOffset = row * pitch;
    final maxExtent = scrollController.position.maxScrollExtent;
    scrollController.animateTo(
      rawOffset.clamp(0.0, maxExtent),
      duration: const Duration(milliseconds: 220),
      curve: Curves.easeOutCubic,
    );
  }

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final activeNum = displayIndexByPath[currentPath] ?? 1;
    final showSegments =
        episodes.length > segmentSize && viewMode == EpisodeViewMode.grid;
    final segmentCount = (episodes.length + segmentSize - 1) ~/ segmentSize;

    return Column(
      children: [
        Padding(
          padding: EdgeInsets.fromLTRB(
            AppSpacing.m,
            isCompactDrawer ? AppSpacing.s : AppSpacing.xs,
            AppSpacing.xs,
            0,
          ),
          child: Row(
            children: [
              Text(
                '选集',
                style: TextStyle(
                  color: tokens.textPrimary,
                  fontSize: isCompactDrawer ? 14.5 : 15.5,
                  fontWeight: FontWeight.w600,
                ),
              ),
              const SizedBox(width: 6),
              Text(
                '($activeNum/$totalCount)',
                style: TextStyle(color: tokens.textDim, fontSize: 12.5).tabular,
              ),
              const Spacer(),
              IconButton(
                visualDensity: VisualDensity.compact,
                tooltip: '定位到当前播放',
                icon: Icon(
                  Icons.my_location_rounded,
                  size: 18,
                  color: tokens.accent,
                ),
                onPressed: onLocateCurrent,
              ),
              IconButton(
                visualDensity: VisualDensity.compact,
                tooltip: viewMode == EpisodeViewMode.list ? '切换宫格视图' : '切换列表视图',
                icon: Icon(
                  viewMode == EpisodeViewMode.list
                      ? Icons.grid_view_rounded
                      : Icons.view_list_rounded,
                  size: 19,
                  color: tokens.textSecondary,
                ),
                onPressed: onToggleViewMode,
              ),
              IconButton(
                visualDensity: VisualDensity.compact,
                tooltip: isReversed ? '切换为正序' : '切换为倒序',
                icon: Icon(
                  isReversed ? Icons.north_rounded : Icons.south_rounded,
                  size: 19,
                  color: tokens.textSecondary,
                ),
                onPressed: onToggleReverse,
              ),
              if (onClose != null)
                IconButton(
                  visualDensity: VisualDensity.compact,
                  tooltip: '收起选集',
                  icon: Icon(
                    Icons.close_rounded,
                    size: 20,
                    color: tokens.textSecondary,
                  ),
                  onPressed: onClose,
                ),
            ],
          ),
        ),
        Padding(
          padding: const EdgeInsets.fromLTRB(
            AppSpacing.m,
            AppSpacing.xs,
            AppSpacing.m,
            AppSpacing.s,
          ),
          child: Row(
            children: [
              Material(
                color: tokens.accentSoftBg,
                shape: RoundedRectangleBorder(
                  borderRadius: AppRadius.borderPill,
                  side: BorderSide(color: tokens.accentBorder),
                ),
                child: InkWell(
                  customBorder: const StadiumBorder(),
                  onTap: onCyclePlayMode,
                  child: Padding(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 10,
                      vertical: 5,
                    ),
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Icon(playMode.icon, size: 15, color: tokens.accent),
                        const SizedBox(width: 4),
                        Text(
                          playMode.label,
                          style: TextStyle(
                            fontSize: 11.5,
                            fontWeight: FontWeight.w600,
                            color: tokens.accent,
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
              const SizedBox(width: AppSpacing.s),
              Expanded(
                child: showSearchBar
                    ? SizedBox(
                        height: 32,
                        child: TextField(
                          controller: searchController,
                          focusNode: searchFocusNode,
                          textInputAction: TextInputAction.search,
                          onChanged: onSearchChanged,
                          style: TextStyle(
                            fontSize: 12.5,
                            color: tokens.textPrimary,
                          ),
                          decoration: InputDecoration(
                            hintText: '筛选集数/标题...',
                            hintStyle: TextStyle(
                              fontSize: 12,
                              color: tokens.textDim,
                            ),
                            isDense: true,
                            contentPadding: const EdgeInsets.symmetric(
                              horizontal: 10,
                              vertical: 6,
                            ),
                            prefixIcon: Icon(
                              Icons.search_rounded,
                              size: 16,
                              color: tokens.textDim,
                            ),
                            suffixIcon: IconButton(
                              padding: EdgeInsets.zero,
                              iconSize: 15,
                              icon: Icon(
                                Icons.close_rounded,
                                color: tokens.textDim,
                              ),
                              onPressed: onToggleSearch,
                            ),
                            filled: true,
                            fillColor: tokens.surfaceHover,
                            border: OutlineInputBorder(
                              borderRadius: AppRadius.borderPill,
                              borderSide: BorderSide(
                                color: tokens.borderSubtle,
                              ),
                            ),
                            enabledBorder: OutlineInputBorder(
                              borderRadius: AppRadius.borderPill,
                              borderSide: BorderSide(
                                color: tokens.borderSubtle,
                              ),
                            ),
                            focusedBorder: OutlineInputBorder(
                              borderRadius: AppRadius.borderPill,
                              borderSide: BorderSide(
                                color: tokens.accentBorder,
                              ),
                            ),
                          ),
                        ),
                      )
                    : Align(
                        alignment: Alignment.centerRight,
                        child: InkWell(
                          borderRadius: AppRadius.borderPill,
                          onTap: onToggleSearch,
                          child: Container(
                            padding: const EdgeInsets.symmetric(
                              horizontal: 10,
                              vertical: 5,
                            ),
                            decoration: BoxDecoration(
                              color: tokens.surfaceHover.withValues(alpha: 0.7),
                              borderRadius: AppRadius.borderPill,
                              border: Border.all(color: tokens.borderSubtle),
                            ),
                            child: Row(
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                Icon(
                                  Icons.search_rounded,
                                  size: 14,
                                  color: tokens.textSecondary,
                                ),
                                const SizedBox(width: 4),
                                Text(
                                  searchQuery.isEmpty ? '筛选' : searchQuery,
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                  style: TextStyle(
                                    fontSize: 11.5,
                                    color: tokens.textSecondary,
                                  ),
                                ),
                              ],
                            ),
                          ),
                        ),
                      ),
              ),
            ],
          ),
        ),
        if (showSegments)
          SizedBox(
            height: 34,
            child: ListView.separated(
              scrollDirection: Axis.horizontal,
              padding: const EdgeInsets.fromLTRB(
                AppSpacing.m,
                0,
                AppSpacing.m,
                AppSpacing.xs,
              ),
              itemCount: segmentCount,
              separatorBuilder: (_, _) => const SizedBox(width: 6),
              itemBuilder: (_, segIdx) {
                final start = segIdx * segmentSize + 1;
                final end = ((segIdx + 1) * segmentSize).clamp(
                  start,
                  episodes.length,
                );
                return ActionChip(
                  visualDensity: VisualDensity.compact,
                  materialTapTargetSize: MaterialTapTargetSize.shrinkWrap,
                  padding: const EdgeInsets.symmetric(horizontal: 6),
                  backgroundColor: tokens.surfaceHover,
                  side: BorderSide(color: tokens.borderSubtle),
                  label: Text(
                    '$start-$end',
                    style: TextStyle(
                      fontSize: 11,
                      color: tokens.textSecondary,
                    ).tabular,
                  ),
                  onPressed: () => _jumpToSegment(segIdx),
                );
              },
            ),
          ),
        Divider(height: 1, color: tokens.borderSubtle),
        Expanded(
          child: episodes.isEmpty
              ? Center(
                  child: Text(
                    '未找到匹配的集数',
                    style: TextStyle(fontSize: 13, color: tokens.textDim),
                  ),
                )
              : viewMode == EpisodeViewMode.list
              ? _buildListView(tokens)
              : _buildGridView(tokens),
        ),
      ],
    );
  }

  Widget _buildListView(AppTokens tokens) {
    return ListView.builder(
      controller: scrollController,
      itemExtent: _listItemExtent,
      addAutomaticKeepAlives: false,
      addRepaintBoundaries: true,
      padding: EdgeInsets.only(bottom: isCompactDrawer ? AppSpacing.m : 24),
      itemCount: episodes.length,
      itemBuilder: (_, idx) {
        final item = episodes[idx];
        final isActive = item.path == currentPath;
        final isWatched = watchedPaths.contains(item.path);
        final numLabel = (displayIndexByPath[item.path] ?? (idx + 1))
            .toString()
            .padLeft(2, '0');
        final cleanTitle = stripFileExtension(item.name);
        final extBadge = extractFileExtBadge(item.name);

        return InkWell(
          key: ValueKey<String>(item.path),
          onTap: () => onSelectEpisode(item),
          child: Container(
            decoration: BoxDecoration(
              color: isActive ? tokens.accentSoftBg : Colors.transparent,
              border: Border(
                left: BorderSide(
                  width: 3,
                  color: isActive ? tokens.accent : Colors.transparent,
                ),
                bottom: BorderSide(width: 0.6, color: tokens.borderHairline),
              ),
            ),
            padding: const EdgeInsets.symmetric(horizontal: AppSpacing.m),
            child: Row(
              children: [
                Container(
                  width: 36,
                  height: 36,
                  alignment: Alignment.center,
                  decoration: BoxDecoration(
                    color: isActive
                        ? tokens.accent.withValues(alpha: 0.16)
                        : tokens.surfaceHover.withValues(alpha: 0.7),
                    borderRadius: BorderRadius.circular(10),
                    border: Border.all(
                      color: isActive
                          ? tokens.accentBorder
                          : tokens.borderSubtle,
                    ),
                  ),
                  child: isActive
                      ? PlayingEqualizerBars(
                          isPlaying: isPlaying,
                          color: tokens.accent,
                          size: 14,
                        )
                      : Stack(
                          clipBehavior: Clip.none,
                          children: [
                            Text(
                              numLabel,
                              style: TextStyle(
                                fontSize: 12,
                                fontWeight: FontWeight.w600,
                                color: isWatched
                                    ? tokens.textDim
                                    : tokens.textSecondary,
                              ).tabular,
                            ),
                            if (isWatched)
                              Positioned(
                                right: -7,
                                top: -5,
                                child: Icon(
                                  Icons.check_circle_rounded,
                                  size: 11,
                                  color: tokens.success,
                                ),
                              ),
                          ],
                        ),
                ),
                const SizedBox(width: AppSpacing.m),
                Expanded(
                  child: Column(
                    mainAxisAlignment: MainAxisAlignment.center,
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        cleanTitle,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(
                          fontSize: isCompactDrawer ? 13 : 13.8,
                          fontWeight: isActive
                              ? FontWeight.w600
                              : FontWeight.w500,
                          color: isActive
                              ? tokens.accent
                              : isWatched
                              ? tokens.textSecondary
                              : tokens.textPrimary,
                        ),
                      ),
                      const SizedBox(height: 3),
                      Row(
                        children: [
                          Text(
                            AppFormatters.formatBigBytes(item.sizeBytes),
                            style: TextStyle(
                              fontSize: 11,
                              color: tokens.textDim,
                            ).tabular,
                          ),
                          const SizedBox(width: 6),
                          Container(
                            padding: const EdgeInsets.symmetric(
                              horizontal: 5,
                              vertical: 1,
                            ),
                            decoration: BoxDecoration(
                              color: const Color(0xFF18293D),
                              borderRadius: BorderRadius.circular(4),
                            ),
                            child: Text(
                              extBadge,
                              style: const TextStyle(
                                fontSize: 9.5,
                                fontWeight: FontWeight.w600,
                                color: Color(0xFF7DD3FC),
                              ),
                            ),
                          ),
                          if (isActive) ...[
                            const SizedBox(width: 6),
                            Text(
                              isPlaying ? '正在播放' : '已暂停',
                              style: TextStyle(
                                fontSize: 10.5,
                                fontWeight: FontWeight.w600,
                                color: tokens.accent,
                              ),
                            ),
                          ],
                        ],
                      ),
                    ],
                  ),
                ),
              ],
            ),
          ),
        );
      },
    );
  }

  Widget _buildGridView(AppTokens tokens) {
    return GridView.builder(
      controller: scrollController,
      addAutomaticKeepAlives: false,
      addRepaintBoundaries: true,
      padding: EdgeInsets.fromLTRB(
        AppSpacing.m,
        AppSpacing.m,
        AppSpacing.m,
        isCompactDrawer ? AppSpacing.m : 24,
      ),
      gridDelegate: SliverGridDelegateWithFixedCrossAxisCount(
        crossAxisCount: _gridCrossAxisCount,
        mainAxisExtent: gridTileHeight,
        mainAxisSpacing: gridSpacing,
        crossAxisSpacing: gridSpacing,
      ),
      itemCount: episodes.length,
      itemBuilder: (_, idx) {
        final item = episodes[idx];
        final isActive = item.path == currentPath;
        final isWatched = watchedPaths.contains(item.path);
        final numLabel = (displayIndexByPath[item.path] ?? (idx + 1))
            .toString()
            .padLeft(2, '0');

        return Tooltip(
          message: item.name,
          child: Material(
            color: isActive
                ? tokens.accentSoftBg
                : tokens.surfaceHover.withValues(alpha: 0.72),
            shape: RoundedRectangleBorder(
              borderRadius: AppRadius.borderM,
              side: BorderSide(
                width: isActive ? 1.4 : 0.8,
                color: isActive ? tokens.accent : tokens.borderSubtle,
              ),
            ),
            child: InkWell(
              borderRadius: AppRadius.borderM,
              onTap: () => onSelectEpisode(item),
              child: Stack(
                alignment: Alignment.center,
                children: [
                  if (isActive)
                    Row(
                      mainAxisAlignment: MainAxisAlignment.center,
                      children: [
                        PlayingEqualizerBars(
                          isPlaying: isPlaying,
                          color: tokens.accent,
                          size: 11,
                        ),
                        const SizedBox(width: 4),
                        Text(
                          numLabel,
                          style: TextStyle(
                            fontSize: 12.5,
                            fontWeight: FontWeight.w700,
                            color: tokens.accent,
                          ).tabular,
                        ),
                      ],
                    )
                  else
                    Text(
                      numLabel,
                      style: TextStyle(
                        fontSize: 13,
                        fontWeight: FontWeight.w600,
                        color: isWatched ? tokens.textDim : tokens.textPrimary,
                      ).tabular,
                    ),
                  if (isWatched && !isActive)
                    Positioned(
                      right: 5,
                      top: 5,
                      child: Container(
                        width: 6,
                        height: 6,
                        decoration: BoxDecoration(
                          color: tokens.success,
                          shape: BoxShape.circle,
                        ),
                      ),
                    ),
                ],
              ),
            ),
          ),
        );
      },
    );
  }
}
