import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../core/formatters.dart';
import '../../../core/widgets/empty_state_view.dart';
import '../../../core/widgets/remote_directory_picker_sheet.dart';
import '../../../core/widgets/section_card.dart';
import '../../../core/widgets/telemetry_widgets.dart';
import '../../../src/rust/api.dart' as rust_api;
import '../../../src/rust/dto.dart';

/// 移动端传输队列与离线下载页（下载 / 上传 / 离线下载三合一，FluxDown 浸润进度卡与防误触设计）。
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
  String _lastCloudSaveDir = '/';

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
    var saveDir = _lastCloudSaveDir;

    final confirmed = await showModalBottomSheet<bool>(
      context: context,
      isScrollControlled: true,
      useSafeArea: true,
      showDragHandle: true,
      builder: (ctx) => StatefulBuilder(
        builder: (ctx, setSheetState) {
          final tokens = ctx.tokens;
          final bottomInset = MediaQuery.viewInsetsOf(ctx).bottom;
          return Padding(
            padding: EdgeInsets.fromLTRB(
              AppSpacing.xl,
              AppSpacing.xs,
              AppSpacing.xl,
              AppSpacing.xl + bottomInset,
            ),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Text('新建离线下载任务', style: Theme.of(ctx).textTheme.headlineSmall),
                const SizedBox(height: AppSpacing.m),
                TextField(
                  controller: urlCtrl,
                  maxLines: 3,
                  minLines: 2,
                  autofocus: true,
                  decoration: InputDecoration(
                    hintText: '粘贴 magnet:? / HTTP / FTP / ed2k 链接',
                    suffixIcon: IconButton(
                      tooltip: '粘贴剪贴板',
                      icon: const Icon(Icons.content_paste_rounded),
                      onPressed: () async {
                        final clip = await Clipboard.getData('text/plain');
                        if (clip?.text != null &&
                            clip!.text!.trim().isNotEmpty) {
                          urlCtrl.text = clip.text!.trim();
                        }
                      },
                    ),
                  ),
                ),
                const SizedBox(height: AppSpacing.m),
                InkWell(
                  borderRadius: AppRadius.borderM,
                  onTap: () async {
                    final picked = await RemoteDirectoryPickerSheet.show(
                      ctx,
                      controller: widget.controller,
                      title: '选择离线保存目录',
                      confirmLabel: '选定此目录',
                      initialPath: saveDir,
                    );
                    if (picked != null) {
                      setSheetState(() => saveDir = picked);
                    }
                  },
                  child: Container(
                    padding: const EdgeInsets.symmetric(
                      horizontal: AppSpacing.m,
                      vertical: AppSpacing.m,
                    ),
                    decoration: BoxDecoration(
                      color: tokens.surface,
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
                                '保存到网盘目录',
                                style: Theme.of(ctx).textTheme.labelSmall
                                    ?.copyWith(color: tokens.textDim),
                              ),
                              Text(
                                saveDir,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: Theme.of(ctx).textTheme.bodySmall
                                    ?.copyWith(
                                      color: tokens.textPrimary,
                                      fontFamily: 'monospace',
                                    ),
                              ),
                            ],
                          ),
                        ),
                        Icon(
                          Icons.chevron_right_rounded,
                          color: tokens.textDim,
                        ),
                      ],
                    ),
                  ),
                ),
                const SizedBox(height: AppSpacing.xl),
                FilledButton.icon(
                  onPressed: () => Navigator.of(ctx).pop(true),
                  icon: const Icon(Icons.cloud_download_rounded),
                  label: const Text('提交离线任务'),
                ),
              ],
            ),
          );
        },
      ),
    );
    final url = urlCtrl.text.trim();
    urlCtrl.dispose();
    if (confirmed != true || url.isEmpty || !mounted) return;
    _lastCloudSaveDir = saveDir;

    try {
      await rust_api.addCloudDlTask(sourceUrl: url, savePath: saveDir);
      if (!mounted) return;
      HapticFeedback.lightImpact();
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('已提交离线任务，保存至 $saveDir')));
      await _loadCloudTasks();
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('提交离线任务失败：$err')));
    }
  }

  Future<void> _confirmClearCompleted() async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('清空已完成记录'),
        content: const Text('仅清空传输列表中的已完成历史，不会删除手机本地已下载的文件。'),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(false),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(ctx).pop(true),
            child: const Text('清空记录'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;
    await widget.controller.clearCompletedTransfers();
  }

  Future<void> _confirmRemoveTask(TransferTaskDto task) async {
    if (task.status == 'completed') {
      await widget.controller.cancelTransfer(task.id);
      return;
    }
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('移除传输任务'),
        content: Text('确定取消并移除「${task.fileName}」吗？'),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(false),
            child: const Text('保留'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(ctx).pop(true),
            child: const Text('移除'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;
    await widget.controller.cancelTransfer(task.id);
  }

  void _showLocalPathDialog(TransferTaskDto task) {
    final tokens = context.tokens;
    showDialog<void>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('任务路径信息'),
        content: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              '本地路径',
              style: Theme.of(ctx).textTheme.labelSmall
                  ?.copyWith(color: tokens.textDim),
            ),
            const SizedBox(height: 2),
            SelectableText(
              task.localPath,
              style: Theme.of(ctx).textTheme.bodySmall
                  ?.copyWith(fontFamily: 'monospace'),
            ),
            const SizedBox(height: AppSpacing.m),
            Text(
              '网盘路径',
              style: Theme.of(ctx).textTheme.labelSmall
                  ?.copyWith(color: tokens.textDim),
            ),
            const SizedBox(height: 2),
            SelectableText(
              task.remotePath,
              style: Theme.of(ctx).textTheme.bodySmall
                  ?.copyWith(fontFamily: 'monospace'),
            ),
          ],
        ),
        actions: [
          TextButton(
            onPressed: () async {
              final messenger = ScaffoldMessenger.of(context);
              await Clipboard.setData(ClipboardData(text: task.localPath));
              if (!ctx.mounted) return;
              Navigator.of(ctx).pop();
              messenger.showSnackBar(
                const SnackBar(content: Text('已复制本地文件路径')),
              );
            },
            child: const Text('复制本地路径'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(ctx).pop(),
            child: const Text('关闭'),
          ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final textTheme = Theme.of(context).textTheme;

    return ValueListenableBuilder<TransferQueueDto>(
      valueListenable: widget.controller.transferNotifier,
      builder: (_, queue, _) {
        final hasActive = queue.tasks.any(
          (t) => t.status == 'running' || t.status == 'pending',
        );
        final hasPausedOrFailed = queue.tasks.any(
          (t) => t.status == 'paused' || t.status == 'failed',
        );
        final dlCount = queue.tasks
            .where((t) => t.direction == 'download')
            .length;
        final ulCount = queue.tasks
            .where((t) => t.direction == 'upload')
            .length;
        final cloudCount = _cloudTasks.length;

        return Scaffold(
          appBar: AppBar(
            title: const Text('传输队列'),
            actions: [
              if (_segment != 'cloud') ...[
                if (hasActive)
                  IconButton(
                    tooltip: '全部暂停',
                    onPressed: () =>
                        unawaited(widget.controller.pauseAllTransfers()),
                    icon: const Icon(Icons.pause_circle_outline_rounded),
                  )
                else if (hasPausedOrFailed)
                  IconButton(
                    tooltip: '全部继续',
                    onPressed: () =>
                        unawaited(widget.controller.resumeAllTransfers()),
                    icon: const Icon(Icons.play_circle_outline_rounded),
                  ),
                PopupMenuButton<String>(
                  tooltip: '更多队列操作',
                  icon: const Icon(Icons.more_vert_rounded),
                  onSelected: (value) {
                    if (value == 'clear_completed') {
                      unawaited(_confirmClearCompleted());
                    } else if (value == 'pause_all') {
                      unawaited(widget.controller.pauseAllTransfers());
                    } else if (value == 'resume_all') {
                      unawaited(widget.controller.resumeAllTransfers());
                    }
                  },
                  itemBuilder: (_) => <PopupMenuEntry<String>>[
                    PopupMenuItem<String>(
                      value: 'pause_all',
                      enabled: hasActive,
                      child: const Text('全部暂停'),
                    ),
                    PopupMenuItem<String>(
                      value: 'resume_all',
                      enabled: hasPausedOrFailed,
                      child: const Text('全部继续'),
                    ),
                    const PopupMenuDivider(),
                    PopupMenuItem<String>(
                      value: 'clear_completed',
                      enabled: queue.completedCount > 0,
                      child: const Text('清空已完成记录'),
                    ),
                  ],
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
                  segments: <ButtonSegment<String>>[
                    const ButtonSegment<String>(
                      value: 'all',
                      label: Text('全部'),
                    ),
                    ButtonSegment<String>(
                      value: 'download',
                      label: Text(dlCount > 0 ? '下载 $dlCount' : '下载'),
                    ),
                    ButtonSegment<String>(
                      value: 'upload',
                      label: Text(ulCount > 0 ? '上传 $ulCount' : '上传'),
                    ),
                    ButtonSegment<String>(
                      value: 'cloud',
                      label: Text(cloudCount > 0 ? '离线 $cloudCount' : '离线'),
                    ),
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
        final barColor = task.status == 'failed'
            ? tokens.danger
            : task.status == 'completed'
            ? tokens.success
            : task.direction == 'upload'
            ? tokens.success
            : tokens.accent;

        return ClipRRect(
          borderRadius: AppRadius.borderL,
          child: Container(
            decoration: BoxDecoration(
              color: tokens.surface,
              borderRadius: AppRadius.borderL,
              border: Border.all(color: tokens.borderSubtle),
            ),
            child: Stack(
              children: [
                if (isRunning && progress > 0)
                  Positioned.fill(
                    child: Align(
                      alignment: Alignment.centerLeft,
                      child: FractionallySizedBox(
                        widthFactor: progress,
                        heightFactor: 1.0,
                        child: ColoredBox(color: tokens.accentSoftBg),
                      ),
                    ),
                  ),
                Column(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Padding(
                      padding: const EdgeInsets.fromLTRB(
                        AppSpacing.m,
                        AppSpacing.s,
                        AppSpacing.xs,
                        AppSpacing.s,
                      ),
                      child: Row(
                        children: [
                          Container(
                            width: 34,
                            height: 34,
                            decoration: BoxDecoration(
                              color: barColor.withValues(alpha: 0.14),
                              borderRadius: AppRadius.borderM,
                            ),
                            child: Icon(
                              task.direction == 'upload'
                                  ? Icons.arrow_upward_rounded
                                  : Icons.arrow_downward_rounded,
                              size: 18,
                              color: barColor,
                            ),
                          ),
                          const SizedBox(width: AppSpacing.m),
                          Expanded(
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Row(
                                  children: [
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
                                        padding: const EdgeInsets.only(left: 4),
                                        child: Icon(
                                          Icons.lock_rounded,
                                          size: 14,
                                          color: tokens.warning,
                                        ),
                                      ),
                                  ],
                                ),
                                const SizedBox(height: 3),
                                Text(
                                  '${AppFormatters.formatBigBytes(task.transferredBytes)} / ${AppFormatters.formatBigBytes(task.totalBytes)} · ${_statusLabel(task)}',
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                  style: textTheme.labelSmall
                                      ?.copyWith(
                                        color: task.status == 'failed'
                                            ? tokens.danger
                                            : tokens.textDim,
                                      )
                                      .tabular,
                                ),
                                if (task.errorMessage != null &&
                                    task.errorMessage!.isNotEmpty) ...[
                                  const SizedBox(height: 2),
                                  Text(
                                    task.errorMessage!,
                                    maxLines: 1,
                                    overflow: TextOverflow.ellipsis,
                                    style: textTheme.labelSmall?.copyWith(
                                      color: tokens.danger,
                                    ),
                                  ),
                                ],
                              ],
                            ),
                          ),
                          if (isRunning || task.status == 'pending')
                            IconButton(
                              tooltip: '暂停',
                              onPressed: () => unawaited(
                                widget.controller.pauseTransfer(task.id),
                              ),
                              icon: const Icon(Icons.pause_rounded, size: 22),
                            )
                          else if (isPausedOrFailed)
                            IconButton(
                              tooltip: '继续 / 重试',
                              onPressed: () => unawaited(
                                widget.controller.resumeTransfer(task.id),
                              ),
                              icon: const Icon(
                                Icons.play_arrow_rounded,
                                size: 22,
                              ),
                            )
                          else
                            IconButton(
                              tooltip: '查看路径',
                              onPressed: () => _showLocalPathDialog(task),
                              icon: Icon(
                                Icons.folder_open_rounded,
                                size: 20,
                                color: tokens.textSecondary,
                              ),
                            ),
                          PopupMenuButton<String>(
                            tooltip: '更多操作',
                            icon: Icon(
                              Icons.more_vert_rounded,
                              size: 20,
                              color: tokens.textSecondary,
                            ),
                            onSelected: (value) {
                              if (value == 'path') {
                                _showLocalPathDialog(task);
                              } else if (value == 'remove') {
                                unawaited(_confirmRemoveTask(task));
                              }
                            },
                            itemBuilder: (_) => <PopupMenuEntry<String>>[
                              const PopupMenuItem<String>(
                                value: 'path',
                                child: Text('查看保存路径'),
                              ),
                              PopupMenuItem<String>(
                                value: 'remove',
                                child: Text(
                                  task.status == 'completed'
                                      ? '移除记录'
                                      : '取消并移除任务',
                                  style: TextStyle(color: tokens.danger),
                                ),
                              ),
                            ],
                          ),
                        ],
                      ),
                    ),
                    SizedBox(
                      height: 2.5,
                      child: LinearProgressIndicator(
                        value: progress,
                        minHeight: 2.5,
                        backgroundColor: Colors.transparent,
                        valueColor: AlwaysStoppedAnimation<Color>(barColor),
                      ),
                    ),
                  ],
                ),
              ],
            ),
          ),
        );
      },
    );
  }

  String _statusLabel(TransferTaskDto task) {
    return switch (task.status) {
      'running' => AppFormatters.formatBigSpeed(task.speedBps),
      'pending' => '排队中',
      'paused' => '已暂停',
      'completed' => '已完成',
      'failed' => '失败',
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
                    minHeight: 4,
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
