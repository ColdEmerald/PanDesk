import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../core/formatters.dart';
import '../../../core/widgets/empty_state_view.dart';
import '../../../core/widgets/section_card.dart';
import '../../../core/widgets/telemetry_widgets.dart';
import '../../../src/rust/api.dart' as rust_api;
import '../../../src/rust/dto.dart';

/// 移动端传输队列与离线下载页（下载 / 上传 / 离线下载三合一，实时速率监控）。
class TransfersPage extends StatefulWidget {
  const TransfersPage({super.key, required this.controller});

  final AppController controller;

  @override
  State<TransfersPage> createState() => _TransfersPageState();
}

class _TransfersPageState extends State<TransfersPage> {
  String _segment = 'all';
  bool _cloudLoading = false;
  String? _cloudError;
  List<CloudDlTaskDto> _cloudTasks = const <CloudDlTaskDto>[];

  Future<void> _loadCloudTasks() async {
    if (!widget.controller.hasAccount) return;
    setState(() {
      _cloudLoading = true;
      _cloudError = null;
    });
    try {
      final list = await rust_api.listCloudDlTasks();
      if (!mounted) return;
      setState(() {
        _cloudTasks = list;
        _cloudLoading = false;
      });
    } catch (err) {
      if (!mounted) return;
      setState(() {
        _cloudError = err.toString();
        _cloudLoading = false;
      });
    }
  }

  Future<void> _promptAddCloudTask() async {
    final urlCtrl = TextEditingController();
    final dirCtrl = TextEditingController(text: '/');
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('新建离线下载任务'),
        content: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            TextField(
              controller: urlCtrl,
              maxLines: 3,
              minLines: 2,
              autofocus: true,
              decoration: const InputDecoration(
                hintText: '粘贴磁力链 (magnet:?) / HTTP / FTP / ed2k 链接',
              ),
            ),
            const SizedBox(height: AppSpacing.m),
            TextField(
              controller: dirCtrl,
              decoration: const InputDecoration(
                labelText: '保存到网盘目录',
                hintText: '/',
              ),
            ),
          ],
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(false),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(ctx).pop(true),
            child: const Text('提交离线任务'),
          ),
        ],
      ),
    );
    final url = urlCtrl.text.trim();
    final dir = dirCtrl.text.trim().isEmpty ? '/' : dirCtrl.text.trim();
    urlCtrl.dispose();
    dirCtrl.dispose();
    if (confirmed != true || url.isEmpty || !mounted) return;

    try {
      await rust_api.addCloudDlTask(sourceUrl: url, savePath: dir);
      if (!mounted) return;
      HapticFeedback.lightImpact();
      ScaffoldMessenger.of(context)
          .showSnackBar(const SnackBar(content: Text('离线下载任务已提交至百度云端')));
      await _loadCloudTasks();
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('提交离线任务失败：$err')));
    }
  }

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final textTheme = Theme.of(context).textTheme;

    return ListenableBuilder(
      listenable: widget.controller,
      builder: (_, _) {
        final queue = widget.controller.transfers;
        return Scaffold(
          appBar: AppBar(
            title: const Text('传输队列'),
            actions: [
              if (_segment != 'cloud') ...[
                IconButton(
                  tooltip: '全部暂停',
                  onPressed: () =>
                      unawaited(widget.controller.pauseAllTransfers()),
                  icon: const Icon(Icons.pause_circle_outline_rounded),
                ),
                IconButton(
                  tooltip: '全部继续',
                  onPressed: () =>
                      unawaited(widget.controller.resumeAllTransfers()),
                  icon: const Icon(Icons.play_circle_outline_rounded),
                ),
                IconButton(
                  tooltip: '清空已完成记录',
                  onPressed: () =>
                      unawaited(widget.controller.clearCompletedTransfers()),
                  icon: const Icon(Icons.cleaning_services_rounded),
                ),
              ] else ...[
                IconButton(
                  tooltip: '刷新离线列表',
                  onPressed: _loadCloudTasks,
                  icon: const Icon(Icons.refresh_rounded),
                ),
              ],
            ],
          ),
          floatingActionButton:
              _segment == 'cloud' && widget.controller.hasAccount
              ? FloatingActionButton.extended(
                  onPressed: _promptAddCloudTask,
                  backgroundColor: tokens.accent,
                  foregroundColor: tokens.onAccent,
                  icon: const Icon(Icons.add_link_rounded),
                  label: const Text('新建离线'),
                )
              : null,
          body: Column(
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(
                  AppSpacing.l,
                  AppSpacing.s,
                  AppSpacing.l,
                  AppSpacing.m,
                ),
                child: _buildSpeedBanner(queue, tokens, textTheme),
              ),
              Padding(
                padding: const EdgeInsets.symmetric(horizontal: AppSpacing.l),
                child: SegmentedButton<String>(
                  showSelectedIcon: false,
                  segments: const <ButtonSegment<String>>[
                    ButtonSegment<String>(value: 'all', label: Text('全部')),
                    ButtonSegment<String>(value: 'download', label: Text('下载')),
                    ButtonSegment<String>(value: 'upload', label: Text('上传')),
                    ButtonSegment<String>(value: 'cloud', label: Text('离线')),
                  ],
                  selected: <String>{_segment},
                  onSelectionChanged: (next) {
                    final chosen = next.first;
                    setState(() => _segment = chosen);
                    if (chosen == 'cloud') {
                      unawaited(_loadCloudTasks());
                    }
                  },
                ),
              ),
              const SizedBox(height: AppSpacing.m),
              Expanded(
                child: _segment == 'cloud'
                    ? _buildCloudList(tokens, textTheme)
                    : _buildLocalTransferList(queue, tokens, textTheme),
              ),
            ],
          ),
        );
      },
    );
  }

  Widget _buildSpeedBanner(
    TransferQueueDto queue,
    AppTokens tokens,
    TextTheme textTheme,
  ) {
    final activeCount = queue.activeDownloads + queue.activeUploads;
    return DecoratedBox(
      decoration: BoxDecoration(
        color: tokens.panel,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: tokens.borderSubtle),
      ),
      child: Padding(
        padding: const EdgeInsets.symmetric(
          horizontal: AppSpacing.l,
          vertical: 14,
        ),
        child: Column(
          children: [
            Row(
              children: [
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        '↓ ${AppFormatters.formatBigSpeed(queue.downloadSpeedBps)}',
                        style: textTheme.headlineSmall
                            ?.copyWith(
                              color: tokens.accent,
                              fontFamily: 'monospace',
                            )
                            .tabular,
                      ),
                      const SizedBox(height: 2),
                      Text(
                        activeCount > 0 ? '$activeCount 个任务传输中' : '当前队列空闲',
                        style: textTheme.labelSmall?.copyWith(
                          color: tokens.textDim,
                        ),
                      ),
                    ],
                  ),
                ),
                SpeedSparkBarChart(
                  samples: widget.controller.downloadSpeedHistory,
                ),
              ],
            ),
            const SizedBox(height: AppSpacing.m),
            Divider(height: 1, thickness: 0.8, color: tokens.borderHairline),
            const SizedBox(height: AppSpacing.s),
            Row(
              mainAxisAlignment: MainAxisAlignment.spaceBetween,
              children: [
                Text(
                  '↑ 上行 ${AppFormatters.formatBigSpeed(queue.uploadSpeedBps)}',
                  style: textTheme.labelSmall
                      ?.copyWith(color: tokens.success)
                      .tabular,
                ),
                Text(
                  '已完成 ${queue.completedCount} 项',
                  style: textTheme.labelSmall
                      ?.copyWith(color: tokens.textSecondary)
                      .tabular,
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildLocalTransferList(
    TransferQueueDto queue,
    AppTokens tokens,
    TextTheme textTheme,
  ) {
    final filtered = queue.tasks
        .where((t) => _segment == 'all' || t.direction == _segment)
        .toList(growable: false);

    if (filtered.isEmpty) {
      return const EmptyStateView(
        icon: Icons.swap_vert_circle_outlined,
        title: '传输队列空闲',
        subtitle: '下载或上传任务将自动采用多线程分片与断点续传调度。',
      );
    }

    return ListView.separated(
      padding: const EdgeInsets.fromLTRB(
        AppSpacing.l,
        0,
        AppSpacing.l,
        AppSpacing.xl,
      ),
      itemCount: filtered.length,
      separatorBuilder: (_, _) => const SizedBox(height: AppSpacing.s),
      itemBuilder: (_, index) {
        final task = filtered[index];
        final total = task.totalBytes.toDouble();
        final done = task.transferredBytes.toDouble();
        final progress = total > 0
            ? (done / total).clamp(0.0, 1.0)
            : (task.status == 'completed' ? 1.0 : 0.0);
        final isRunning = task.status == 'running';
        final isPausedOrFailed =
            task.status == 'paused' || task.status == 'failed';

        return SectionCard(
          padding: const EdgeInsets.all(AppSpacing.m),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Row(
                children: [
                  Icon(
                    task.direction == 'upload'
                        ? Icons.arrow_upward_rounded
                        : Icons.arrow_downward_rounded,
                    size: 18,
                    color: task.direction == 'upload'
                        ? tokens.success
                        : tokens.brand,
                  ),
                  const SizedBox(width: AppSpacing.s),
                  Expanded(
                    child: Text(
                      task.fileName,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: textTheme.bodyMedium?.copyWith(
                        fontWeight: FontWeight.w500,
                      ),
                    ),
                  ),
                  if (task.encrypted)
                    Padding(
                      padding: const EdgeInsets.only(right: AppSpacing.xs),
                      child: Icon(
                        Icons.lock_rounded,
                        size: 15,
                        color: tokens.warning,
                      ),
                    ),
                  if (isRunning || task.status == 'pending')
                    IconButton(
                      tooltip: '暂停',
                      onPressed: () =>
                          unawaited(widget.controller.pauseTransfer(task.id)),
                      icon: const Icon(Icons.pause_rounded, size: 20),
                    ),
                  if (isPausedOrFailed)
                    IconButton(
                      tooltip: '继续 / 重试',
                      onPressed: () =>
                          unawaited(widget.controller.resumeTransfer(task.id)),
                      icon: const Icon(Icons.play_arrow_rounded, size: 20),
                    ),
                  IconButton(
                    tooltip: '移除任务',
                    onPressed: () =>
                        unawaited(widget.controller.cancelTransfer(task.id)),
                    icon: Icon(
                      Icons.close_rounded,
                      size: 20,
                      color: tokens.textDim,
                    ),
                  ),
                ],
              ),
              const SizedBox(height: AppSpacing.s),
              ClipRRect(
                borderRadius: AppRadius.borderPill,
                child: LinearProgressIndicator(
                  value: progress,
                  minHeight: 5,
                  backgroundColor: tokens.surfaceActive,
                  valueColor: AlwaysStoppedAnimation<Color>(
                    task.status == 'failed'
                        ? tokens.danger
                        : task.status == 'completed'
                        ? tokens.success
                        : tokens.accent,
                  ),
                ),
              ),
              const SizedBox(height: AppSpacing.s),
              Row(
                mainAxisAlignment: MainAxisAlignment.spaceBetween,
                children: [
                  Text(
                    '${AppFormatters.formatBigBytes(task.transferredBytes)} / ${AppFormatters.formatBigBytes(task.totalBytes)}',
                    style: textTheme.labelSmall?.copyWith(
                      color: tokens.textDim,
                      fontFamily: 'monospace',
                    ),
                  ),
                  Text(
                    _statusLabel(task),
                    style: textTheme.labelSmall?.copyWith(
                      color: task.status == 'failed'
                          ? tokens.danger
                          : tokens.textSecondary,
                    ),
                  ),
                ],
              ),
              if (task.errorMessage != null &&
                  task.errorMessage!.isNotEmpty) ...[
                const SizedBox(height: AppSpacing.xs),
                Text(
                  task.errorMessage!,
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  style: textTheme.labelSmall?.copyWith(color: tokens.danger),
                ),
              ],
            ],
          ),
        );
      },
    );
  }

  String _statusLabel(TransferTaskDto task) {
    return switch (task.status) {
      'running' => AppFormatters.formatBigSpeed(task.speedBps),
      'pending' => '排队等待中',
      'paused' => '已暂停',
      'completed' => '已完成',
      'failed' => '传输失败',
      _ => task.status,
    };
  }

  Widget _buildCloudList(AppTokens tokens, TextTheme textTheme) {
    if (!widget.controller.hasAccount) {
      return const EmptyStateView(
        icon: Icons.cloud_download_rounded,
        title: '请先登录账号',
        subtitle: '登录后即可提交磁力链 / HTTP 链接至百度云端离线下载。',
      );
    }
    if (_cloudLoading) {
      return const Center(child: CircularProgressIndicator());
    }
    if (_cloudError != null) {
      return EmptyStateView(
        icon: Icons.error_outline_rounded,
        title: '拉取离线任务失败',
        subtitle: _cloudError!,
        actionLabel: '重试',
        onAction: _loadCloudTasks,
      );
    }
    if (_cloudTasks.isEmpty) {
      return EmptyStateView(
        icon: Icons.cloud_download_outlined,
        title: '暂无云端离线下载任务',
        subtitle: '点击右下角「新建离线」提交磁力链或 HTTP 下载链接。',
        actionLabel: '新建离线任务',
        onAction: _promptAddCloudTask,
      );
    }

    return RefreshIndicator(
      onRefresh: _loadCloudTasks,
      child: ListView.separated(
        padding: const EdgeInsets.fromLTRB(AppSpacing.l, 0, AppSpacing.l, 88),
        itemCount: _cloudTasks.length,
        separatorBuilder: (_, _) => const SizedBox(height: AppSpacing.s),
        itemBuilder: (_, index) {
          final task = _cloudTasks[index];
          return SectionCard(
            padding: const EdgeInsets.all(AppSpacing.m),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Row(
                  children: [
                    Expanded(
                      child: Text(
                        task.taskName.isEmpty ? task.sourceUrl : task.taskName,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: textTheme.bodyMedium?.copyWith(
                          fontWeight: FontWeight.w500,
                        ),
                      ),
                    ),
                    IconButton(
                      tooltip: task.isRunning ? '取消任务' : '删除记录',
                      onPressed: () async {
                        try {
                          if (task.isRunning) {
                            await rust_api.cancelCloudDlTask(
                              taskId: task.taskId,
                            );
                          } else {
                            await rust_api.deleteCloudDlTask(
                              taskId: task.taskId,
                            );
                          }
                          if (!mounted) return;
                          await _loadCloudTasks();
                        } catch (err) {
                          if (!mounted) return;
                          ScaffoldMessenger.of(
                            context,
                          ).showSnackBar(SnackBar(content: Text('操作失败：$err')));
                        }
                      },
                      icon: const Icon(Icons.delete_outline_rounded, size: 20),
                    ),
                  ],
                ),
                const SizedBox(height: AppSpacing.s),
                ClipRRect(
                  borderRadius: AppRadius.borderPill,
                  child: LinearProgressIndicator(
                    value: task.progress.clamp(0.0, 1.0),
                    minHeight: 5,
                    backgroundColor: tokens.surfaceActive,
                  ),
                ),
                const SizedBox(height: AppSpacing.s),
                Row(
                  mainAxisAlignment: MainAxisAlignment.spaceBetween,
                  children: [
                    Text(
                      '保存至 ${task.savePath}',
                      style: textTheme.labelSmall?.copyWith(
                        color: tokens.textDim,
                      ),
                    ),
                    Text(
                      task.statusLabel,
                      style: textTheme.labelSmall?.copyWith(
                        color: task.isCompleted
                            ? tokens.success
                            : tokens.textSecondary,
                      ),
                    ),
                  ],
                ),
              ],
            ),
          );
        },
      ),
    );
  }
}
