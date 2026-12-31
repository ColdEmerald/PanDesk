import 'dart:async';
import 'dart:io';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../core/formatters.dart';
import '../../../core/widgets/empty_state_view.dart';
import '../../../core/widgets/file_type_badge.dart';
import '../../../core/widgets/telemetry_widgets.dart';
import '../../../src/rust/api.dart' as rust_api;
import '../../../src/rust/dto.dart';
import '../../account/presentation/login_sheet.dart';
import '../../shares/presentation/create_share_sheet.dart';
import '../../../core/widgets/remote_directory_picker_sheet.dart';
import 'audio_preview_page.dart';
import 'document_preview_page.dart';
import 'file_preview_page.dart';
import 'pdf_preview_page.dart';
import 'recycle_bin_page.dart';
import 'video_player/pandesk_player_pool.dart';
import 'video_player_page.dart';
import 'widgets/file_grid_card.dart';

/// 移动端「全部文件」页排列布局模式。
enum FileLayoutMode {
  /// 标准列表视图（64dp 行高，展示完整名称、大小与修改时间）。
  list('list', '列表视图', Icons.view_list_rounded),

  /// 紧凑列表视图（48dp 高密度行，同屏显示更多文件）。
  compact('compact', '紧凑列表', Icons.view_headline_rounded),

  /// 三列网格视图（平板/宽屏自动扩至 4~6 列）。
  grid('grid', '三列网格', Icons.grid_view_rounded),

  /// 双列大图卡片视图（平板/横屏自动扩至 3~5 列）。
  largeGrid('large_grid', '双列大图', Icons.dashboard_rounded);

  const FileLayoutMode(this.storageKey, this.label, this.icon);

  /// 本地持久化存储键。
  final String storageKey;

  /// 菜单显示名称。
  final String label;

  /// 布局代表图标。
  final IconData icon;

  /// 从持久化键还原布局模式（未知值回退至默认列表视图）。
  static FileLayoutMode fromStorageKey(String? raw) {
    final trimmed = raw?.trim();
    for (final mode in values) {
      if (mode.storageKey == trimmed) return mode;
    }
    return FileLayoutMode.list;
  }
}

/// 移动端全部文件浏览与管理主页（支持面包屑、分类筛选、多布局切换、搜索、多选批量操作、上传/下载/分享/重命名/移动/删除与回收站）。
class FilesPage extends StatefulWidget {
  const FilesPage({
    super.key,
    required this.controller,
    this.registerBackHandler,
  });

  final AppController controller;

  /// 向主外壳注册返回键拦截处理器（返回 `true` 表示已消费本次返回）。
  final void Function(bool Function() handler)? registerBackHandler;

  @override
  State<FilesPage> createState() => _FilesPageState();
}

class _FilesPageState extends State<FilesPage> {
  String _currentPath = '/';
  String _sortField = 'name';
  String _sortOrder = 'asc';
  String _categoryFilter = 'all';
  FileLayoutMode _layoutMode = FileLayoutMode.list;

  bool _searchMode = false;
  final TextEditingController _searchController = TextEditingController();
  bool _loading = false;
  String? _error;
  List<FileEntryDto> _entries = const <FileEntryDto>[];
  BigInt _lastEpoch = BigInt.from(-1);
  int _navDirection = 1;
  int _loadSeq = 0;
  final Map<String, List<FileEntryDto>> _dirCache =
      <String, List<FileEntryDto>>{};
  final Set<String> _selectedPaths = <String>{};
  final Map<BigInt, ({String path, bool isLarge})> _thumbCache =
      <BigInt, ({String path, bool isLarge})>{};
  int _dirEpoch = 0;
  bool _fabExtended = true;
  bool _playerPrewarmed = false;

  static const int _maxCachedDirs = 24;

  bool get _inSelectionMode => _selectedPaths.isNotEmpty;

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
    widget.registerBackHandler?.call(_handleBackPress);
    _lastEpoch = widget.controller.switchEpoch;
    unawaited(_restoreLayoutMode());
    if (widget.controller.hasAccount) {
      unawaited(_loadDirectory('/'));
    }
  }

  Future<void> _restoreLayoutMode() async {
    try {
      final dir = await getApplicationSupportDirectory();
      final file = File('${dir.path}/file_layout_mode.txt');
      if (!await file.exists()) return;
      final raw = await file.readAsString();
      final restored = FileLayoutMode.fromStorageKey(raw);
      if (mounted && restored != _layoutMode) {
        setState(() {
          _navDirection = 0;
          _layoutMode = restored;
        });
      }
    } catch (_) {
      // 无平台通道或读取失败时静默保持默认列表视图
    }
  }

  void _setLayoutMode(FileLayoutMode mode) {
    if (_layoutMode == mode) return;
    HapticFeedback.selectionClick();
    setState(() {
      _navDirection = 0;
      _layoutMode = mode;
    });
    if (mode == FileLayoutMode.grid || mode == FileLayoutMode.largeGrid) {
      unawaited(_peekCurrentGridThumbs());
    }
    unawaited(_persistLayoutMode(mode));
  }

  Future<void> _peekCurrentGridThumbs() async {
    if (_entries.isEmpty) return;
    if (_layoutMode != FileLayoutMode.grid &&
        _layoutMode != FileLayoutMode.largeGrid) {
      return;
    }
    final epoch = _dirEpoch;
    final large = _layoutMode == FileLayoutMode.largeGrid;
    final candidates = _entries
        .where((e) => classifyGridThumbKind(e) != null)
        .toList(growable: false);
    if (candidates.isEmpty) return;
    try {
      final hits = await rust_api.peekGridThumbnails(
        entries: candidates,
        largeGrid: large,
      );
      if (!mounted || epoch != _dirEpoch || hits.isEmpty) return;
      setState(() {
        for (final h in hits) {
          final prev = _thumbCache[h.fsId];
          if (prev == null || (h.isLarge && !prev.isLarge)) {
            _thumbCache[h.fsId] = (path: h.localPath, isLarge: h.isLarge);
          }
        }
      });
    } catch (_) {
      // 预查失败静默降级为后续单卡按需拉取
    }
  }

  void _onGridThumbLoaded(BigInt fsId, String path, bool isLarge, int epoch) {
    if (!mounted || epoch != _dirEpoch) return;
    final prev = _thumbCache[fsId];
    if (prev != null && prev.path == path && prev.isLarge == isLarge) return;
    setState(() {
      _thumbCache[fsId] = (path: path, isLarge: isLarge);
    });
  }

  Future<void> _persistLayoutMode(FileLayoutMode mode) async {
    try {
      final dir = await getApplicationSupportDirectory();
      final file = File('${dir.path}/file_layout_mode.txt');
      await file.writeAsString(mode.storageKey, flush: true);
    } catch (_) {
      // 持久化失败不影响当前会话切换体验
    }
  }

  bool _handleBackPress() {
    if (_inSelectionMode) {
      setState(_selectedPaths.clear);
      return true;
    }
    if (_searchMode) {
      _searchController.clear();
      unawaited(_loadDirectory(_currentPath, direction: 0));
      return true;
    }
    if (_currentPath != '/') {
      unawaited(_loadDirectory(_parentOf(_currentPath), direction: -1));
      return true;
    }
    return false;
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
      _dirCache.clear();
      if (widget.controller.hasAccount) {
        _searchMode = false;
        _searchController.clear();
        unawaited(_loadDirectory('/', direction: 0, forceRefresh: true));
      } else {
        setState(() {
          _entries = const <FileEntryDto>[];
          _selectedPaths.clear();
          _currentPath = '/';
          _error = null;
        });
      }
    }
  }

  int _pathDepth(String path) {
    return path.split('/').where((s) => s.isNotEmpty).length;
  }

  void _storeDirCache(String path, List<FileEntryDto> entries) {
    _dirCache.remove(path);
    _dirCache[path] = entries;
    while (_dirCache.length > _maxCachedDirs) {
      _dirCache.remove(_dirCache.keys.first);
    }
  }

  Future<void> _loadDirectory(
    String path, {
    int? direction,
    bool forceRefresh = false,
  }) async {
    if (!widget.controller.hasAccount) return;
    final int resolvedDir;
    if (direction != null) {
      resolvedDir = direction;
    } else if (path == _currentPath && !_searchMode) {
      resolvedDir = 0;
    } else if (_pathDepth(path) < _pathDepth(_currentPath)) {
      resolvedDir = -1;
    } else {
      resolvedDir = 1;
    }

    final seq = ++_loadSeq;
    final cached = forceRefresh ? null : _dirCache[path];
    setState(() {
      _navDirection = resolvedDir;
      _loading = true;
      _error = null;
      _currentPath = path;
      _searchMode = false;
      _selectedPaths.clear();
      _fabExtended = true;
      _entries = cached ?? const <FileEntryDto>[];
    });
    try {
      final res = await rust_api.listDirectory(
        path: path,
        sortField: _sortField,
        sortOrder: _sortOrder,
      );
      if (!mounted || seq != _loadSeq) return;
      _storeDirCache(res.path, res.entries);
      setState(() {
        _dirEpoch++;
        _thumbCache.clear();
        _currentPath = res.path;
        _entries = res.entries;
        _loading = false;
      });
      unawaited(_peekCurrentGridThumbs());
      _schedulePlayerPrewarmIfNeeded(res.entries);
    } catch (err) {
      if (!mounted || seq != _loadSeq) return;
      setState(() {
        _error = err.toString();
        _loading = false;
      });
    }
  }

  Future<void> _runSearch(String keyword) async {
    final trimmed = keyword.trim();
    if (trimmed.isEmpty) {
      await _loadDirectory(_currentPath, direction: 0);
      return;
    }
    final seq = ++_loadSeq;
    setState(() {
      _navDirection = 0;
      _loading = true;
      _error = null;
      _searchMode = true;
      _selectedPaths.clear();
      _entries = const <FileEntryDto>[];
    });
    try {
      final res = await rust_api.searchFiles(keyword: trimmed);
      if (!mounted || seq != _loadSeq) return;
      setState(() {
        _dirEpoch++;
        _thumbCache.clear();
        _entries = res;
        _loading = false;
      });
      unawaited(_peekCurrentGridThumbs());
    } catch (err) {
      if (!mounted || seq != _loadSeq) return;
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
      await _loadDirectory(_currentPath, direction: 0, forceRefresh: true);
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
                        _openEntryPreview(entry);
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
                    title: const Text('创建分享链接'),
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

  static const Set<String> _videoExts = <String>{
    'mp4',
    'mkv',
    'webm',
    'mov',
    'avi',
    'flv',
    'm4v',
    'ts',
    'm2ts',
    'wmv',
    'mpg',
    'mpeg',
    '3gp',
    'rmvb',
    'rm',
    'vob',
  };
  static const Set<String> _audioExts = <String>{
    'mp3',
    'flac',
    'wav',
    'm4a',
    'ogg',
    'aac',
    'opus',
    'wma',
  };
  static const Set<String> _docExts = <String>{
    'docx',
    'xlsx',
    'xls',
    'xlsb',
    'ods',
    'pptx',
    'md',
    'markdown',
    'doc',
    'ppt',
    'rs',
    'dart',
    'py',
    'js',
    'mjs',
    'ts',
    'tsx',
    'jsx',
    'go',
    'java',
    'kt',
    'kts',
    'c',
    'h',
    'cpp',
    'hpp',
    'cs',
    'json',
    'yaml',
    'yml',
    'toml',
    'xml',
    'html',
    'htm',
    'css',
    'scss',
    'sql',
    'sh',
    'ps1',
    'bat',
    'ini',
    'conf',
    'diff',
    'lua',
    'php',
    'rb',
    'swift',
    'log',
    'csv',
  };

  String _extOf(String name) {
    final idx = name.lastIndexOf('.');
    if (idx < 0 || idx == name.length - 1) return '';
    return name.substring(idx + 1).toLowerCase();
  }

  void _schedulePlayerPrewarmIfNeeded(List<FileEntryDto> entries) {
    if (_playerPrewarmed) return;
    final hasVideo = entries.any(
      (e) =>
          !e.isDir &&
          (_videoExts.contains(_extOf(e.name)) || e.category == 'video'),
    );
    if (!hasVideo) return;
    _playerPrewarmed = true;
    SchedulerBinding.instance.scheduleTask(
      () => unawaited(PanDeskPlayerPool.instance.prewarm()),
      Priority.idle,
    );
  }

  void _openEntryPreview(FileEntryDto entry) {
    final ext = _extOf(entry.name);
    if (_videoExts.contains(ext) || entry.category == 'video') {
      final playlist = _visibleEntries
          .where(
            (e) =>
                !e.isDir &&
                (_videoExts.contains(_extOf(e.name)) || e.category == 'video'),
          )
          .toList(growable: false);
      final list = playlist.isEmpty ? <FileEntryDto>[entry] : playlist;
      final idx = list
          .indexWhere((e) => e.path == entry.path)
          .clamp(0, list.length - 1);
      // 零阻塞前置：点击瞬间即刻在 Rust 侧发起直链注册与首尾 2MiB moov 预取
      final preflightStream = rust_api.registerMediaStream(
        remotePath: entry.path,
        fileName: entry.name,
        sizeBytes: entry.sizeBytes > BigInt.zero ? entry.sizeBytes : null,
      );
      final posterPath = _thumbCache[entry.fsId]?.path;
      Navigator.of(context).push(
        PageRouteBuilder<void>(
          transitionDuration: const Duration(milliseconds: 220),
          reverseTransitionDuration: const Duration(milliseconds: 180),
          pageBuilder: (_, _, _) => VideoPlayerPage(
            playlist: list,
            initialIndex: idx,
            controller: widget.controller,
            initialPosterPath: posterPath,
            preflightStreamFuture: preflightStream,
          ),
          transitionsBuilder: (_, animation, _, child) {
            final curved = CurvedAnimation(
              parent: animation,
              curve: Curves.easeOutCubic,
            );
            return FadeTransition(
              opacity: curved,
              child: ScaleTransition(
                scale: Tween<double>(begin: 0.97, end: 1.0).animate(curved),
                child: child,
              ),
            );
          },
        ),
      );
      return;
    }

    if (_audioExts.contains(ext) || entry.category == 'audio') {
      final playlist = _visibleEntries
          .where(
            (e) =>
                !e.isDir &&
                (_audioExts.contains(_extOf(e.name)) || e.category == 'audio'),
          )
          .toList(growable: false);
      final list = playlist.isEmpty ? <FileEntryDto>[entry] : playlist;
      final idx = list
          .indexWhere((e) => e.path == entry.path)
          .clamp(0, list.length - 1);
      Navigator.of(context).push(
        MaterialPageRoute<void>(
          builder: (_) => AudioPreviewPage(
            playlist: list,
            initialIndex: idx,
            controller: widget.controller,
          ),
        ),
      );
      return;
    }

    if (ext == 'pdf') {
      Navigator.of(context).push(
        MaterialPageRoute<void>(
          builder: (_) =>
              PdfPreviewPage(entry: entry, controller: widget.controller),
        ),
      );
      return;
    }

    if (_docExts.contains(ext)) {
      Navigator.of(context).push(
        MaterialPageRoute<void>(
          builder: (_) =>
              DocumentPreviewPage(entry: entry, controller: widget.controller),
        ),
      );
      return;
    }

    final siblingImages = entry.category == 'image'
        ? _visibleEntries
              .where((e) => !e.isDir && e.category == 'image')
              .toList(growable: false)
        : null;
    final initialIdx = siblingImages == null
        ? 0
        : siblingImages
              .indexWhere((e) => e.path == entry.path)
              .clamp(0, siblingImages.length - 1);
    Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => FilePreviewPage(
          entry: entry,
          controller: widget.controller,
          siblingImages: siblingImages,
          initialIndex: initialIdx,
        ),
      ),
    );
  }

  Future<void> _createQuickShare(FileEntryDto entry) async {
    final created = await CreateShareSheet.show(
      context,
      paths: <String>[entry.path],
      title: entry.name,
    );
    if (!mounted || created == null) return;
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(
        content: Text(
          '已生成分享（${created.expiryLabel} · 提取码 ${created.extractCode}）',
        ),
      ),
    );
  }

  List<FileEntryDto> get _selectedEntries => _visibleEntries
      .where((e) => _selectedPaths.contains(e.path))
      .toList(growable: false);

  Future<void> _batchDownload() async {
    final targets = _selectedEntries;
    if (targets.isEmpty) return;
    var ok = 0;
    for (final entry in targets) {
      try {
        await widget.controller.enqueueDownload(entry);
        ok++;
      } catch (_) {
        // 单个入队失败时继续处理其余条目
      }
    }
    if (!mounted) return;
    HapticFeedback.lightImpact();
    setState(_selectedPaths.clear);
    ScaffoldMessenger.of(
      context,
    ).showSnackBar(SnackBar(content: Text('已将 $ok/${targets.length} 项加入下载队列')));
  }

  Future<void> _batchShare() async {
    final targets = _selectedEntries;
    if (targets.isEmpty) return;
    final title = targets.length == 1
        ? targets.first.name
        : '共 ${targets.length} 项文件';
    final created = await CreateShareSheet.show(
      context,
      paths: targets.map((e) => e.path).toList(growable: false),
      title: title,
    );
    if (!mounted || created == null) return;
    setState(_selectedPaths.clear);
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(content: Text('已生成分享（提取码 ${created.extractCode}）')),
    );
  }

  Future<void> _batchMove() async {
    final targets = _selectedEntries;
    if (targets.isEmpty) return;
    final excluded = targets.where((e) => e.isDir).map((e) => e.path).toSet();
    final dest = await RemoteDirectoryPickerSheet.show(
      context,
      controller: widget.controller,
      title: '移动 ${targets.length} 项至目标目录',
      confirmLabel: '移动到此处',
      initialPath: _currentPath,
      excludedPaths: excluded,
    );
    if (dest == null || !mounted) return;
    try {
      await rust_api.moveEntries(
        paths: targets.map((e) => e.path).toList(growable: false),
        destDir: dest,
      );
      if (!mounted) return;
      HapticFeedback.lightImpact();
      setState(_selectedPaths.clear);
      _dirCache.remove(dest);
      ScaffoldMessenger.of(
        context,
      ).showSnackBar(SnackBar(content: Text('已移动 ${targets.length} 项至 $dest')));
      await _loadDirectory(_currentPath, direction: 0, forceRefresh: true);
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('批量移动失败：$err')));
    }
  }

  Future<void> _batchDelete() async {
    final targets = _selectedEntries;
    if (targets.isEmpty) return;
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('移入回收站'),
        content: Text('确定将选中的 ${targets.length} 项移入百度网盘回收站吗？'),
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
      await rust_api.deleteEntries(
        paths: targets.map((e) => e.path).toList(growable: false),
      );
      if (!mounted) return;
      HapticFeedback.lightImpact();
      setState(_selectedPaths.clear);
      _showDeletedSnackBar('已将 ${targets.length} 项移入回收站');
      await _loadDirectory(_currentPath, direction: 0, forceRefresh: true);
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('批量删除失败：$err')));
    }
  }

  void _showDeletedSnackBar(String text) {
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(
        content: Text(text),
        action: SnackBarAction(
          label: '去回收站',
          onPressed: () {
            Navigator.of(context).push(
              MaterialPageRoute<void>(builder: (_) => const RecycleBinPage()),
            );
          },
        ),
      ),
    );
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
      await _loadDirectory(_currentPath, direction: 0, forceRefresh: true);
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('重命名失败：$err')));
    }
  }

  Future<void> _promptMove(FileEntryDto entry) async {
    final dest = await RemoteDirectoryPickerSheet.show(
      context,
      controller: widget.controller,
      title: '移动「${entry.name}」',
      confirmLabel: '移动到此处',
      initialPath: _currentPath,
      excludedPaths: entry.isDir ? <String>{entry.path} : const <String>{},
    );
    if (dest == null || dest.isEmpty || !mounted) return;

    try {
      await rust_api.moveEntries(paths: <String>[entry.path], destDir: dest);
      if (!mounted) return;
      HapticFeedback.lightImpact();
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('已移动到：$dest')));
      _dirCache.remove(dest);
      await _loadDirectory(_currentPath, direction: 0, forceRefresh: true);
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
      _showDeletedSnackBar('已移入回收站：${entry.name}');
      await _loadDirectory(_currentPath, direction: 0, forceRefresh: true);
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

    final allVisibleSelected =
        _visibleEntries.isNotEmpty &&
        _visibleEntries.every((e) => _selectedPaths.contains(e.path));

    return Scaffold(
      appBar: _inSelectionMode
          ? AppBar(
              leading: IconButton(
                tooltip: '退出多选',
                icon: const Icon(Icons.close_rounded),
                onPressed: () => setState(_selectedPaths.clear),
              ),
              title: Text(
                '已选 ${_selectedPaths.length} 项',
                style: textTheme.titleLarge?.tabular,
              ),
              actions: [
                IconButton(
                  tooltip: allVisibleSelected ? '取消全选' : '全选当前列表',
                  icon: Icon(
                    allVisibleSelected
                        ? Icons.deselect_rounded
                        : Icons.select_all_rounded,
                  ),
                  onPressed: () {
                    setState(() {
                      if (allVisibleSelected) {
                        _selectedPaths.clear();
                      } else {
                        _selectedPaths
                          ..clear()
                          ..addAll(_visibleEntries.map((e) => e.path));
                      }
                    });
                  },
                ),
              ],
            )
          : AppBar(
              title: _searchMode
                  ? TextField(
                      key: const ValueKey<String>('search_input'),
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
                          child: AnimatedSwitcher(
                            duration: AppMotion.resolveDuration(
                              context,
                              AppMotion.fast,
                            ),
                            layoutBuilder: (currentChild, previousChildren) =>
                                Stack(
                                  alignment: Alignment.centerLeft,
                                  children: <Widget>[
                                    ...previousChildren,
                                    ?currentChild,
                                  ],
                                ),
                            child: Text(
                              _currentPath == '/'
                                  ? 'PanDesk'
                                  : AppFormatters.basename(_currentPath),
                              key: ValueKey<String>(_currentPath),
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                            ),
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
                        unawaited(_loadDirectory(_currentPath, direction: 0));
                      },
                    )
                  : _currentPath != '/'
                  ? IconButton(
                      tooltip: '返回上级目录',
                      icon: const Icon(Icons.arrow_back_rounded),
                      onPressed: () => unawaited(
                        _loadDirectory(_parentOf(_currentPath), direction: -1),
                      ),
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
                  PopupMenuButton<FileLayoutMode>(
                    tooltip: '排列布局',
                    icon: Icon(_layoutMode.icon),
                    onSelected: _setLayoutMode,
                    itemBuilder: (_) => FileLayoutMode.values
                        .map((mode) => _buildLayoutMenuItem(mode, tokens))
                        .toList(growable: false),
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
                      _dirCache.clear();
                      unawaited(
                        _loadDirectory(
                          _currentPath,
                          direction: 0,
                          forceRefresh: true,
                        ),
                      );
                    },
                    itemBuilder: (_) => <PopupMenuEntry<String>>[
                      _buildSortMenuItem('name', '按文件名排序', tokens),
                      _buildSortMenuItem('modified_at', '按修改时间排序', tokens),
                      _buildSortMenuItem('size', '按文件大小排序', tokens),
                    ],
                  ),
              ],
            ),
      floatingActionButton: (hasAccount && !_inSelectionMode)
          ? FloatingActionButton.extended(
              onPressed: _showQuickCreateSheet,
              isExtended: _fabExtended,
              backgroundColor: tokens.accent,
              foregroundColor: tokens.onAccent,
              icon: const Icon(Icons.add_rounded),
              label: const Text('上传 / 新建'),
            )
          : null,
      bottomNavigationBar: _inSelectionMode
          ? _buildBatchActionBar(tokens)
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
                AnimatedSize(
                  duration: AppMotion.resolveDuration(context, AppMotion.fast),
                  curve: AppMotion.standard,
                  alignment: Alignment.topCenter,
                  child: (!_searchMode && _currentPath == '/')
                      ? _buildMiniQuotaBar(tokens, textTheme)
                      : const SizedBox.shrink(),
                ),
                if (!_searchMode) _buildBreadcrumbs(tokens, textTheme),
                if (!_searchMode && pinnedDirs.isNotEmpty)
                  _buildPinnedBar(pinnedDirs, tokens, textTheme),
                _buildCategoryBar(tokens),
                SizedBox(
                  height: 2,
                  child: AnimatedOpacity(
                    opacity: (_loading && _entries.isNotEmpty) ? 1.0 : 0.0,
                    duration: AppMotion.resolveDuration(
                      context,
                      AppMotion.fast,
                    ),
                    child: LinearProgressIndicator(
                      minHeight: 2,
                      backgroundColor: Colors.transparent,
                      color: tokens.accent,
                    ),
                  ),
                ),
                Expanded(child: _buildAnimatedFileArea(tokens, textTheme)),
              ],
            ),
    );
  }

  PopupMenuItem<FileLayoutMode> _buildLayoutMenuItem(
    FileLayoutMode mode,
    AppTokens tokens,
  ) {
    final active = _layoutMode == mode;
    return PopupMenuItem<FileLayoutMode>(
      value: mode,
      child: Row(
        children: [
          Icon(
            mode.icon,
            size: 18,
            color: active ? tokens.accent : tokens.textSecondary,
          ),
          const SizedBox(width: AppSpacing.s),
          Expanded(
            child: Text(
              mode.label,
              style: TextStyle(
                color: active ? tokens.accent : tokens.textPrimary,
                fontWeight: active ? FontWeight.w600 : FontWeight.w400,
              ),
            ),
          ),
          if (active) Icon(Icons.check_rounded, size: 16, color: tokens.accent),
        ],
      ),
    );
  }

  PopupMenuItem<String> _buildSortMenuItem(
    String value,
    String label,
    AppTokens tokens,
  ) {
    final active = _sortField == value;
    return PopupMenuItem<String>(
      value: value,
      child: Row(
        children: [
          Expanded(
            child: Text(
              label,
              style: TextStyle(
                color: active ? tokens.accent : tokens.textPrimary,
                fontWeight: active ? FontWeight.w600 : FontWeight.w400,
              ),
            ),
          ),
          if (active)
            Icon(
              _sortOrder == 'asc'
                  ? Icons.arrow_upward_rounded
                  : Icons.arrow_downward_rounded,
              size: 16,
              color: tokens.accent,
            ),
        ],
      ),
    );
  }

  Widget _buildBatchActionBar(AppTokens tokens) {
    return Container(
      decoration: BoxDecoration(
        color: tokens.panel,
        border: Border(top: BorderSide(color: tokens.borderHighlight)),
      ),
      padding: const EdgeInsets.symmetric(
        horizontal: AppSpacing.s,
        vertical: AppSpacing.xs,
      ),
      child: SafeArea(
        top: false,
        child: Row(
          mainAxisAlignment: MainAxisAlignment.spaceAround,
          children: [
            _batchBarButton(
              icon: Icons.download_rounded,
              label: '下载',
              color: tokens.textPrimary,
              onTap: _batchDownload,
            ),
            _batchBarButton(
              icon: Icons.share_rounded,
              label: '分享',
              color: tokens.textPrimary,
              onTap: _batchShare,
            ),
            _batchBarButton(
              icon: Icons.drive_file_move_rounded,
              label: '移动',
              color: tokens.textPrimary,
              onTap: _batchMove,
            ),
            _batchBarButton(
              icon: Icons.delete_outline_rounded,
              label: '删除',
              color: tokens.danger,
              onTap: _batchDelete,
            ),
          ],
        ),
      ),
    );
  }

  Widget _batchBarButton({
    required IconData icon,
    required String label,
    required Color color,
    required VoidCallback onTap,
  }) {
    return InkWell(
      borderRadius: AppRadius.borderM,
      onTap: onTap,
      child: Padding(
        padding: const EdgeInsets.symmetric(
          horizontal: AppSpacing.l,
          vertical: AppSpacing.s,
        ),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Icon(icon, size: 22, color: color),
            const SizedBox(height: 2),
            Text(label, style: TextStyle(fontSize: 11.5, color: color)),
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

  Widget _buildAnimatedFileArea(AppTokens tokens, TextTheme textTheme) {
    final currentKey = ValueKey<String>(
      '${_searchMode ? 'search' : 'dir'}:$_currentPath:${_layoutMode.storageKey}',
    );
    return ClipRect(
      child: AnimatedSwitcher(
        duration: AppMotion.resolveDuration(
          context,
          const Duration(milliseconds: 220),
        ),
        switchInCurve: AppMotion.decelerate,
        switchOutCurve: AppMotion.accelerate,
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
          final beginOffset = isIncoming
              ? Offset(0.06 * _navDirection, 0)
              : Offset(-0.04 * _navDirection, 0);
          return FadeTransition(
            opacity: animation,
            child: SlideTransition(
              position: Tween<Offset>(
                begin: beginOffset,
                end: Offset.zero,
              ).animate(animation),
              child: child,
            ),
          );
        },
        child: Material(
          key: currentKey,
          type: MaterialType.transparency,
          child: _buildFileList(tokens, textTheme),
        ),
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
        onAction: () =>
            _loadDirectory(_currentPath, direction: 0, forceRefresh: true),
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

    return NotificationListener<ScrollNotification>(
      onNotification: (notification) {
        if (notification is ScrollUpdateNotification &&
            notification.metrics.axis == Axis.vertical) {
          final delta = notification.scrollDelta ?? 0;
          if (delta > 6 && _fabExtended) {
            setState(() => _fabExtended = false);
          } else if (delta < -6 && !_fabExtended) {
            setState(() => _fabExtended = true);
          }
        }
        return false;
      },
      child: RefreshIndicator(
        onRefresh: () => _searchMode
            ? _runSearch(_searchController.text)
            : _loadDirectory(_currentPath, direction: 0, forceRefresh: true),
        child: switch (_layoutMode) {
          FileLayoutMode.list => _buildStandardList(items, tokens, textTheme),
          FileLayoutMode.compact => _buildCompactList(items, tokens, textTheme),
          FileLayoutMode.grid => _buildGridView(
            items,
            tokens,
            textTheme,
            large: false,
          ),
          FileLayoutMode.largeGrid => _buildGridView(
            items,
            tokens,
            textTheme,
            large: true,
          ),
        },
      ),
    );
  }

  void _handleEntryTap(FileEntryDto entry, bool selected) {
    if (_inSelectionMode) {
      HapticFeedback.selectionClick();
      setState(() {
        if (selected) {
          _selectedPaths.remove(entry.path);
        } else {
          _selectedPaths.add(entry.path);
        }
      });
    } else if (entry.isDir) {
      unawaited(_loadDirectory(entry.path, direction: 1));
    } else {
      _openEntryPreview(entry);
    }
  }

  void _handleEntryLongPress(FileEntryDto entry, bool selected) {
    HapticFeedback.mediumImpact();
    setState(() {
      if (selected) {
        _selectedPaths.remove(entry.path);
      } else {
        _selectedPaths.add(entry.path);
      }
    });
  }

  Widget _buildStandardList(
    List<FileEntryDto> items,
    AppTokens tokens,
    TextTheme textTheme,
  ) {
    return ListView.separated(
      padding: const EdgeInsets.fromLTRB(0, AppSpacing.xs, 0, 96),
      itemCount: items.length,
      separatorBuilder: (_, _) => Divider(
        height: 1,
        thickness: 0.8,
        indent: 68,
        color: tokens.borderHairline,
      ),
      itemBuilder: (_, index) {
        final entry = items[index];
        final selected = _selectedPaths.contains(entry.path);
        return InkWell(
          key: ValueKey<String>(entry.path),
          splashColor: tokens.accent.withValues(alpha: 0.08),
          highlightColor: tokens.surfaceHover.withValues(alpha: 0.45),
          onTap: () => _handleEntryTap(entry, selected),
          onLongPress: () => _handleEntryLongPress(entry, selected),
          child: AnimatedContainer(
            duration: AppMotion.resolveDuration(context, AppMotion.fast),
            height: 64,
            color: selected ? tokens.accentSoftBg : Colors.transparent,
            padding: const EdgeInsets.symmetric(horizontal: AppSpacing.l),
            child: Row(
              children: [
                Stack(
                  alignment: Alignment.center,
                  children: [
                    FileTypeBadge(
                      category: entry.category,
                      isDir: entry.isDir,
                      isEncrypted: entry.isEncrypted,
                      size: 40,
                    ),
                    if (selected)
                      Container(
                        width: 40,
                        height: 40,
                        decoration: BoxDecoration(
                          color: tokens.accent,
                          borderRadius: AppRadius.borderM,
                        ),
                        child: Icon(
                          Icons.check_rounded,
                          color: tokens.onAccent,
                          size: 22,
                        ),
                      ),
                  ],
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
                            ? AppFormatters.formatUnixSeconds(entry.modifiedAt)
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
                if (!_inSelectionMode)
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
        );
      },
    );
  }

  Widget _buildCompactList(
    List<FileEntryDto> items,
    AppTokens tokens,
    TextTheme textTheme,
  ) {
    return ListView.separated(
      padding: const EdgeInsets.fromLTRB(0, AppSpacing.xs, 0, 96),
      itemCount: items.length,
      separatorBuilder: (_, _) => Divider(
        height: 1,
        thickness: 0.6,
        indent: 56,
        color: tokens.borderHairline,
      ),
      itemBuilder: (_, index) {
        final entry = items[index];
        final selected = _selectedPaths.contains(entry.path);
        final trailingMeta = entry.isDir
            ? AppFormatters.formatUnixSeconds(entry.modifiedAt).split(' ').first
            : AppFormatters.formatBigBytes(entry.sizeBytes);
        return InkWell(
          key: ValueKey<String>(entry.path),
          splashColor: tokens.accent.withValues(alpha: 0.08),
          highlightColor: tokens.surfaceHover.withValues(alpha: 0.45),
          onTap: () => _handleEntryTap(entry, selected),
          onLongPress: () => _handleEntryLongPress(entry, selected),
          child: AnimatedContainer(
            duration: AppMotion.resolveDuration(context, AppMotion.fast),
            height: 48,
            color: selected ? tokens.accentSoftBg : Colors.transparent,
            padding: const EdgeInsets.only(left: AppSpacing.l, right: 6),
            child: Row(
              children: [
                Stack(
                  alignment: Alignment.center,
                  children: [
                    FileTypeBadge(
                      category: entry.category,
                      isDir: entry.isDir,
                      isEncrypted: entry.isEncrypted,
                      size: 28,
                    ),
                    if (selected)
                      Container(
                        width: 28,
                        height: 28,
                        decoration: BoxDecoration(
                          color: tokens.accent,
                          borderRadius: AppRadius.borderS,
                        ),
                        child: Icon(
                          Icons.check_rounded,
                          color: tokens.onAccent,
                          size: 16,
                        ),
                      ),
                  ],
                ),
                const SizedBox(width: AppSpacing.s),
                Expanded(
                  child: Text(
                    entry.name,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: textTheme.bodySmall?.copyWith(
                      color: tokens.textPrimary,
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                ),
                const SizedBox(width: AppSpacing.s),
                Text(
                  trailingMeta,
                  style: textTheme.labelSmall
                      ?.copyWith(color: tokens.textDim, fontSize: 11)
                      .tabular,
                ),
                if (!_inSelectionMode)
                  SizedBox(
                    width: 36,
                    height: 36,
                    child: IconButton(
                      padding: EdgeInsets.zero,
                      tooltip: '更多操作',
                      icon: Icon(
                        Icons.more_vert_rounded,
                        size: 18,
                        color: tokens.textSecondary,
                      ),
                      onPressed: () => unawaited(_showEntryActions(entry)),
                    ),
                  ),
              ],
            ),
          ),
        );
      },
    );
  }

  Widget _buildGridView(
    List<FileEntryDto> items,
    AppTokens tokens,
    TextTheme textTheme, {
    required bool large,
  }) {
    return LayoutBuilder(
      builder: (context, constraints) {
        final double width = constraints.maxWidth;
        final int crossAxisCount = large
            ? (width >= 600 ? (width / 210).floor().clamp(3, 5) : 2)
            : (width < 340
                  ? 2
                  : width < 600
                  ? 3
                  : (width / 140).floor().clamp(4, 6));
        final double aspectRatio = large ? 0.88 : 0.76;
        final double spacing = large ? AppSpacing.m : AppSpacing.s;

        return GridView.builder(
          addAutomaticKeepAlives: false,
          scrollCacheExtent: const ScrollCacheExtent.pixels(300),
          padding: const EdgeInsets.fromLTRB(
            AppSpacing.l,
            AppSpacing.s,
            AppSpacing.l,
            96,
          ),
          gridDelegate: SliverGridDelegateWithFixedCrossAxisCount(
            crossAxisCount: crossAxisCount,
            mainAxisSpacing: spacing,
            crossAxisSpacing: spacing,
            childAspectRatio: aspectRatio,
          ),
          itemCount: items.length,
          itemBuilder: (_, index) {
            final entry = items[index];
            final selected = _selectedPaths.contains(entry.path);
            final cached = _thumbCache[entry.fsId];
            return FileGridCard(
              key: ValueKey<String>(entry.path),
              entry: entry,
              large: large,
              selected: selected,
              inSelectionMode: _inSelectionMode,
              dirEpoch: _dirEpoch,
              cachedPath: cached?.path,
              cachedIsLarge: cached?.isLarge ?? false,
              onThumbLoaded: _onGridThumbLoaded,
              onTap: () => _handleEntryTap(entry, selected),
              onLongPress: () => _handleEntryLongPress(entry, selected),
              onMoreTap: () => unawaited(_showEntryActions(entry)),
            );
          },
        );
      },
    );
  }
}
