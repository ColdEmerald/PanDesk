import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../core/formatters.dart';
import '../../../core/widgets/empty_state_view.dart';
import '../../../src/rust/api.dart' as rust_api;
import '../../../src/rust/dto.dart';

/// 移动端在线文件预览页（图片双指缩放 / 切换原图、文本等宽预览、ZIP 压缩包目录清单）。
class FilePreviewPage extends StatefulWidget {
  const FilePreviewPage({
    super.key,
    required this.entry,
    required this.controller,
  });

  final FileEntryDto entry;
  final AppController controller;

  @override
  State<FilePreviewPage> createState() => _FilePreviewPageState();
}

class _FilePreviewPageState extends State<FilePreviewPage> {
  bool _loading = true;
  bool _loadingOriginal = false;
  FilePreviewDto? _preview;
  String? _error;

  @override
  void initState() {
    super.initState();
    unawaited(_loadPreview(originalImage: false));
  }

  Future<void> _loadPreview({required bool originalImage}) async {
    setState(() {
      if (originalImage) {
        _loadingOriginal = true;
      } else {
        _loading = true;
      }
      _error = null;
    });
    try {
      final res = await rust_api.previewFile(
        entry: widget.entry,
        originalImage: originalImage,
      );
      if (!mounted) return;
      setState(() {
        _preview = res;
        _loading = false;
        _loadingOriginal = false;
      });
    } catch (err) {
      if (!mounted) return;
      setState(() {
        _error = err.toString();
        _loading = false;
        _loadingOriginal = false;
      });
    }
  }

  Future<void> _enqueueDownload() async {
    try {
      await widget.controller.enqueueDownload(widget.entry);
      if (!mounted) return;
      ScaffoldMessenger.of(
        context,
      ).showSnackBar(SnackBar(content: Text('已加入下载队列：${widget.entry.name}')));
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('下载入队失败：$err')));
    }
  }

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final textTheme = Theme.of(context).textTheme;
    final preview = _preview;

    return Scaffold(
      appBar: AppBar(
        title: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              widget.entry.name,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: textTheme.titleMedium,
            ),
            Text(
              AppFormatters.formatBigBytes(widget.entry.sizeBytes),
              style: textTheme.labelSmall?.copyWith(color: tokens.textDim),
            ),
          ],
        ),
        actions: [
          if (preview != null && preview.kind == 'image' && preview.isThumbnail)
            TextButton(
              onPressed: _loadingOriginal
                  ? null
                  : () => _loadPreview(originalImage: true),
              child: _loadingOriginal
                  ? const SizedBox(
                      width: 16,
                      height: 16,
                      child: CircularProgressIndicator(strokeWidth: 2),
                    )
                  : const Text('原图'),
            ),
          IconButton(
            tooltip: '下载到本地',
            onPressed: _enqueueDownload,
            icon: const Icon(Icons.download_rounded),
          ),
        ],
      ),
      body: SafeArea(child: _buildBody(tokens, textTheme)),
    );
  }

  Widget _buildBody(AppTokens tokens, TextTheme textTheme) {
    if (_loading) {
      return const Center(child: CircularProgressIndicator());
    }
    if (_error != null) {
      return EmptyStateView(
        icon: Icons.error_outline_rounded,
        title: '无法加载预览',
        subtitle: _error!,
        actionLabel: '重试',
        onAction: () => _loadPreview(originalImage: false),
      );
    }
    final preview = _preview;
    if (preview == null) {
      return const EmptyStateView(
        icon: Icons.visibility_off_rounded,
        title: '暂无预览内容',
        subtitle: '可直接点击右上角按钮下载到本地查看。',
      );
    }

    if (preview.kind == 'image' && preview.imageBytes.isNotEmpty) {
      return InteractiveViewer(
        minScale: 0.5,
        maxScale: 4.0,
        child: Center(
          child: Image.memory(
            preview.imageBytes,
            fit: BoxFit.contain,
            gaplessPlayback: true,
          ),
        ),
      );
    }

    if ((preview.kind == 'text' || preview.kind == 'archive') &&
        preview.textContent != null) {
      return SingleChildScrollView(
        padding: const EdgeInsets.all(AppSpacing.l),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (preview.truncated)
              Padding(
                padding: const EdgeInsets.only(bottom: AppSpacing.m),
                child: Text(
                  '仅展示头部片段预览，完整内容请下载后查看。',
                  style: textTheme.labelSmall?.copyWith(color: tokens.warning),
                ),
              ),
            Container(
              padding: const EdgeInsets.all(AppSpacing.l),
              decoration: BoxDecoration(
                color: tokens.surface,
                borderRadius: AppRadius.borderL,
                border: Border.all(color: tokens.border),
              ),
              child: SelectableText(
                preview.textContent!,
                style: textTheme.bodySmall?.copyWith(
                  fontFamily: 'monospace',
                  color: tokens.textPrimary,
                  height: 1.5,
                ),
              ),
            ),
          ],
        ),
      );
    }

    return EmptyStateView(
      icon: Icons.insert_drive_file_rounded,
      title: '暂不支持在线预览此格式',
      subtitle: preview.message ?? '您可以将其加入多线程下载队列保存至本机。',
      actionLabel: '下载到本地',
      onAction: _enqueueDownload,
    );
  }
}
