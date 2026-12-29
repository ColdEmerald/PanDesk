import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../app/app_controller.dart';
import '../../app/theme/app_tokens.dart';
import '../../src/rust/api.dart' as rust_api;
import '../../src/rust/dto.dart';
import '../formatters.dart';

/// 通用网盘目录选择器 BottomSheet（替代移动/转存/离线下载中的手动路径输入）。
class RemoteDirectoryPickerSheet extends StatefulWidget {
  /// 构造目录选择器。
  const RemoteDirectoryPickerSheet({
    super.key,
    required this.controller,
    required this.title,
    required this.confirmLabel,
    this.initialPath = '/',
    this.excludedPaths = const <String>{},
  });

  /// 全局应用控制器（用于读取收藏常用目录）。
  final AppController controller;

  /// 顶栏标题（例如「选择移动目标目录」）。
  final String title;

  /// 底部主确认按钮文案（例如「移动到此处」）。
  final String confirmLabel;

  /// 初始浏览路径。
  final String initialPath;

  /// 禁止选入的源目录集合（及其子目录）。
  final Set<String> excludedPaths;

  /// 以可拖拽底部弹窗打开目录选择器，返回选定路径或 `null`。
  static Future<String?> show(
    BuildContext context, {
    required AppController controller,
    required String title,
    required String confirmLabel,
    String initialPath = '/',
    Set<String> excludedPaths = const <String>{},
  }) {
    return showModalBottomSheet<String>(
      context: context,
      isScrollControlled: true,
      useSafeArea: true,
      showDragHandle: true,
      builder: (_) => RemoteDirectoryPickerSheet(
        controller: controller,
        title: title,
        confirmLabel: confirmLabel,
        initialPath: initialPath,
        excludedPaths: excludedPaths,
      ),
    );
  }

  @override
  State<RemoteDirectoryPickerSheet> createState() =>
      _RemoteDirectoryPickerSheetState();
}

class _RemoteDirectoryPickerSheetState
    extends State<RemoteDirectoryPickerSheet> {
  late String _currentPath;
  bool _loading = true;
  bool _creating = false;
  String? _error;
  List<FileEntryDto> _folders = const <FileEntryDto>[];
  int _navDirection = 1;
  int _loadSeq = 0;

  @override
  void initState() {
    super.initState();
    _currentPath = widget.initialPath.trim().isEmpty
        ? '/'
        : widget.initialPath.trim();
    unawaited(_loadFolders(_currentPath, direction: 0));
  }

  int _depth(String path) =>
      path.split('/').where((seg) => seg.isNotEmpty).length;

  bool _isExcluded(String candidatePath) {
    for (final raw in widget.excludedPaths) {
      final ex = raw.trim();
      if (ex.isEmpty) continue;
      if (candidatePath == ex || candidatePath.startsWith('$ex/')) {
        return true;
      }
    }
    return false;
  }

  Future<void> _loadFolders(String path, {int? direction}) async {
    final resolvedDir =
        direction ?? (_depth(path) < _depth(_currentPath) ? -1 : 1);
    final seq = ++_loadSeq;
    setState(() {
      _navDirection = resolvedDir;
      _currentPath = path;
      _loading = true;
      _error = null;
    });
    try {
      final res = await rust_api.listDirectory(
        path: path,
        sortField: 'name',
        sortOrder: 'asc',
      );
      if (!mounted || seq != _loadSeq) return;
      final onlyDirs = res.entries
          .where((e) => e.isDir)
          .toList(growable: false);
      setState(() {
        _currentPath = res.path;
        _folders = onlyDirs;
        _loading = false;
      });
    } catch (err) {
      if (!mounted || seq != _loadSeq) return;
      setState(() {
        _error = err.toString();
        _loading = false;
      });
    }
  }

  Future<void> _promptCreateFolder() async {
    final ctrl = TextEditingController();
    final name = await showDialog<String>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('新建文件夹'),
        content: TextField(
          controller: ctrl,
          autofocus: true,
          decoration: const InputDecoration(hintText: '输入新文件夹名称'),
          onSubmitted: (val) => Navigator.of(ctx).pop(val.trim()),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(ctx).pop(ctrl.text.trim()),
            child: const Text('创建并进入'),
          ),
        ],
      ),
    );
    ctrl.dispose();
    if (name == null || name.isEmpty || !mounted) return;

    setState(() => _creating = true);
    try {
      final created = await rust_api.createFolder(
        parentDir: _currentPath,
        name: name,
      );
      if (!mounted) return;
      HapticFeedback.lightImpact();
      await _loadFolders(created.path, direction: 1);
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('新建文件夹失败：$err')));
    } finally {
      if (mounted) setState(() => _creating = false);
    }
  }

  Future<void> _promptManualPath() async {
    final ctrl = TextEditingController(text: _currentPath);
    final next = await showDialog<String>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('手动编辑目标路径'),
        content: TextField(
          controller: ctrl,
          autofocus: true,
          decoration: const InputDecoration(hintText: '例如 /资料/归档'),
          onSubmitted: (v) => Navigator.of(ctx).pop(v.trim()),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(ctx).pop(ctrl.text.trim()),
            child: const Text('跳转'),
          ),
        ],
      ),
    );
    ctrl.dispose();
    if (next == null || next.isEmpty || !mounted) return;
    final normalized = next.startsWith('/') ? next : '/$next';
    unawaited(_loadFolders(normalized, direction: 0));
  }

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final textTheme = Theme.of(context).textTheme;
    final pinnedDirs = widget.controller.config?.pinnedDirs ?? const <String>[];
    final currentBlocked = _isExcluded(_currentPath);

    return DraggableScrollableSheet(
      initialChildSize: 0.72,
      minChildSize: 0.5,
      maxChildSize: 0.92,
      expand: false,
      builder: (ctx, scrollController) {
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(
                AppSpacing.l,
                0,
                AppSpacing.s,
                AppSpacing.xs,
              ),
              child: Row(
                children: [
                  Expanded(
                    child: Text(
                      widget.title,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: textTheme.titleLarge,
                    ),
                  ),
                  IconButton(
                    tooltip: '在此处新建文件夹',
                    onPressed: _creating ? null : _promptCreateFolder,
                    icon: _creating
                        ? const SizedBox(
                            width: 18,
                            height: 18,
                            child: CircularProgressIndicator(strokeWidth: 2),
                          )
                        : const Icon(Icons.create_new_folder_outlined),
                  ),
                ],
              ),
            ),
            _buildBreadcrumbs(tokens, textTheme),
            if (pinnedDirs.isNotEmpty) _buildPinnedChips(pinnedDirs, tokens),
            Divider(height: 1, color: tokens.borderHairline),
            Expanded(
              child: _buildFolderBody(scrollController, tokens, textTheme),
            ),
            Container(
              padding: const EdgeInsets.fromLTRB(
                AppSpacing.l,
                AppSpacing.m,
                AppSpacing.l,
                AppSpacing.l,
              ),
              decoration: BoxDecoration(
                color: tokens.panel,
                border: Border(top: BorderSide(color: tokens.borderSubtle)),
              ),
              child: SafeArea(
                top: false,
                child: Row(
                  children: [
                    Expanded(
                      child: InkWell(
                        borderRadius: AppRadius.borderS,
                        onTap: _promptManualPath,
                        child: Padding(
                          padding: const EdgeInsets.symmetric(
                            vertical: AppSpacing.xs,
                          ),
                          child: Column(
                            mainAxisSize: MainAxisSize.min,
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text(
                                currentBlocked ? '当前目录不可作为目标' : '目标路径（点击可编辑）',
                                style: textTheme.labelSmall?.copyWith(
                                  color: currentBlocked
                                      ? tokens.danger
                                      : tokens.textDim,
                                ),
                              ),
                              const SizedBox(height: 2),
                              Text(
                                _currentPath,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: textTheme.bodySmall?.copyWith(
                                  color: tokens.textPrimary,
                                  fontFamily: 'monospace',
                                ),
                              ),
                            ],
                          ),
                        ),
                      ),
                    ),
                    const SizedBox(width: AppSpacing.m),
                    FilledButton(
                      onPressed: currentBlocked
                          ? null
                          : () {
                              HapticFeedback.lightImpact();
                              Navigator.of(context).pop(_currentPath);
                            },
                      child: Text(widget.confirmLabel),
                    ),
                  ],
                ),
              ),
            ),
          ],
        );
      },
    );
  }

  Widget _buildBreadcrumbs(AppTokens tokens, TextTheme textTheme) {
    final segments = _currentPath
        .split('/')
        .where((s) => s.isNotEmpty)
        .toList(growable: false);
    final crumbs = <(String, String)>[('全部文件', '/')];
    var cursor = '';
    for (final seg in segments) {
      cursor = '$cursor/$seg';
      crumbs.add((seg, cursor));
    }

    return SizedBox(
      height: 38,
      child: ListView.separated(
        scrollDirection: Axis.horizontal,
        padding: const EdgeInsets.symmetric(horizontal: AppSpacing.l),
        itemCount: crumbs.length,
        separatorBuilder: (_, _) => Center(
          child: Icon(
            Icons.chevron_right_rounded,
            size: 16,
            color: tokens.textDim,
          ),
        ),
        itemBuilder: (_, idx) {
          final (label, path) = crumbs[idx];
          final isLast = idx == crumbs.length - 1;
          return InkWell(
            borderRadius: AppRadius.borderS,
            onTap: isLast
                ? null
                : () => unawaited(_loadFolders(path, direction: -1)),
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: AppSpacing.xs),
              child: Center(
                child: Text(
                  label,
                  style: textTheme.bodySmall?.copyWith(
                    color: isLast ? tokens.textPrimary : tokens.textSecondary,
                    fontWeight: isLast ? FontWeight.w600 : FontWeight.w400,
                  ),
                ),
              ),
            ),
          );
        },
      ),
    );
  }

  Widget _buildPinnedChips(List<String> pinnedDirs, AppTokens tokens) {
    return SizedBox(
      height: 38,
      child: ListView.separated(
        scrollDirection: Axis.horizontal,
        padding: const EdgeInsets.fromLTRB(
          AppSpacing.l,
          0,
          AppSpacing.l,
          AppSpacing.xs,
        ),
        itemCount: pinnedDirs.length,
        separatorBuilder: (_, _) => const SizedBox(width: AppSpacing.s),
        itemBuilder: (_, idx) {
          final dir = pinnedDirs[idx];
          final selected = dir == _currentPath;
          return ActionChip(
            visualDensity: VisualDensity.compact,
            avatar: Icon(
              Icons.push_pin_rounded,
              size: 13,
              color: selected ? tokens.accent : tokens.textSecondary,
            ),
            label: Text(AppFormatters.basename(dir)),
            backgroundColor: selected ? tokens.accentSoftBg : tokens.surface,
            side: BorderSide(
              color: selected ? tokens.accentBorder : tokens.borderSubtle,
            ),
            onPressed: () => unawaited(_loadFolders(dir, direction: 0)),
          );
        },
      ),
    );
  }

  Widget _buildFolderBody(
    ScrollController scrollController,
    AppTokens tokens,
    TextTheme textTheme,
  ) {
    final currentKey = ValueKey<String>(_currentPath);
    Widget inner;
    if (_loading) {
      inner = const Center(child: CircularProgressIndicator());
    } else if (_error != null) {
      inner = Center(
        child: Padding(
          padding: const EdgeInsets.all(AppSpacing.xl),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Text(
                '读取目录失败：$_error',
                textAlign: TextAlign.center,
                style: textTheme.bodySmall?.copyWith(color: tokens.danger),
              ),
              const SizedBox(height: AppSpacing.m),
              OutlinedButton(
                onPressed: () =>
                    unawaited(_loadFolders(_currentPath, direction: 0)),
                child: const Text('重试'),
              ),
            ],
          ),
        ),
      );
    } else if (_folders.isEmpty) {
      inner = Center(
        child: Text(
          '当前目录下没有子文件夹，可直接选定此目录',
          style: textTheme.bodySmall?.copyWith(color: tokens.textDim),
        ),
      );
    } else {
      inner = ListView.separated(
        controller: scrollController,
        itemCount: _folders.length,
        separatorBuilder: (_, _) =>
            Divider(height: 1, indent: 56, color: tokens.borderHairline),
        itemBuilder: (_, idx) {
          final folder = _folders[idx];
          final blocked = _isExcluded(folder.path);
          return ListTile(
            key: ValueKey<String>(folder.path),
            enabled: !blocked,
            leading: Icon(
              Icons.folder_rounded,
              color: blocked ? tokens.textDim : tokens.accent,
            ),
            title: Text(
              folder.name,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
            ),
            subtitle: blocked
                ? Text(
                    '不可移入自身',
                    style: textTheme.labelSmall?.copyWith(color: tokens.danger),
                  )
                : null,
            trailing: blocked
                ? null
                : Icon(Icons.chevron_right_rounded, color: tokens.textDim),
            onTap: blocked
                ? null
                : () => unawaited(_loadFolders(folder.path, direction: 1)),
          );
        },
      );
    }

    return ClipRect(
      child: AnimatedSwitcher(
        duration: AppMotion.resolveDuration(
          context,
          const Duration(milliseconds: 200),
        ),
        layoutBuilder: (currentChild, previousChildren) => Stack(
          alignment: Alignment.topCenter,
          fit: StackFit.expand,
          children: <Widget>[...previousChildren, ?currentChild],
        ),
        transitionBuilder: (child, animation) {
          if (_navDirection == 0) {
            return FadeTransition(opacity: animation, child: child);
          }
          final isIncoming = child.key == currentKey;
          final begin = isIncoming
              ? Offset(0.06 * _navDirection, 0)
              : Offset(-0.04 * _navDirection, 0);
          return FadeTransition(
            opacity: animation,
            child: SlideTransition(
              position: Tween<Offset>(
                begin: begin,
                end: Offset.zero,
              ).animate(animation),
              child: child,
            ),
          );
        },
        child: Material(
          key: currentKey,
          type: MaterialType.transparency,
          child: inner,
        ),
      ),
    );
  }
}
