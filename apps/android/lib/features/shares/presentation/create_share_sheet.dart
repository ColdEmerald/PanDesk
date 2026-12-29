import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../../app/theme/app_tokens.dart';
import '../../../src/rust/api.dart' as rust_api;
import '../../../src/rust/dto.dart';

/// 创建分享链接弹窗（支持有效期 4 选 1、随机/自定义 4 位提取码与原位结果展示）。
class CreateShareSheet extends StatefulWidget {
  /// 构造创建分享弹窗。
  const CreateShareSheet({super.key, required this.paths, required this.title});

  /// 待分享网盘路径列表。
  final List<String> paths;

  /// 标题摘要（单文件名或「共 N 项」）。
  final String title;

  /// 以圆角底部弹窗打开创建分享流程。
  static Future<CreatedShareDto?> show(
    BuildContext context, {
    required List<String> paths,
    required String title,
  }) {
    return showModalBottomSheet<CreatedShareDto>(
      context: context,
      isScrollControlled: true,
      useSafeArea: true,
      showDragHandle: true,
      builder: (_) => CreateShareSheet(paths: paths, title: title),
    );
  }

  @override
  State<CreateShareSheet> createState() => _CreateShareSheetState();
}

class _CreateShareSheetState extends State<CreateShareSheet> {
  static const List<(int, String)> _expiryOptions = <(int, String)>[
    (1, '1 天'),
    (7, '7 天'),
    (30, '30 天'),
    (0, '永久有效'),
  ];

  int _expiryDays = 7;
  bool _customCode = false;
  final TextEditingController _codeCtrl = TextEditingController();
  bool _creating = false;
  String? _error;
  CreatedShareDto? _created;

  @override
  void dispose() {
    _codeCtrl.dispose();
    super.dispose();
  }

  Future<void> _submit() async {
    String? extractCode;
    if (_customCode) {
      final raw = _codeCtrl.text.trim();
      final reg = RegExp(r'^[a-zA-Z0-9]{4}$');
      if (!reg.hasMatch(raw)) {
        setState(() => _error = '自定义提取码必须为 4 位英文字母或数字');
        return;
      }
      extractCode = raw;
    }

    setState(() {
      _creating = true;
      _error = null;
    });
    try {
      final res = await rust_api.createShare(
        paths: widget.paths,
        expiryDays: _expiryDays,
        extractCode: extractCode,
      );
      if (!mounted) return;
      HapticFeedback.lightImpact();
      setState(() {
        _created = res;
        _creating = false;
      });
    } catch (err) {
      if (!mounted) return;
      setState(() {
        _creating = false;
        _error = err.toString();
      });
    }
  }

  Future<void> _copyAndClose(CreatedShareDto share) async {
    await Clipboard.setData(ClipboardData(text: share.copyText));
    if (!mounted) return;
    HapticFeedback.selectionClick();
    Navigator.of(context).pop(share);
  }

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final textTheme = Theme.of(context).textTheme;
    final bottomInset = MediaQuery.viewInsetsOf(context).bottom;

    return Padding(
      padding: EdgeInsets.fromLTRB(
        AppSpacing.xl,
        AppSpacing.xs,
        AppSpacing.xl,
        AppSpacing.xl + bottomInset,
      ),
      child: AnimatedSwitcher(
        duration: AppMotion.resolveDuration(context, AppMotion.fast),
        child: _created != null
            ? _buildResultState(_created!, tokens, textTheme)
            : _buildFormState(tokens, textTheme),
      ),
    );
  }

  Widget _buildFormState(AppTokens tokens, TextTheme textTheme) {
    return Column(
      key: const ValueKey<String>('share_form'),
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text('创建分享链接', style: textTheme.headlineSmall),
        const SizedBox(height: AppSpacing.xs),
        Text(
          widget.title,
          maxLines: 1,
          overflow: TextOverflow.ellipsis,
          style: textTheme.bodySmall?.copyWith(color: tokens.textDim),
        ),
        const SizedBox(height: AppSpacing.l),
        Text(
          '有效期',
          style: textTheme.bodySmall?.copyWith(color: tokens.textSecondary),
        ),
        const SizedBox(height: AppSpacing.s),
        Wrap(
          spacing: AppSpacing.s,
          runSpacing: AppSpacing.s,
          children: _expiryOptions
              .map((opt) {
                final selected = _expiryDays == opt.$1;
                return ChoiceChip(
                  label: Text(opt.$2),
                  selected: selected,
                  showCheckmark: false,
                  backgroundColor: tokens.surface,
                  selectedColor: tokens.accentSoftBg,
                  side: BorderSide(
                    color: selected ? tokens.accentBorder : tokens.borderSubtle,
                  ),
                  labelStyle: TextStyle(
                    color: selected ? tokens.accent : tokens.textSecondary,
                    fontWeight: selected ? FontWeight.w600 : FontWeight.w400,
                  ),
                  onSelected: (_) => setState(() => _expiryDays = opt.$1),
                );
              })
              .toList(growable: false),
        ),
        const SizedBox(height: AppSpacing.l),
        Text(
          '提取码',
          style: textTheme.bodySmall?.copyWith(color: tokens.textSecondary),
        ),
        const SizedBox(height: AppSpacing.s),
        SegmentedButton<bool>(
          showSelectedIcon: false,
          segments: const <ButtonSegment<bool>>[
            ButtonSegment<bool>(value: false, label: Text('随机 4 位')),
            ButtonSegment<bool>(value: true, label: Text('自定义 4 位')),
          ],
          selected: <bool>{_customCode},
          onSelectionChanged: (next) {
            setState(() {
              _customCode = next.first;
              _error = null;
            });
          },
        ),
        if (_customCode) ...[
          const SizedBox(height: AppSpacing.m),
          TextField(
            controller: _codeCtrl,
            maxLength: 4,
            autofocus: true,
            style: const TextStyle(fontFamily: 'monospace', letterSpacing: 4),
            decoration: const InputDecoration(
              hintText: '如 a8k2',
              counterText: '',
            ),
          ),
        ],
        if (_error != null) ...[
          const SizedBox(height: AppSpacing.s),
          Text(
            _error!,
            style: textTheme.bodySmall?.copyWith(color: tokens.danger),
          ),
        ],
        const SizedBox(height: AppSpacing.xl),
        FilledButton.icon(
          onPressed: _creating ? null : _submit,
          icon: _creating
              ? const SizedBox(
                  width: 16,
                  height: 16,
                  child: CircularProgressIndicator(strokeWidth: 2),
                )
              : const Icon(Icons.share_rounded),
          label: const Text('生成分享链接'),
        ),
      ],
    );
  }

  Widget _buildResultState(
    CreatedShareDto share,
    AppTokens tokens,
    TextTheme textTheme,
  ) {
    return Column(
      key: const ValueKey<String>('share_result'),
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(
          children: [
            Icon(Icons.check_circle_rounded, color: tokens.success, size: 24),
            const SizedBox(width: AppSpacing.s),
            Text('分享链接已生成', style: textTheme.headlineSmall),
          ],
        ),
        const SizedBox(height: AppSpacing.xs),
        Text(
          '${share.expiryLabel} · 提取码 ${share.extractCode}',
          style: textTheme.bodySmall
              ?.copyWith(color: tokens.textSecondary)
              .tabular,
        ),
        const SizedBox(height: AppSpacing.l),
        Container(
          padding: const EdgeInsets.all(AppSpacing.m),
          decoration: BoxDecoration(
            color: tokens.surface,
            borderRadius: AppRadius.borderM,
            border: Border.all(color: tokens.borderSubtle),
          ),
          child: SelectableText(
            share.copyText,
            style: textTheme.bodySmall?.copyWith(
              color: tokens.textPrimary,
              height: 1.5,
            ),
          ),
        ),
        const SizedBox(height: AppSpacing.xl),
        Row(
          children: [
            Expanded(
              child: OutlinedButton(
                onPressed: () => Navigator.of(context).pop(share),
                child: const Text('完成'),
              ),
            ),
            const SizedBox(width: AppSpacing.m),
            Expanded(
              flex: 2,
              child: FilledButton.icon(
                onPressed: () => _copyAndClose(share),
                icon: const Icon(Icons.copy_rounded),
                label: const Text('复制口令并关闭'),
              ),
            ),
          ],
        ),
      ],
    );
  }
}
