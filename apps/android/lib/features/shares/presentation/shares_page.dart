import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../core/formatters.dart';
import '../../../core/widgets/empty_state_view.dart';
import '../../../core/widgets/file_type_badge.dart';
import '../../../core/widgets/remote_directory_picker_sheet.dart';
import '../../../core/widgets/section_card.dart';
import '../../../src/rust/api.dart' as rust_api;
import '../../../src/rust/dto.dart';

/// 分享解析转存与我的分享管理页（2-Tab 架构 + 分享子目录面包屑栈 + 目录选择器 + 取消分享防误触）。
class SharesPage extends StatefulWidget {
  const SharesPage({super.key, required this.controller});

  final AppController controller;

  @override
  State<SharesPage> createState() => _SharesPageState();
}

class _SharesPageState extends State<SharesPage> {
  final TextEditingController _linkCtrl = TextEditingController();
  final TextEditingController _codeCtrl = TextEditingController();
  String _targetDir = '/';

  bool _resolving = false;
  bool _saving = false;
  ResolvedShareDto? _resolved;
  final List<(String label, String path)> _dirStack =
      <(String label, String path)>[];
  List<SharedFileDto> _currentShareFiles = const <SharedFileDto>[];
  final Set<BigInt> _selectedShareIds = <BigInt>{};
  String? _resolveError;

  bool _loadingMyShares = false;
  List<ShareRecordDto> _myShares = const <ShareRecordDto>[];
  String? _mySharesError;

  @override
  void initState() {
    super.initState();
    if (widget.controller.hasAccount) {
      unawaited(_loadMyShares());
    }
  }

  @override
  void dispose() {
    _linkCtrl.dispose();
    _codeCtrl.dispose();
    super.dispose();
  }

  Future<void> _loadMyShares() async {
    if (!widget.controller.hasAccount) return;
    setState(() {
      _loadingMyShares = true;
      _mySharesError = null;
    });
    try {
      final page = await rust_api.listMyShares(page: 1);
      if (!mounted) return;
      setState(() {
        _myShares = page.records;
        _loadingMyShares = false;
      });
    } catch (err) {
      if (!mounted) return;
      setState(() {
        _mySharesError = err.toString();
        _loadingMyShares = false;
      });
    }
  }

  Future<void> _resolveLink() async {
    final input = _linkCtrl.text.trim();
    if (input.isEmpty) {
      setState(() => _resolveError = '请粘贴百度网盘分享链接或完整分享口令');
      return;
    }
    FocusScope.of(context).unfocus();
    setState(() {
      _resolving = true;
      _resolveError = null;
    });
    try {
      final code = _codeCtrl.text.trim();
      final res = await rust_api.resolveShare(
        shareInput: input,
        extractCode: code.isEmpty ? null : code,
      );
      if (!mounted) return;
      setState(() {
        _resolved = res;
        _dirStack
          ..clear()
          ..add(('根目录', '/'));
        _currentShareFiles = res.files;
        _selectedShareIds
          ..clear()
          ..addAll(res.files.map((e) => e.fsId));
        _resolving = false;
      });
    } catch (err) {
      if (!mounted) return;
      setState(() {
        _resolveError = err.toString();
        _resolving = false;
      });
    }
  }

  Future<void> _openShareSubdir(String label, String dir) async {
    setState(() => _resolving = true);
    try {
      final list = await rust_api.listShareSubdir(dir: dir);
      if (!mounted) return;
      setState(() {
        _dirStack.add((label, dir));
        _currentShareFiles = list;
        _selectedShareIds
          ..clear()
          ..addAll(list.map((e) => e.fsId));
        _resolving = false;
      });
    } catch (err) {
      if (!mounted) return;
      setState(() => _resolving = false);
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('打开分享子目录失败：$err')));
    }
  }

  Future<void> _jumpToStackIndex(int idx) async {
    final resolved = _resolved;
    if (resolved == null || idx < 0 || idx >= _dirStack.length) return;
    if (idx == 0) {
      setState(() {
        _dirStack.removeRange(1, _dirStack.length);
        _currentShareFiles = resolved.files;
        _selectedShareIds
          ..clear()
          ..addAll(resolved.files.map((e) => e.fsId));
      });
      return;
    }
    final targetPath = _dirStack[idx].$2;
    setState(() => _resolving = true);
    try {
      final list = await rust_api.listShareSubdir(dir: targetPath);
      if (!mounted) return;
      setState(() {
        _dirStack.removeRange(idx + 1, _dirStack.length);
        _currentShareFiles = list;
        _selectedShareIds
          ..clear()
          ..addAll(list.map((e) => e.fsId));
        _resolving = false;
      });
    } catch (err) {
      if (!mounted) return;
      setState(() => _resolving = false);
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('切换分享目录失败：$err')));
    }
  }

  Future<void> _pickTargetDir() async {
    final picked = await RemoteDirectoryPickerSheet.show(
      context,
      controller: widget.controller,
      title: '选择转存目标目录',
      confirmLabel: '转存到此处',
      initialPath: _targetDir,
    );
    if (picked == null || !mounted) return;
    setState(() => _targetDir = picked);
  }

  Future<void> _saveSelected() async {
    if (_selectedShareIds.isEmpty) {
      ScaffoldMessenger.of(context)
          .showSnackBar(const SnackBar(content: Text('请至少勾选一项要转存的文件')));
      return;
    }
    setState(() => _saving = true);
    try {
      final outcome = await rust_api.saveShareFiles(
        fsIds: AppController.toUint64List(_selectedShareIds),
        targetDir: _targetDir,
      );
      if (!mounted) return;
      HapticFeedback.lightImpact();
      setState(() => _saving = false);
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(content: Text('成功转存 ${outcome.savedCount} 项至 $_targetDir')),
      );
    } catch (err) {
      if (!mounted) return;
      setState(() => _saving = false);
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('转存失败：$err')));
    }
  }

  Future<void> _confirmCancelShare(ShareRecordDto record) async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('取消分享'),
        content: Text('取消后「${record.title}」的分享链接将立即失效，确定取消吗？'),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(false),
            child: const Text('保留'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(ctx).pop(true),
            child: const Text('确认取消'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;
    try {
      await rust_api.cancelShares(
        shareIds: AppController.toUint64List(<BigInt>[record.shareId]),
      );
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(const SnackBar(content: Text('已取消该分享链接')));
      await _loadMyShares();
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('取消分享失败：$err')));
    }
  }

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final textTheme = Theme.of(context).textTheme;

    if (!widget.controller.hasAccount) {
      return Scaffold(
        appBar: AppBar(title: const Text('分享与转存')),
        body: const EmptyStateView(
          icon: Icons.share_rounded,
          title: '请先登录百度网盘账号',
          subtitle: '登录后可一键解析粘贴的分享口令并转存，同时管理已创建的分享链接。',
        ),
      );
    }

    return DefaultTabController(
      length: 2,
      child: Scaffold(
        appBar: AppBar(
          title: const Text('分享与转存'),
          actions: [
            IconButton(
              tooltip: '刷新我的分享',
              onPressed: _loadMyShares,
              icon: const Icon(Icons.refresh_rounded),
            ),
          ],
          bottom: TabBar(
            indicatorColor: tokens.accent,
            labelColor: tokens.accent,
            unselectedLabelColor: tokens.textSecondary,
            dividerColor: tokens.borderHairline,
            tabs: <Widget>[
              const Tab(text: '转存链接'),
              Tab(
                text: _myShares.isEmpty ? '我的分享' : '我的分享 (${_myShares.length})',
              ),
            ],
          ),
        ),
        body: TabBarView(
          children: <Widget>[
            _buildResolveTab(tokens, textTheme),
            _buildMySharesTab(tokens, textTheme),
          ],
        ),
      ),
    );
  }

  Widget _buildResolveTab(AppTokens tokens, TextTheme textTheme) {
    return ListView(
      padding: const EdgeInsets.all(AppSpacing.l),
      children: [
        _buildResolveCard(tokens, textTheme),
        if (_resolved != null) ...[
          const SizedBox(height: AppSpacing.l),
          _buildResolvedFilesCard(tokens, textTheme),
        ],
      ],
    );
  }

  Widget _buildMySharesTab(AppTokens tokens, TextTheme textTheme) {
    return RefreshIndicator(
      onRefresh: _loadMyShares,
      child: ListView(
        padding: const EdgeInsets.all(AppSpacing.l),
        children: [_buildMySharesSection(tokens, textTheme)],
      ),
    );
  }

  Widget _buildResolveCard(AppTokens tokens, TextTheme textTheme) {
    return SectionCard(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text('解析并转存分享链接', style: textTheme.titleMedium),
          const SizedBox(height: AppSpacing.xs),
          Text(
            '支持直接粘贴整段含标题与提取码的百度网盘分享口令。',
            style: textTheme.bodySmall?.copyWith(color: tokens.textDim),
          ),
          const SizedBox(height: AppSpacing.m),
          TextField(
            controller: _linkCtrl,
            maxLines: 3,
            minLines: 2,
            decoration: const InputDecoration(
              hintText: '粘贴 https://pan.baidu.com/s/... 或完整分享文案',
            ),
          ),
          const SizedBox(height: AppSpacing.m),
          Row(
            children: [
              Expanded(
                child: TextField(
                  controller: _codeCtrl,
                  decoration: const InputDecoration(hintText: '提取码（可留空自动识别）'),
                ),
              ),
              const SizedBox(width: AppSpacing.s),
              IconButton.outlined(
                tooltip: '粘贴剪贴板',
                onPressed: () async {
                  final clip = await Clipboard.getData('text/plain');
                  if (!mounted) return;
                  if (clip?.text != null && clip!.text!.trim().isNotEmpty) {
                    _linkCtrl.text = clip.text!.trim();
                  }
                },
                icon: const Icon(Icons.content_paste_rounded),
              ),
            ],
          ),
          if (_resolveError != null) ...[
            const SizedBox(height: AppSpacing.s),
            Text(
              _resolveError!,
              style: textTheme.bodySmall?.copyWith(color: tokens.danger),
            ),
          ],
          const SizedBox(height: AppSpacing.m),
          FilledButton.icon(
            onPressed: _resolving ? null : _resolveLink,
            icon: _resolving
                ? const SizedBox(
                    width: 16,
                    height: 16,
                    child: CircularProgressIndicator(strokeWidth: 2),
                  )
                : const Icon(Icons.search_rounded),
            label: const Text('解析分享内容'),
          ),
        ],
      ),
    );
  }

  Widget _buildResolvedFilesCard(AppTokens tokens, TextTheme textTheme) {
    final resolved = _resolved!;
    final allSelected =
        _currentShareFiles.isNotEmpty &&
        _currentShareFiles.every((e) => _selectedShareIds.contains(e.fsId));

    return SectionCard(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Expanded(
                child: Text(
                  resolved.title,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: textTheme.titleMedium,
                ),
              ),
              TextButton(
                onPressed: () {
                  setState(() {
                    if (allSelected) {
                      _selectedShareIds.clear();
                    } else {
                      _selectedShareIds
                        ..clear()
                        ..addAll(_currentShareFiles.map((e) => e.fsId));
                    }
                  });
                },
                child: Text(allSelected ? '取消全选' : '全选本层'),
              ),
            ],
          ),
          if (_dirStack.isNotEmpty)
            SizedBox(
              height: 34,
              child: ListView.separated(
                scrollDirection: Axis.horizontal,
                itemCount: _dirStack.length,
                separatorBuilder: (_, _) => Center(
                  child: Icon(
                    Icons.chevron_right_rounded,
                    size: 15,
                    color: tokens.textDim,
                  ),
                ),
                itemBuilder: (_, idx) {
                  final isLast = idx == _dirStack.length - 1;
                  return InkWell(
                    borderRadius: AppRadius.borderS,
                    onTap: isLast
                        ? null
                        : () => unawaited(_jumpToStackIndex(idx)),
                    child: Padding(
                      padding: const EdgeInsets.symmetric(
                        horizontal: AppSpacing.xs,
                      ),
                      child: Center(
                        child: Text(
                          _dirStack[idx].$1,
                          style: textTheme.labelSmall?.copyWith(
                            color: isLast ? tokens.textPrimary : tokens.accent,
                            fontWeight: isLast
                                ? FontWeight.w600
                                : FontWeight.w400,
                          ),
                        ),
                      ),
                    ),
                  );
                },
              ),
            ),
          Divider(height: 1, color: tokens.borderHairline),
          for (final item in _currentShareFiles)
            Row(
              children: [
                Checkbox(
                  value: _selectedShareIds.contains(item.fsId),
                  onChanged: (checked) {
                    setState(() {
                      if (checked == true) {
                        _selectedShareIds.add(item.fsId);
                      } else {
                        _selectedShareIds.remove(item.fsId);
                      }
                    });
                  },
                ),
                Expanded(
                  child: InkWell(
                    borderRadius: AppRadius.borderM,
                    onTap: item.isDir
                        ? () =>
                              unawaited(_openShareSubdir(item.name, item.path))
                        : () {
                            setState(() {
                              if (_selectedShareIds.contains(item.fsId)) {
                                _selectedShareIds.remove(item.fsId);
                              } else {
                                _selectedShareIds.add(item.fsId);
                              }
                            });
                          },
                    child: Padding(
                      padding: const EdgeInsets.symmetric(
                        vertical: AppSpacing.s,
                        horizontal: AppSpacing.xs,
                      ),
                      child: Row(
                        children: [
                          FileTypeBadge(
                            category: item.category,
                            isDir: item.isDir,
                            size: 36,
                          ),
                          const SizedBox(width: AppSpacing.m),
                          Expanded(
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Text(
                                  item.name,
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                  style: textTheme.bodyMedium?.copyWith(
                                    fontWeight: FontWeight.w500,
                                  ),
                                ),
                                Text(
                                  item.isDir
                                      ? '文件夹 · 点击进入浏览'
                                      : AppFormatters.formatBigBytes(
                                          item.sizeBytes,
                                        ),
                                  style: textTheme.labelSmall
                                      ?.copyWith(color: tokens.textDim)
                                      .tabular,
                                ),
                              ],
                            ),
                          ),
                          if (item.isDir)
                            Icon(
                              Icons.chevron_right_rounded,
                              color: tokens.textDim,
                            ),
                        ],
                      ),
                    ),
                  ),
                ),
              ],
            ),
          const SizedBox(height: AppSpacing.m),
          InkWell(
            borderRadius: AppRadius.borderM,
            onTap: _pickTargetDir,
            child: Container(
              padding: const EdgeInsets.symmetric(
                horizontal: AppSpacing.m,
                vertical: AppSpacing.m,
              ),
              decoration: BoxDecoration(
                color: tokens.panel,
                borderRadius: AppRadius.borderM,
                border: Border.all(color: tokens.borderSubtle),
              ),
              child: Row(
                children: [
                  Icon(Icons.folder_rounded, color: tokens.accent),
                  const SizedBox(width: AppSpacing.s),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          '转存目标目录（点击选择）',
                          style: textTheme.labelSmall?.copyWith(
                            color: tokens.textDim,
                          ),
                        ),
                        Text(
                          _targetDir,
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
                  Icon(Icons.chevron_right_rounded, color: tokens.textDim),
                ],
              ),
            ),
          ),
          const SizedBox(height: AppSpacing.m),
          FilledButton.icon(
            onPressed: _saving ? null : _saveSelected,
            icon: _saving
                ? const SizedBox(
                    width: 16,
                    height: 16,
                    child: CircularProgressIndicator(strokeWidth: 2),
                  )
                : const Icon(Icons.save_alt_rounded),
            label: Text('一键转存已选 (${_selectedShareIds.length})'),
          ),
        ],
      ),
    );
  }

  Widget _buildMySharesSection(AppTokens tokens, TextTheme textTheme) {
    if (_loadingMyShares) {
      return const Padding(
        padding: EdgeInsets.all(AppSpacing.xl),
        child: Center(child: CircularProgressIndicator()),
      );
    }
    if (_mySharesError != null) {
      return EmptyStateView(
        icon: Icons.error_outline_rounded,
        title: '加载我的分享失败',
        subtitle: _mySharesError!,
        actionLabel: '重试',
        onAction: _loadMyShares,
      );
    }
    if (_myShares.isEmpty) {
      return const EmptyStateView(
        icon: Icons.link_off_rounded,
        title: '暂无分享记录',
        subtitle: '在文件页点击文件右侧更多菜单或长按多选即可创建分享链接。',
      );
    }

    return Column(
      children: _myShares
          .map(
            (record) => Padding(
              padding: const EdgeInsets.only(bottom: AppSpacing.s),
              child: SectionCard(
                padding: const EdgeInsets.all(AppSpacing.m),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Row(
                      children: [
                        Expanded(
                          child: Text(
                            record.title,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: textTheme.bodyMedium?.copyWith(
                              fontWeight: FontWeight.w500,
                            ),
                          ),
                        ),
                        Container(
                          padding: const EdgeInsets.symmetric(
                            horizontal: AppSpacing.s,
                            vertical: AppSpacing.xs,
                          ),
                          decoration: BoxDecoration(
                            color:
                                (record.expired
                                        ? tokens.danger
                                        : tokens.success)
                                    .withValues(alpha: 0.14),
                            borderRadius: AppRadius.borderPill,
                          ),
                          child: Text(
                            record.expired ? '已失效' : record.expiryLabel,
                            style: textTheme.labelSmall?.copyWith(
                              color: record.expired
                                  ? tokens.danger
                                  : tokens.success,
                            ),
                          ),
                        ),
                      ],
                    ),
                    const SizedBox(height: AppSpacing.xs),
                    Text(
                      '${record.link}${record.extractCode != null ? '  提取码：${record.extractCode}' : ''}',
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: textTheme.labelSmall?.copyWith(
                        color: tokens.textDim,
                        fontFamily: 'monospace',
                      ),
                    ),
                    const SizedBox(height: AppSpacing.s),
                    Row(
                      children: [
                        OutlinedButton.icon(
                          onPressed: () async {
                            await Clipboard.setData(
                              ClipboardData(text: record.copyText),
                            );
                            if (!mounted) return;
                            HapticFeedback.selectionClick();
                            ScaffoldMessenger.of(context).showSnackBar(
                              const SnackBar(content: Text('已复制完整分享口令')),
                            );
                          },
                          icon: const Icon(Icons.copy_rounded, size: 16),
                          label: const Text('复制口令'),
                        ),
                        const Spacer(),
                        PopupMenuButton<String>(
                          tooltip: '更多操作',
                          icon: Icon(
                            Icons.more_vert_rounded,
                            color: tokens.textSecondary,
                          ),
                          onSelected: (value) {
                            if (value == 'cancel') {
                              unawaited(_confirmCancelShare(record));
                            }
                          },
                          itemBuilder: (_) => <PopupMenuEntry<String>>[
                            PopupMenuItem<String>(
                              value: 'cancel',
                              child: Text(
                                '取消分享',
                                style: TextStyle(color: tokens.danger),
                              ),
                            ),
                          ],
                        ),
                      ],
                    ),
                  ],
                ),
              ),
            ),
          )
          .toList(growable: false),
    );
  }
}
