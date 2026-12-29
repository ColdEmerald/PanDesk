import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../core/formatters.dart';
import '../../../core/widgets/empty_state_view.dart';
import '../../../core/widgets/file_type_badge.dart';
import '../../../src/rust/api.dart' as rust_api;
import '../../../src/rust/dto.dart';

/// 百度网盘回收站管理页（分页浏览、批量还原、彻底删除、二级确认清空）。
class RecycleBinPage extends StatefulWidget {
  const RecycleBinPage({super.key});

  @override
  State<RecycleBinPage> createState() => _RecycleBinPageState();
}

class _RecycleBinPageState extends State<RecycleBinPage> {
  bool _loading = true;
  bool _busy = false;
  int _page = 1;
  bool _hasMore = false;
  String? _error;
  List<RecycleEntryDto> _entries = const <RecycleEntryDto>[];
  final Set<BigInt> _selected = <BigInt>{};

  @override
  void initState() {
    super.initState();
    unawaited(_loadPage(1));
  }

  Future<void> _loadPage(int page) async {
    setState(() {
      _loading = true;
      _error = null;
    });
    try {
      final res = await rust_api.listRecycleBin(page: page);
      if (!mounted) return;
      setState(() {
        _entries = res.entries;
        _page = res.page;
        _hasMore = res.hasMore;
        _selected.clear();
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

  Future<void> _restoreSelected(Iterable<BigInt> ids) async {
    final target = ids.toList(growable: false);
    if (target.isEmpty) return;
    setState(() => _busy = true);
    try {
      await rust_api.restoreRecycleEntries(
        fsIds: AppController.toUint64List(target),
      );
      if (!mounted) return;
      ScaffoldMessenger.of(
        context,
      ).showSnackBar(SnackBar(content: Text('已还原 ${target.length} 项至原网盘路径')));
      await _loadPage(_page);
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('还原失败：$err')));
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _deleteSelected(Iterable<BigInt> ids) async {
    final target = ids.toList(growable: false);
    if (target.isEmpty) return;
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('彻底删除确认'),
        content: Text('确定彻底删除选中的 ${target.length} 项吗？删除后将无法恢复。'),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(false),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(ctx).pop(true),
            child: const Text('彻底删除'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;

    setState(() => _busy = true);
    try {
      await rust_api.deleteRecycleEntries(
        fsIds: AppController.toUint64List(target),
      );
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('已彻底删除 ${target.length} 项')));
      await _loadPage(_page);
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('删除失败：$err')));
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _clearAll() async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('清空回收站'),
        content: const Text('确定永久清空整个回收站吗？所有文件将不可恢复。'),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(false),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(ctx).pop(true),
            child: const Text('确认清空'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;

    setState(() => _busy = true);
    try {
      await rust_api.clearRecycleBin();
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(const SnackBar(content: Text('已提交清空回收站请求')));
      await _loadPage(1);
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('清空失败：$err')));
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final textTheme = Theme.of(context).textTheme;

    return Scaffold(
      appBar: AppBar(
        title: Text(_selected.isEmpty ? '回收站' : '已选 ${_selected.length} 项'),
        actions: [
          if (_selected.isNotEmpty) ...[
            IconButton(
              tooltip: '还原选中项',
              onPressed: _busy ? null : () => _restoreSelected(_selected),
              icon: const Icon(Icons.restore_rounded),
            ),
            IconButton(
              tooltip: '彻底删除选中项',
              onPressed: _busy ? null : () => _deleteSelected(_selected),
              icon: Icon(Icons.delete_forever_rounded, color: tokens.danger),
            ),
          ] else ...[
            IconButton(
              tooltip: '清空回收站',
              onPressed: (_busy || _entries.isEmpty) ? null : _clearAll,
              icon: Icon(Icons.delete_sweep_rounded, color: tokens.danger),
            ),
          ],
        ],
      ),
      body: SafeArea(
        child: _loading
            ? const Center(child: CircularProgressIndicator())
            : _error != null
            ? EmptyStateView(
                icon: Icons.error_outline_rounded,
                title: '加载回收站失败',
                subtitle: _error!,
                actionLabel: '重试',
                onAction: () => _loadPage(_page),
              )
            : _entries.isEmpty
            ? const EmptyStateView(
                icon: Icons.delete_outline_rounded,
                title: '回收站是空的',
                subtitle: '删除的文件会在此暂存，方便您随时还原。',
              )
            : RefreshIndicator(
                onRefresh: () => _loadPage(1),
                child: ListView.separated(
                  padding: const EdgeInsets.all(AppSpacing.l),
                  itemCount: _entries.length + (_hasMore ? 1 : 0),
                  separatorBuilder: (_, _) =>
                      const SizedBox(height: AppSpacing.s),
                  itemBuilder: (_, index) {
                    if (index == _entries.length) {
                      return Center(
                        child: OutlinedButton(
                          onPressed: () => _loadPage(_page + 1),
                          child: const Text('加载下一页'),
                        ),
                      );
                    }
                    final item = _entries[index];
                    final checked = _selected.contains(item.fsId);
                    return Material(
                      color: checked
                          ? tokens.accent.withValues(alpha: 0.14)
                          : tokens.surface,
                      borderRadius: AppRadius.borderL,
                      child: InkWell(
                        borderRadius: AppRadius.borderL,
                        onTap: () {
                          setState(() {
                            if (checked) {
                              _selected.remove(item.fsId);
                            } else {
                              _selected.add(item.fsId);
                            }
                          });
                        },
                        child: Padding(
                          padding: const EdgeInsets.all(AppSpacing.m),
                          child: Row(
                            children: [
                              Checkbox(
                                value: checked,
                                onChanged: (_) {
                                  setState(() {
                                    if (checked) {
                                      _selected.remove(item.fsId);
                                    } else {
                                      _selected.add(item.fsId);
                                    }
                                  });
                                },
                              ),
                              FileTypeBadge(
                                category: item.category,
                                isDir: item.isDir,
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
                                    const SizedBox(height: AppSpacing.xs),
                                    Text(
                                      '${item.isDir ? '文件夹' : AppFormatters.formatBigBytes(item.sizeBytes)} · ${item.leftTimeLabel}',
                                      style: textTheme.labelSmall?.copyWith(
                                        color: tokens.textDim,
                                      ),
                                    ),
                                  ],
                                ),
                              ),
                              IconButton(
                                tooltip: '还原',
                                onPressed: _busy
                                    ? null
                                    : () =>
                                          _restoreSelected(<BigInt>[item.fsId]),
                                icon: const Icon(Icons.restore_rounded),
                              ),
                            ],
                          ),
                        ),
                      ),
                    );
                  },
                ),
              ),
      ),
    );
  }
}
