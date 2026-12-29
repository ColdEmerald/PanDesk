import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../core/formatters.dart';
import '../../../core/widgets/empty_state_view.dart';
import '../../../core/widgets/file_type_badge.dart';
import '../../../src/rust/api.dart' as rust_api;
import '../../../src/rust/dto.dart';

/// 百度网盘回收站管理页（追加式分页、全选/取消全选、底部固定批量操作条与高危确认）。
class RecycleBinPage extends StatefulWidget {
  const RecycleBinPage({super.key});

  @override
  State<RecycleBinPage> createState() => _RecycleBinPageState();
}

class _RecycleBinPageState extends State<RecycleBinPage> {
  final ScrollController _scrollCtrl = ScrollController();

  bool _loading = true;
  bool _loadingMore = false;
  bool _busy = false;
  int _page = 1;
  bool _hasMore = false;
  String? _error;
  List<RecycleEntryDto> _entries = <RecycleEntryDto>[];
  final Set<BigInt> _selected = <BigInt>{};

  @override
  void initState() {
    super.initState();
    _scrollCtrl.addListener(_onScroll);
    unawaited(_loadPage(1, append: false));
  }

  @override
  void dispose() {
    _scrollCtrl.dispose();
    super.dispose();
  }

  void _onScroll() {
    if (_loadingMore || _loading || !_hasMore) return;
    if (_scrollCtrl.position.pixels >=
        _scrollCtrl.position.maxScrollExtent - 200) {
      unawaited(_loadPage(_page + 1, append: true));
    }
  }

  Future<void> _loadPage(int page, {required bool append}) async {
    setState(() {
      if (append) {
        _loadingMore = true;
      } else {
        _loading = true;
        _error = null;
      }
    });
    try {
      final res = await rust_api.listRecycleBin(page: page);
      if (!mounted) return;
      setState(() {
        if (append) {
          final seen = _entries.map((e) => e.fsId).toSet();
          for (final item in res.entries) {
            if (seen.add(item.fsId)) {
              _entries.add(item);
            }
          }
          _loadingMore = false;
        } else {
          _entries = List<RecycleEntryDto>.from(res.entries);
          _selected.clear();
          _loading = false;
        }
        _page = res.page;
        _hasMore = res.hasMore;
      });
    } catch (err) {
      if (!mounted) return;
      setState(() {
        if (append) {
          _loadingMore = false;
          ScaffoldMessenger.of(context)
              .showSnackBar(SnackBar(content: Text('加载更多失败：$err')));
        } else {
          _error = err.toString();
          _loading = false;
        }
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
      HapticFeedback.lightImpact();
      ScaffoldMessenger.of(
        context,
      ).showSnackBar(SnackBar(content: Text('已还原 ${target.length} 项至原网盘路径')));
      await _loadPage(1, append: false);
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
      HapticFeedback.lightImpact();
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('已彻底删除 ${target.length} 项')));
      await _loadPage(1, append: false);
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
        content: const Text('将永久清空回收站内全部文件，无法恢复。确定继续吗？'),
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
      await _loadPage(1, append: false);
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
    final allSelected =
        _entries.isNotEmpty &&
        _entries.every((e) => _selected.contains(e.fsId));

    return Scaffold(
      appBar: AppBar(
        title: Text(
          _selected.isEmpty ? '回收站' : '已选 ${_selected.length} 项',
          style: textTheme.titleLarge?.tabular,
        ),
        actions: [
          if (_entries.isNotEmpty)
            IconButton(
              tooltip: allSelected ? '取消全选' : '全选已加载项',
              onPressed: () {
                setState(() {
                  if (allSelected) {
                    _selected.clear();
                  } else {
                    _selected
                      ..clear()
                      ..addAll(_entries.map((e) => e.fsId));
                  }
                });
              },
              icon: Icon(
                allSelected ? Icons.deselect_rounded : Icons.select_all_rounded,
              ),
            ),
          IconButton(
            tooltip: '清空回收站',
            onPressed: (_busy || _entries.isEmpty) ? null : _clearAll,
            icon: Icon(
              Icons.delete_sweep_rounded,
              color: (_busy || _entries.isEmpty) ? null : tokens.danger,
            ),
          ),
        ],
      ),
      bottomNavigationBar: _selected.isNotEmpty
          ? Container(
              padding: const EdgeInsets.fromLTRB(
                AppSpacing.l,
                AppSpacing.m,
                AppSpacing.l,
                AppSpacing.m,
              ),
              decoration: BoxDecoration(
                color: tokens.panel,
                border: Border(top: BorderSide(color: tokens.borderHighlight)),
              ),
              child: SafeArea(
                top: false,
                child: Row(
                  children: [
                    Expanded(
                      child: FilledButton.icon(
                        onPressed: _busy
                            ? null
                            : () => _restoreSelected(_selected),
                        icon: const Icon(Icons.restore_rounded, size: 18),
                        label: Text('还原 (${_selected.length})'),
                      ),
                    ),
                    const SizedBox(width: AppSpacing.m),
                    Expanded(
                      child: OutlinedButton.icon(
                        onPressed: _busy
                            ? null
                            : () => _deleteSelected(_selected),
                        style: OutlinedButton.styleFrom(
                          foregroundColor: tokens.danger,
                          side: BorderSide(
                            color: tokens.danger.withValues(alpha: 0.5),
                          ),
                        ),
                        icon: const Icon(
                          Icons.delete_forever_rounded,
                          size: 18,
                        ),
                        label: Text('彻底删除 (${_selected.length})'),
                      ),
                    ),
                  ],
                ),
              ),
            )
          : null,
      body: SafeArea(
        child: _loading
            ? const Center(child: CircularProgressIndicator())
            : _error != null
            ? EmptyStateView(
                icon: Icons.error_outline_rounded,
                title: '加载回收站失败',
                subtitle: _error!,
                actionLabel: '重试',
                onAction: () => _loadPage(1, append: false),
              )
            : _entries.isEmpty
            ? const EmptyStateView(
                icon: Icons.delete_outline_rounded,
                title: '回收站是空的',
                subtitle: '删除的文件会在此暂存，方便您随时还原。',
              )
            : RefreshIndicator(
                onRefresh: () => _loadPage(1, append: false),
                child: ListView.separated(
                  controller: _scrollCtrl,
                  padding: const EdgeInsets.all(AppSpacing.l),
                  itemCount: _entries.length + 1,
                  separatorBuilder: (_, _) =>
                      const SizedBox(height: AppSpacing.s),
                  itemBuilder: (_, index) {
                    if (index == _entries.length) {
                      if (_loadingMore) {
                        return const Padding(
                          padding: EdgeInsets.symmetric(vertical: AppSpacing.m),
                          child: Center(
                            child: SizedBox(
                              width: 22,
                              height: 22,
                              child: CircularProgressIndicator(strokeWidth: 2),
                            ),
                          ),
                        );
                      }
                      if (_hasMore) {
                        return Center(
                          child: OutlinedButton(
                            onPressed: () => _loadPage(_page + 1, append: true),
                            child: const Text('加载更多'),
                          ),
                        );
                      }
                      return Padding(
                        padding: const EdgeInsets.symmetric(
                          vertical: AppSpacing.m,
                        ),
                        child: Center(
                          child: Text(
                            '已加载全部 ${_entries.length} 项',
                            style: textTheme.labelSmall
                                ?.copyWith(color: tokens.textDim)
                                .tabular,
                          ),
                        ),
                      );
                    }
                    final item = _entries[index];
                    final checked = _selected.contains(item.fsId);
                    return Material(
                      color: checked ? tokens.accentSoftBg : tokens.surface,
                      borderRadius: AppRadius.borderL,
                      child: InkWell(
                        borderRadius: AppRadius.borderL,
                        onTap: () {
                          HapticFeedback.selectionClick();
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
                                      style: textTheme.labelSmall
                                          ?.copyWith(color: tokens.textDim)
                                          .tabular,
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
