import 'dart:async';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../core/formatters.dart';
import '../../../core/widgets/empty_state_view.dart';
import '../../../core/widgets/file_type_badge.dart';
import '../../../core/widgets/telemetry_widgets.dart';
import '../../../src/rust/api.dart' as rust_api;
import '../../../src/rust/dto.dart';
import '../../account/presentation/login_sheet.dart';
import 'file_preview_page.dart';
import 'recycle_bin_page.dart';

/// 移动端全部文件浏览与管理主页（支持面包屑、分类筛选、搜索、上传/下载/分享/重命名/移动/删除与回收站）。
class FilesPage extends StatefulWidget {
  const FilesPage({super.key, required this.controller});

  final AppController controller;

  @override
  State<FilesPage> createState() => _FilesPageState();
}

class _FilesPageState extends State<FilesPage> {
  String _currentPath = '/';
  String _sortField = 'name';
  String _sortOrder = 'asc';
  String _categoryFilter = 'all';

  bool _searchMode = false;
  final TextEditingController _searchController = TextEditingController();
  bool _loading = false;
  String? _error;
  List<FileEntryDto> _entries = const <FileEntryDto>[];
  BigInt _lastEpoch = BigInt.from(-1);

  static const List<(String, String)> _categories = <(String, String)>[
    ('all', '全部'),
    ('image', '图片'),
    ('video', '视频'),
    ('document', '文档'),
    ('audio', '音频'),
    ('archive', '压缩包'),
    ('encrypted', '加密'),
  ];

  @override
  void initState() {
    super.initState();
    widget.controller.addListener(_onControllerChanged);
    _lastEpoch = widget.controller.switchEpoch;
    if (widget.controller.hasAccount) {
      unawaited(_loadDirectory('/'));
    }
  }

  @override
  void dispose() {
    widget.controller.removeListener(_onControllerChanged);
    _searchController.dispose();
    super.dispose();
  }

  void _onControllerChanged() {
    if (!mounted) return;
    if (widget.controller.switchEpoch != _lastEpoch) {
      _lastEpoch = widget.controller.switchEpoch;
      if (widget.controller.hasAccount) {
        _searchMode = false;
        _searchController.clear();
        unawaited(_loadDirectory('/'));
      } else {
        setState(() {
          _entries = const <FileEntryDto>[];
          _currentPath = '/';
          _error = null;
        });
      }
    }
  }

  Future<void> _loadDirectory(String path) async {
    if (!widget.controller.hasAccount) return;
    setState(() {
      _loading = true;
      _error = null;
      _currentPath = path;
      _searchMode = false;
    });
    try {
      final res = await rust_api.listDirectory(
        path: path,
        sortField: _sortField,
        sortOrder: _sortOrder,
      );
      if (!mounted) return;
      setState(() {
        _currentPath = res.path;
        _entries = res.entries;
        _loading = false;
      });
    } catch (err) {
      if (!mounted) return;
      setState(() {
        _error = err.toString();
        _loading = false;
      });
    }
  }

  Future<void> _runSearch(String keyword) async {
    final trimmed = keyword.trim();
    if (trimmed.isEmpty) {
      await _loadDirectory(_currentPath);
      return;
    }
    setState(() {
      _loading = true;
      _error = null;
      _searchMode = true;
    });
    try {
      final res = await rust_api.searchFiles(keyword: trimmed);
      if (!mounted) return;
      setState(() {
        _entries = res;
        _loading = false;
      });
    } catch (err) {
      if (!mounted) return;
      setState(() {
        _error = err.toString();
        _loading = false;
      });
    }
  }

  List<FileEntryDto> get _visibleEntries {
    if (_categoryFilter == 'all') return _entries;
    return _entries
        .where((e) {
          if (_categoryFilter == 'encrypted') {
            return e.isEncrypted || e.category == 'encrypted';
          }
          return e.category == _categoryFilter;
        })
        .toList(growable: false);
  }

  String _parentOf(String path) {
    if (path == '/' || path.isEmpty) return '/';
    final idx = path.lastIndexOf('/');
    if (idx <= 0) return '/';
    return path.substring(0, idx);
  }

  Future<void> _pickAndUploadFiles() async {
    if (!widget.controller.hasAccount) return;
    final picked = await FilePicker.platform.pickFiles(allowMultiple: true);
    if (picked == null || !mounted) return;
    final localPaths = picked.files
        .map((f) => f.path)
        .whereType<String>()
        .where((p) => p.isNotEmpty)
        .toList(growable: false);
    if (localPaths.isEmpty) return;

    try {
      final count = await widget.controller.enqueueUploadFiles(
        localPaths,
        _currentPath,
      );
      if (!mounted) return;
      HapticFeedback.lightImpact();
      ScaffoldMessenger.of(
        context,
      ).showSnackBar(SnackBar(content: Text('已将 $count 个文件加入上传队列（支持秒传与分片续传）')));
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('上传入队失败：$err')));
    }
  }

  Future<void> _promptCreateFolder() async {
    final textCtrl = TextEditingController();
    final name = await showDialog<String>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('新建文件夹'),
        content: TextField(
          controller: textCtrl,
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
            onPressed: () => Navigator.of(ctx).pop(textCtrl.text.trim()),
            child: const Text('创建'),
          ),
        ],
      ),
    );
    textCtrl.dispose();
    if (name == null || name.isEmpty || !mounted) return;

    try {
      await rust_api.createFolder(parentDir: _currentPath, name: name);
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('已创建文件夹：$name')));
      await _loadDirectory(_currentPath);
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('新建文件夹失败：$err')));
    }
  }

  Future<void> _showEntryActions(FileEntryDto entry) async {
    final tokens = context.tokens;
    await showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      useSafeArea: true,
      showDragHandle: true,
      builder: (ctx) => SafeArea(
        child: ConstrainedBox(
          constraints: BoxConstraints(
            maxHeight: MediaQuery.sizeOf(ctx).height * 0.85,
          ),
          child: SingleChildScrollView(
            child: Padding(
              padding: const EdgeInsets.only(bottom: AppSpacing.l),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  ListTile(
                    leading: FileTypeBadge(
                      category: entry.category,
                      isDir: entry.isDir,
                      isEncrypted: entry.isEncrypted,
                    ),
                    title: Text(
                      entry.name,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                    ),
                    subtitle: Text(
                      entry.isDir
                          ? entry.path
                          : '${AppFormatters.formatBigBytes(entry.sizeBytes)} · ${AppFormatters.formatUnixSeconds(entry.modifiedAt)}',
                    ),
                  ),
                  const Divider(height: 1),
                  if (!entry.isDir)
                    ListTile(
                      leading: const Icon(Icons.visibility_rounded),
                      title: const Text('在线预览'),
                      onTap: () {
                        Navigator.of(ctx).pop();
                        Navigator.of(context).push(
                          MaterialPageRoute<void>(
                            builder: (_) => FilePreviewPage(
                              entry: entry,
                              controller: widget.controller,
                            ),
                          ),
                        );
                      },
                    ),
                  ListTile(
                    leading: const Icon(Icons.download_rounded),
                    title: Text(entry.isDir ? '下载整个文件夹' : '多线程下载到本地'),
                    onTap: () async {
                      Navigator.of(ctx).pop();
                      try {
                        await widget.controller.enqueueDownload(entry);
                        if (!mounted) return;
                        HapticFeedback.lightImpact();
                        ScaffoldMessenger.of(context).showSnackBar(
                          SnackBar(content: Text('已加入下载队列：${entry.name}')),
                        );
                      } catch (err) {
                        if (!mounted) return;
                        ScaffoldMessenger.of(context)
                            .showSnackBar(SnackBar(content: Text('下载失败：$err')));
                      }
                    },
                  ),
                  ListTile(
                    leading: const Icon(Icons.share_rounded),
                    title: const Text('创建分享链接（7 天有效）'),
                    onTap: () async {
                      Navigator.of(ctx).pop();
                      await _createQuickShare(entry);
                    },
                  ),
                  if (entry.isDir)
                    ListTile(
                      leading: const Icon(Icons.push_pin_rounded),
                      title: Text(
                        (widget.controller.config?.pinnedDirs.contains(
                                  entry.path,
                                ) ??
                                false)
                            ? '取消收藏此目录'
                            : '收藏为常用目录',
                      ),
                      onTap: () async {
                        Navigator.of(ctx).pop();
                        await widget.controller.togglePinnedDir(entry.path);
                        if (!mounted) return;
                        ScaffoldMessenger.of(context).showSnackBar(
                          const SnackBar(content: Text('已更新常用目录收藏')),
                        );
                      },
                    ),
                  ListTile(
                    leading: const Icon(
                      Icons.drive_file_rename_outline_rounded,
                    ),
                    title: const Text('重命名'),
                    onTap: () {
                      Navigator.of(ctx).pop();
                      unawaited(_promptRename(entry));
                    },
                  ),
                  ListTile(
                    leading: const Icon(Icons.drive_file_move_rounded),
                    title: const Text('移动到其他目录'),
                    onTap: () {
                      Navigator.of(ctx).pop();
                      unawaited(_promptMove(entry));
                    },
                  ),
                  ListTile(
                    leading: Icon(
                      Icons.delete_outline_rounded,
                      color: tokens.danger,
                    ),
                    title: Text(
                      '移入回收站',
                      style: TextStyle(color: tokens.danger),
                    ),
                    onTap: () {
                      Navigator.of(ctx).pop();
                      unawaited(_confirmDelete(entry));
                    },
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }

  Future<void> _createQuickShare(FileEntryDto entry) async {
    try {
      final created = await rust_api.createShare(
        paths: <String>[entry.path],
        expiryDays: 7,
      );
      await Clipboard.setData(ClipboardData(text: created.copyText));
      if (!mounted) return;
      HapticFeedback.lightImpact();
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(content: Text('已创建分享并复制口令（提取码 ${created.extractCode}）')),
      );
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('创建分享失败：$err')));
    }
  }

  Future<void> _promptRename(FileEntryDto entry) async {
    final textCtrl = TextEditingController(text: entry.name);
    final newName = await showDialog<String>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('重命名'),
        content: TextField(
          controller: textCtrl,
          autofocus: true,
          decoration: const InputDecoration(hintText: '输入新名称'),
          onSubmitted: (v) => Navigator.of(ctx).pop(v.trim()),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(ctx).pop(textCtrl.text.trim()),
            child: const Text('保存'),
          ),
        ],
      ),
    );
    textCtrl.dispose();
    if (newName == null ||
        newName.isEmpty ||
        newName == entry.name ||
        !mounted) {
      return;
    }

    try {
      await rust_api.renameEntry(path: entry.path, newName: newName);
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('已重命名为：$newName')));
      await _loadDirectory(_currentPath);
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('重命名失败：$err')));
    }
  }

  Future<void> _promptMove(FileEntryDto entry) async {
    final textCtrl = TextEditingController(text: '/');
    final dest = await showDialog<String>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('移动到目标目录'),
        content: TextField(
          controller: textCtrl,
          autofocus: true,
          decoration: const InputDecoration(hintText: '例如 /资料/归档'),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(ctx).pop(textCtrl.text.trim()),
            child: const Text('移动'),
          ),
        ],
      ),
    );
    textCtrl.dispose();
    if (dest == null || dest.isEmpty || !mounted) return;

    try {
      await rust_api.moveEntries(paths: <String>[entry.path], destDir: dest);
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('已移动到：$dest')));
      await _loadDirectory(_currentPath);
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('移动失败：$err')));
    }
  }

  Future<void> _confirmDelete(FileEntryDto entry) async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('移入回收站'),
        content: Text('确定将「${entry.name}」移入百度网盘回收站吗？'),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(false),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(ctx).pop(true),
            child: const Text('移入回收站'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;

    try {
      await rust_api.deleteEntries(paths: <String>[entry.path]);
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('已移入回收站：${entry.name}')));
      await _loadDirectory(_currentPath);
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('删除失败：$err')));
    }
  }

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final textTheme = Theme.of(context).textTheme;
    final hasAccount = widget.controller.hasAccount;
    final pinnedDirs = widget.controller.config?.pinnedDirs ?? const <String>[];

    return PopScope(
      canPop: _currentPath == '/' && !_searchMode,
      onPopInvokedWithResult: (didPop, _) {
        if (didPop) return;
        if (_searchMode) {
          _searchController.clear();
          unawaited(_loadDirectory(_currentPath));
        } else if (_currentPath != '/') {
          unawaited(_loadDirectory(_parentOf(_currentPath)));
        }
      },
      child: Scaffold(
        appBar: AppBar(
          title: _searchMode
              ? TextField(
                  controller: _searchController,
                  autofocus: true,
                  textInputAction: TextInputAction.search,
                  decoration: const InputDecoration(
                    hintText: '搜索网盘文件...',
                    border: InputBorder.none,
                    enabledBorder: InputBorder.none,
                    focusedBorder: InputBorder.none,
                    filled: false,
                    contentPadding: EdgeInsets.zero,
                  ),
                  onSubmitted: _runSearch,
                )
              : Row(
                  children: [
                    Image.asset(
                      'assets/icons/app_logo.png',
                      width: 26,
                      height: 26,
                    ),
                    const SizedBox(width: AppSpacing.s),
                    Expanded(
                      child: Text(
                        _currentPath == '/'
                            ? 'PanDesk'
                            : AppFormatters.basename(_currentPath),
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                      ),
                    ),
                  ],
                ),
          leading: _searchMode
              ? IconButton(
                  tooltip: '退出搜索',
                  icon: const Icon(Icons.arrow_back_rounded),
                  onPressed: () {
                    _searchController.clear();
                    unawaited(_loadDirectory(_currentPath));
                  },
                )
              : _currentPath != '/'
              ? IconButton(
                  tooltip: '返回上级目录',
                  icon: const Icon(Icons.arrow_back_rounded),
                  onPressed: () =>
                      unawaited(_loadDirectory(_parentOf(_currentPath))),
                )
              : null,
          actions: [
            if (hasAccount && !_searchMode)
              IconButton(
                tooltip: '搜索文件',
                icon: const Icon(Icons.search_rounded),
                onPressed: () => setState(() => _searchMode = true),
              ),
            if (hasAccount)
              IconButton(
                tooltip: '回收站',
                icon: const Icon(Icons.delete_outline_rounded),
                onPressed: () {
                  Navigator.of(context).push(
                    MaterialPageRoute<void>(
                      builder: (_) => const RecycleBinPage(),
                    ),
                  );
                },
              ),
            if (hasAccount)
              PopupMenuButton<String>(
                tooltip: '排序方式',
                icon: const Icon(Icons.sort_rounded),
                onSelected: (value) {
                  setState(() {
                    if (_sortField == value) {
                      _sortOrder = _sortOrder == 'asc' ? 'desc' : 'asc';
                    } else {
                      _sortField = value;
                      _sortOrder = value == 'name' ? 'asc' : 'desc';
                    }
                  });
                  unawaited(_loadDirectory(_currentPath));
                },
                itemBuilder: (_) => const <PopupMenuEntry<String>>[
                  PopupMenuItem<String>(value: 'name', child: Text('按文件名排序')),
                  PopupMenuItem<String>(
                    value: 'modified_at',
                    child: Text('按修改时间排序'),
                  ),
                  PopupMenuItem<String>(value: 'size', child: Text('按文件大小排序')),
                ],
              ),
          ],
        ),
        floatingActionButton: hasAccount
            ? FloatingActionButton.extended(
                onPressed: _showQuickCreateSheet,
                backgroundColor: tokens.accent,
                foregroundColor: tokens.onAccent,
                icon: const Icon(Icons.add_rounded),
                label: const Text('上传 / 新建'),
              )
            : null,
        body: !hasAccount
            ? EmptyStateView(
                icon: Icons.cloud_queue_rounded,
                title: '欢迎使用 PanDesk',
                subtitle: '登录百度网盘账号后即可高速管理云端文件、多线程断点续传与端侧加密同步。',
                actionLabel: '立即登录',
                onAction: () async {
                  final msg = await LoginBottomSheet.show(
                    context,
                    widget.controller,
                  );
                  if (!context.mounted || msg == null) return;
                  ScaffoldMessenger.of(context)
                      .showSnackBar(SnackBar(content: Text(msg)));
                },
              )
            : Column(
                children: [
                  if (!_searchMode && _currentPath == '/')
                    _buildMiniQuotaBar(tokens, textTheme),
                  if (!_searchMode) _buildBreadcrumbs(tokens, textTheme),
                  if (!_searchMode && pinnedDirs.isNotEmpty)
                    _buildPinnedBar(pinnedDirs, tokens, textTheme),
                  _buildCategoryBar(tokens),
                  Expanded(child: _buildFileList(tokens, textTheme)),
                ],
              ),
      ),
    );
  }

  Future<void> _showQuickCreateSheet() async {
    await showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      useSafeArea: true,
      showDragHandle: true,
      builder: (ctx) => SafeArea(
        child: ConstrainedBox(
          constraints: BoxConstraints(
            maxHeight: MediaQuery.sizeOf(ctx).height * 0.85,
          ),
          child: SingleChildScrollView(
            child: Padding(
              padding: const EdgeInsets.only(bottom: AppSpacing.l),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  ListTile(
                    leading: const Icon(Icons.upload_file_rounded),
                    title: const Text('上传手机本地文件'),
                    subtitle: Text('目标目录：$_currentPath（支持秒传与断点续传）'),
                    onTap: () {
                      Navigator.of(ctx).pop();
                      unawaited(_pickAndUploadFiles());
                    },
                  ),
                  ListTile(
                    leading: const Icon(Icons.create_new_folder_rounded),
                    title: const Text('新建文件夹'),
                    subtitle: Text('在 $_currentPath 下创建子目录'),
                    onTap: () {
                      Navigator.of(ctx).pop();
                      unawaited(_promptCreateFolder());
                    },
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }

  Widget _buildMiniQuotaBar(AppTokens tokens, TextTheme textTheme) {
    final active = widget.controller.activeAccount;
    if (active == null || active.totalBytes == BigInt.zero) {
      return const SizedBox.shrink();
    }
    final ratio = (active.usedBytes.toDouble() / active.totalBytes.toDouble())
        .clamp(0.0, 1.0);
    return Padding(
      padding: const EdgeInsets.fromLTRB(
        AppSpacing.l,
        AppSpacing.xs,
        AppSpacing.l,
        AppSpacing.s,
      ),
      child: DecoratedBox(
        decoration: BoxDecoration(
          color: tokens.panel,
          borderRadius: AppRadius.borderL,
          border: Border.all(color: tokens.borderSubtle),
        ),
        child: Padding(
          padding: const EdgeInsets.symmetric(
            horizontal: AppSpacing.m,
            vertical: 10,
          ),
          child: Column(
            children: [
              Row(
                mainAxisAlignment: MainAxisAlignment.spaceBetween,
                children: [
                  Text(
                    '云盘空间',
                    style: textTheme.labelSmall?.copyWith(
                      color: tokens.textSecondary,
                    ),
                  ),
                  Text(
                    '${AppFormatters.formatBigBytes(active.usedBytes)} / ${AppFormatters.formatBigBytes(active.totalBytes)}',
                    style: textTheme.labelSmall
                        ?.copyWith(color: tokens.textPrimary)
                        .tabular,
                  ),
                ],
              ),
              const SizedBox(height: 6),
              SegmentedQuotaBar(ratio: ratio, height: 5),
            ],
          ),
        ),
      ),
    );
  }

  Widget _buildBreadcrumbs(AppTokens tokens, TextTheme textTheme) {
    final segments = _currentPath
        .split('/')
        .where((s) => s.isNotEmpty)
        .toList();
    final crumbs = <(String, String)>[('全部文件', '/')];
    var cursor = '';
    for (final seg in segments) {
      cursor = '$cursor/$seg';
      crumbs.add((seg, cursor));
    }

    return SizedBox(
      height: 36,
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
          final (label, targetPath) = crumbs[idx];
          final isLast = idx == crumbs.length - 1;
          return InkWell(
            borderRadius: AppRadius.borderS,
            onTap: isLast ? null : () => unawaited(_loadDirectory(targetPath)),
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

  Widget _buildPinnedBar(
    List<String> pinnedDirs,
    AppTokens tokens,
    TextTheme textTheme,
  ) {
    return SizedBox(
      height: 36,
      child: ListView.separated(
        scrollDirection: Axis.horizontal,
        padding: const EdgeInsets.symmetric(horizontal: AppSpacing.l),
        itemCount: pinnedDirs.length,
        separatorBuilder: (_, _) => const SizedBox(width: AppSpacing.s),
        itemBuilder: (_, idx) {
          final dir = pinnedDirs[idx];
          return ActionChip(
            avatar: Icon(Icons.push_pin_rounded, size: 14, color: tokens.brand),
            label: Text(
              AppFormatters.basename(dir),
              style: textTheme.bodySmall,
            ),
            onPressed: () => unawaited(_loadDirectory(dir)),
          );
        },
      ),
    );
  }

  Widget _buildCategoryBar(AppTokens tokens) {
    return SizedBox(
      height: 44,
      child: ListView.separated(
        scrollDirection: Axis.horizontal,
        padding: const EdgeInsets.symmetric(
          horizontal: AppSpacing.l,
          vertical: 6,
        ),
        itemCount: _categories.length,
        separatorBuilder: (_, _) => const SizedBox(width: AppSpacing.s),
        itemBuilder: (_, idx) {
          final (key, label) = _categories[idx];
          final selected = _categoryFilter == key;
          return Material(
            color: selected ? tokens.accentSoftBg : tokens.panel,
            shape: RoundedRectangleBorder(
              borderRadius: AppRadius.borderM,
              side: BorderSide(
                color: selected ? tokens.accentBorder : tokens.borderSubtle,
              ),
            ),
            child: InkWell(
              borderRadius: AppRadius.borderM,
              onTap: () => setState(() => _categoryFilter = key),
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: AppSpacing.m),
                child: Center(
                  child: Text(
                    label,
                    style: TextStyle(
                      fontSize: 12.5,
                      fontWeight: selected ? FontWeight.w600 : FontWeight.w400,
                      color: selected ? tokens.accent : tokens.textSecondary,
                    ),
                  ),
                ),
              ),
            ),
          );
        },
      ),
    );
  }

  Widget _buildFileList(AppTokens tokens, TextTheme textTheme) {
    if (_loading && _entries.isEmpty) {
      return const Center(child: CircularProgressIndicator());
    }
    if (_error != null) {
      return EmptyStateView(
        icon: Icons.cloud_off_rounded,
        title: '目录加载失败',
        subtitle: _error!,
        actionLabel: '重试',
        onAction: () => _loadDirectory(_currentPath),
      );
    }
    final items = _visibleEntries;
    if (items.isEmpty) {
      return EmptyStateView(
        icon: Icons.folder_open_rounded,
        title: _searchMode ? '未找到匹配文件' : '当前目录为空',
        subtitle: _searchMode ? '试试更换更短的关键字重新搜索。' : '点击右下角按钮即可上传本地文件或新建文件夹。',
      );
    }

    return RefreshIndicator(
      onRefresh: () => _searchMode
          ? _runSearch(_searchController.text)
          : _loadDirectory(_currentPath),
      child: ListView.separated(
        padding: const EdgeInsets.fromLTRB(0, AppSpacing.xs, 0, 88),
        itemCount: items.length,
        separatorBuilder: (_, _) => Divider(
          height: 1,
          thickness: 0.8,
          indent: 68,
          color: tokens.borderHairline,
        ),
        itemBuilder: (_, index) {
          final entry = items[index];
          return InkWell(
            onTap: () {
              if (entry.isDir) {
                unawaited(_loadDirectory(entry.path));
              } else {
                Navigator.of(context).push(
                  MaterialPageRoute<void>(
                    builder: (_) => FilePreviewPage(
                      entry: entry,
                      controller: widget.controller,
                    ),
                  ),
                );
              }
            },
            onLongPress: () => unawaited(_showEntryActions(entry)),
            child: SizedBox(
              height: 64,
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: AppSpacing.l),
                child: Row(
                  children: [
                    FileTypeBadge(
                      category: entry.category,
                      isDir: entry.isDir,
                      isEncrypted: entry.isEncrypted,
                      size: 40,
                    ),
                    const SizedBox(width: AppSpacing.m),
                    Expanded(
                      child: Column(
                        mainAxisAlignment: MainAxisAlignment.center,
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(
                            entry.name,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: textTheme.bodyMedium?.copyWith(
                              fontWeight: FontWeight.w500,
                            ),
                          ),
                          const SizedBox(height: 3),
                          Text(
                            entry.isDir
                                ? AppFormatters.formatUnixSeconds(
                                    entry.modifiedAt,
                                  )
                                : '${AppFormatters.formatBigBytes(entry.sizeBytes)} · ${AppFormatters.formatUnixSeconds(entry.modifiedAt)}',
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: textTheme.labelSmall
                                ?.copyWith(color: tokens.textDim)
                                .tabular,
                          ),
                        ],
                      ),
                    ),
                    IconButton(
                      tooltip: '更多操作',
                      icon: Icon(
                        Icons.more_vert_rounded,
                        color: tokens.textSecondary,
                      ),
                      onPressed: () => unawaited(_showEntryActions(entry)),
                    ),
                  ],
                ),
              ),
            ),
          );
        },
      ),
    );
  }
}
