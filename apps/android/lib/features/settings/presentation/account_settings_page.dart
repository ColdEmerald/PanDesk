import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../core/formatters.dart';
import '../../../core/widgets/section_card.dart';
import '../../../core/widgets/telemetry_widgets.dart';
import '../../../src/rust/dto.dart';
import '../../account/presentation/login_sheet.dart';

/// 账号管理、每日签到、端侧加密保险箱与系统设置整合页。
class AccountSettingsPage extends StatefulWidget {
  const AccountSettingsPage({super.key, required this.controller});

  final AppController controller;

  @override
  State<AccountSettingsPage> createState() => _AccountSettingsPageState();
}

class _AccountSettingsPageState extends State<AccountSettingsPage> {
  bool _busyCheckin = false;
  bool _busyRefresh = false;

  Future<void> _openLogin() async {
    final notice = await LoginBottomSheet.show(context, widget.controller);
    if (!mounted || notice == null) return;
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(notice)));
  }

  Future<void> _runDailyCheckin() async {
    setState(() => _busyCheckin = true);
    try {
      final res = await widget.controller.runDailyTasks();
      if (!mounted) return;
      HapticFeedback.lightImpact();
      final suffix = res.questionMessage != null
          ? '；${res.questionMessage}'
          : '';
      ScaffoldMessenger.of(
        context,
      ).showSnackBar(SnackBar(content: Text('${res.checkinMessage}$suffix')));
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('每日签到失败：$err')));
    } finally {
      if (mounted) setState(() => _busyCheckin = false);
    }
  }

  Future<void> _refreshQuota() async {
    setState(() => _busyRefresh = true);
    try {
      final msg = await widget.controller.refreshActiveQuota();
      if (!mounted) return;
      ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(msg)));
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('刷新失败：$err')));
    } finally {
      if (mounted) setState(() => _busyRefresh = false);
    }
  }

  Future<void> _promptVaultPassphrase() async {
    final passCtrl = TextEditingController();
    final isSetup = widget.controller.vault.state == 'unconfigured';
    final pass = await showDialog<String>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: Text(isSetup ? '设置端侧加密主密码' : '解锁端侧加密保险箱'),
        content: TextField(
          controller: passCtrl,
          obscureText: true,
          autofocus: true,
          decoration: InputDecoration(
            hintText: isSetup ? '请输入至少 8 位主密码（与桌面端互通）' : '输入主密码以解锁 .pdesk 加解密',
          ),
          onSubmitted: (val) => Navigator.of(ctx).pop(val),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(ctx).pop(passCtrl.text),
            child: Text(isSetup ? '设置并解锁' : '解锁'),
          ),
        ],
      ),
    );
    passCtrl.dispose();
    if (pass == null || pass.isEmpty || !mounted) return;

    try {
      final st = await widget.controller.initOrUnlockVault(pass);
      if (!mounted) return;
      HapticFeedback.lightImpact();
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('加密保险箱状态：${st.label}')));
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('操作失败：$err')));
    }
  }

  Future<void> _updateConfigWith(
    MobileConfigDto Function(MobileConfigDto cur) builder,
  ) async {
    final cur = widget.controller.config;
    if (cur == null) return;
    try {
      await widget.controller.updateConfig(builder(cur));
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('保存配置失败：$err')));
    }
  }

  MobileConfigDto _cloneConfig(
    MobileConfigDto c, {
    String? theme,
    BigInt? downloadSpeedLimitKbps,
    BigInt? uploadSpeedLimitKbps,
    bool? autoCheckinOnStartup,
    bool? autoDailyQuestion,
    bool? shareIncludeTitleHeader,
    bool? encryptionEnabled,
    bool? encryptFilename,
  }) {
    return MobileConfigDto(
      theme: theme ?? c.theme,
      downloadDir: c.downloadDir,
      downloadThreads: c.downloadThreads,
      maxConcurrentDownloads: c.maxConcurrentDownloads,
      downloadSpeedLimitKbps:
          downloadSpeedLimitKbps ?? c.downloadSpeedLimitKbps,
      maxConcurrentUploads: c.maxConcurrentUploads,
      uploadSpeedLimitKbps: uploadSpeedLimitKbps ?? c.uploadSpeedLimitKbps,
      enableRapidUpload: c.enableRapidUpload,
      autoCheckinOnStartup: autoCheckinOnStartup ?? c.autoCheckinOnStartup,
      autoDailyQuestion: autoDailyQuestion ?? c.autoDailyQuestion,
      shareIncludeTitleHeader:
          shareIncludeTitleHeader ?? c.shareIncludeTitleHeader,
      encryptionEnabled: encryptionEnabled ?? c.encryptionEnabled,
      encryptionAlgorithm: c.encryptionAlgorithm,
      encryptFilename: encryptFilename ?? c.encryptFilename,
      proxyEnabled: c.proxyEnabled,
      proxyUrl: c.proxyUrl,
      pinnedDirs: c.pinnedDirs,
    );
  }

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final textTheme = Theme.of(context).textTheme;

    return ListenableBuilder(
      listenable: widget.controller,
      builder: (_, _) {
        final active = widget.controller.activeAccount;
        final cfg = widget.controller.config;
        final vault = widget.controller.vault;
        final coreInfo = widget.controller.coreInfo;
        final daily = widget.controller.lastDailyTasks;

        return Scaffold(
          appBar: AppBar(
            title: const Text('我的与设置'),
            actions: [
              IconButton(
                tooltip: '添加新账号',
                onPressed: _openLogin,
                icon: const Icon(Icons.person_add_alt_1_rounded),
              ),
            ],
          ),
          body: ListView(
            padding: const EdgeInsets.all(AppSpacing.l),
            children: [
              _buildAccountHeroCard(active, daily, tokens, textTheme),
              if (widget.controller.auth.accounts.length > 1) ...[
                const SizedBox(height: AppSpacing.l),
                _buildAccountSwitcher(tokens, textTheme),
              ],
              const SizedBox(height: AppSpacing.l),
              _buildVaultCard(vault, cfg, tokens, textTheme),
              if (cfg != null) ...[
                const SizedBox(height: AppSpacing.l),
                _buildAppearanceAndSpeedCard(cfg, tokens, textTheme),
                const SizedBox(height: AppSpacing.l),
                _buildBehaviorCard(cfg, tokens, textTheme),
              ],
              const SizedBox(height: AppSpacing.l),
              SectionCard(
                child: Row(
                  children: [
                    Image.asset(
                      'assets/icons/app_logo.png',
                      width: 40,
                      height: 40,
                    ),
                    const SizedBox(width: AppSpacing.m),
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(
                            'PanDesk for Android',
                            style: textTheme.titleMedium,
                          ),
                          const SizedBox(height: AppSpacing.xs),
                          Text(
                            '共享核心 pandesk-core v${coreInfo?.coreVersion ?? '0.3.0'} · 零中转直连',
                            style: textTheme.labelSmall?.copyWith(
                              color: tokens.textDim,
                            ),
                          ),
                        ],
                      ),
                    ),
                  ],
                ),
              ),
              const SizedBox(height: AppSpacing.xxl),
            ],
          ),
        );
      },
    );
  }

  Widget _buildAccountHeroCard(
    AccountSummaryDto? active,
    DailyTasksDto? daily,
    AppTokens tokens,
    TextTheme textTheme,
  ) {
    if (active == null) {
      return SectionCard(
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text('未登录账号', style: textTheme.titleLarge),
            const SizedBox(height: AppSpacing.xs),
            Text(
              '支持百度网盘 App 扫码登录或直接导入 BDUSS / Cookie，多账号自由切换。',
              style: textTheme.bodySmall?.copyWith(color: tokens.textDim),
            ),
            const SizedBox(height: AppSpacing.l),
            FilledButton.icon(
              onPressed: _openLogin,
              icon: const Icon(Icons.login_rounded),
              label: const Text('登录百度网盘账号'),
            ),
          ],
        ),
      );
    }

    final total = active.totalBytes.toDouble();
    final used = active.usedBytes.toDouble();
    final ratio = total > 0 ? (used / total).clamp(0.0, 1.0) : 0.0;
    final initial = active.displayName.isEmpty
        ? 'P'
        : active.displayName.characters.first.toUpperCase();

    return SectionCard(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              CircleAvatar(
                radius: 24,
                backgroundColor: tokens.accent.withValues(alpha: 0.18),
                foregroundColor: tokens.accent,
                child: Text(
                  initial,
                  style: textTheme.titleLarge?.copyWith(color: tokens.accent),
                ),
              ),
              const SizedBox(width: AppSpacing.m),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Row(
                      children: [
                        Flexible(
                          child: Text(
                            active.displayName,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: textTheme.titleMedium,
                          ),
                        ),
                        const SizedBox(width: AppSpacing.s),
                        Container(
                          padding: const EdgeInsets.symmetric(
                            horizontal: AppSpacing.s,
                            vertical: 2,
                          ),
                          decoration: BoxDecoration(
                            color: tokens.warning.withValues(alpha: 0.18),
                            borderRadius: AppRadius.borderPill,
                          ),
                          child: Text(
                            active.vipLabel,
                            style: textTheme.labelSmall?.copyWith(
                              color: tokens.warning,
                              fontWeight: FontWeight.w600,
                            ),
                          ),
                        ),
                      ],
                    ),
                    const SizedBox(height: AppSpacing.xs),
                    Text(
                      'UID: ${active.id}',
                      style: textTheme.labelSmall?.copyWith(
                        color: tokens.textDim,
                        fontFamily: 'monospace',
                      ),
                    ),
                  ],
                ),
              ),
              IconButton(
                tooltip: '刷新配额',
                onPressed: _busyRefresh ? null : _refreshQuota,
                icon: _busyRefresh
                    ? const SizedBox(
                        width: 18,
                        height: 18,
                        child: CircularProgressIndicator(strokeWidth: 2),
                      )
                    : const Icon(Icons.refresh_rounded),
              ),
            ],
          ),
          const SizedBox(height: AppSpacing.l),
          SegmentedQuotaBar(ratio: ratio, height: 7),
          const SizedBox(height: AppSpacing.s),
          Row(
            mainAxisAlignment: MainAxisAlignment.spaceBetween,
            children: [
              Text(
                '${AppFormatters.formatBigBytes(active.usedBytes)} / ${AppFormatters.formatBigBytes(active.totalBytes)}',
                style: textTheme.labelSmall
                    ?.copyWith(color: tokens.textSecondary)
                    .tabular,
              ),
              Text(
                '${(ratio * 100).toStringAsFixed(1)}%',
                style: textTheme.labelSmall
                    ?.copyWith(color: tokens.textDim)
                    .tabular,
              ),
            ],
          ),
          const SizedBox(height: AppSpacing.l),
          Row(
            children: [
              Expanded(
                child: FilledButton.icon(
                  onPressed: _busyCheckin ? null : _runDailyCheckin,
                  icon: _busyCheckin
                      ? const SizedBox(
                          width: 16,
                          height: 16,
                          child: CircularProgressIndicator(strokeWidth: 2),
                        )
                      : const Icon(Icons.event_available_rounded),
                  label: Text(daily?.signedIn == true ? '今日已签到' : '每日签到'),
                ),
              ),
              const SizedBox(width: AppSpacing.m),
              OutlinedButton(
                onPressed: () async {
                  final msg = await widget.controller.removeAccount(active.id);
                  if (!mounted) return;
                  ScaffoldMessenger.of(context)
                      .showSnackBar(SnackBar(content: Text(msg)));
                },
                child: const Text('退出账号'),
              ),
            ],
          ),
          if (daily != null) ...[
            const SizedBox(height: AppSpacing.s),
            Text(
              '${daily.checkinMessage}${daily.growthValue != null ? ' · 成长值 ${daily.growthValue}' : ''}',
              style: textTheme.labelSmall?.copyWith(color: tokens.success),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildAccountSwitcher(AppTokens tokens, TextTheme textTheme) {
    return SectionCard(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text('切换已登录账号', style: textTheme.titleMedium),
          const SizedBox(height: AppSpacing.s),
          for (final acc in widget.controller.auth.accounts)
            ListTile(
              contentPadding: EdgeInsets.zero,
              leading: Icon(
                acc.isActive
                    ? Icons.radio_button_checked_rounded
                    : Icons.radio_button_unchecked_rounded,
                color: acc.isActive ? tokens.accent : tokens.textDim,
              ),
              title: Text(acc.displayName),
              subtitle: Text('${acc.vipLabel} · UID ${acc.id}'),
              onTap: acc.isActive
                  ? null
                  : () async {
                      final msg = await widget.controller.switchAccount(acc.id);
                      if (!mounted) return;
                      ScaffoldMessenger.of(context)
                          .showSnackBar(SnackBar(content: Text(msg)));
                    },
            ),
        ],
      ),
    );
  }

  Widget _buildVaultCard(
    VaultStateDto vault,
    MobileConfigDto? cfg,
    AppTokens tokens,
    TextTheme textTheme,
  ) {
    final unlocked = vault.state == 'unlocked';
    return SectionCard(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Icon(
                unlocked ? Icons.lock_open_rounded : Icons.lock_rounded,
                color: unlocked ? tokens.success : tokens.warning,
              ),
              const SizedBox(width: AppSpacing.s),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text('端侧加密保险箱（.pdesk）', style: textTheme.titleMedium),
                    Text(
                      '当前状态：${vault.label} · 与 Windows 桌面端完全互通',
                      style: textTheme.labelSmall?.copyWith(
                        color: tokens.textDim,
                      ),
                    ),
                  ],
                ),
              ),
              OutlinedButton(
                onPressed: unlocked
                    ? () async {
                        final st = await widget.controller.lockVault();
                        if (!mounted) return;
                        ScaffoldMessenger.of(context).showSnackBar(
                          SnackBar(content: Text('已锁定保险箱（${st.label}）')),
                        );
                      }
                    : _promptVaultPassphrase,
                child: Text(unlocked ? '锁定' : '解锁'),
              ),
            ],
          ),
          if (cfg != null) ...[
            const SizedBox(height: AppSpacing.s),
            SwitchListTile(
              contentPadding: EdgeInsets.zero,
              title: const Text('上传文件时默认端侧加密'),
              subtitle: const Text('使用 AES-256-GCM 流式分块加密后再上传'),
              value: cfg.encryptionEnabled,
              onChanged: (v) => unawaited(
                _updateConfigWith((c) => _cloneConfig(c, encryptionEnabled: v)),
              ),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildAppearanceAndSpeedCard(
    MobileConfigDto cfg,
    AppTokens tokens,
    TextTheme textTheme,
  ) {
    const dlPresets = <(int, String)>[
      (0, '全速'),
      (2048, '2 MB/s'),
      (5120, '5 MB/s'),
      (10240, '10 MB/s'),
      (20480, '20 MB/s'),
    ];
    return SectionCard(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text('外观与传输限速', style: textTheme.titleMedium),
          const SizedBox(height: AppSpacing.m),
          SegmentedButton<String>(
            segments: const <ButtonSegment<String>>[
              ButtonSegment<String>(value: 'dark', label: Text('深色')),
              ButtonSegment<String>(value: 'light', label: Text('浅色')),
              ButtonSegment<String>(value: 'system', label: Text('跟随系统')),
            ],
            selected: <String>{cfg.theme},
            onSelectionChanged: (next) => unawaited(
              _updateConfigWith((c) => _cloneConfig(c, theme: next.first)),
            ),
          ),
          const SizedBox(height: AppSpacing.l),
          Text(
            '全局下载限速（热生效）',
            style: textTheme.bodySmall?.copyWith(color: tokens.textSecondary),
          ),
          const SizedBox(height: AppSpacing.s),
          Wrap(
            spacing: AppSpacing.s,
            runSpacing: AppSpacing.s,
            children: dlPresets
                .map(
                  (preset) => ChoiceChip(
                    label: Text(preset.$2),
                    selected: cfg.downloadSpeedLimitKbps.toInt() == preset.$1,
                    showCheckmark: false,
                    onSelected: (_) => unawaited(
                      _updateConfigWith(
                        (c) => _cloneConfig(
                          c,
                          downloadSpeedLimitKbps: BigInt.from(preset.$1),
                        ),
                      ),
                    ),
                  ),
                )
                .toList(growable: false),
          ),
        ],
      ),
    );
  }

  Widget _buildBehaviorCard(
    MobileConfigDto cfg,
    AppTokens tokens,
    TextTheme textTheme,
  ) {
    return SectionCard(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text('自动化与分享习惯', style: textTheme.titleMedium),
          SwitchListTile(
            contentPadding: EdgeInsets.zero,
            title: const Text('启动时自动每日签到'),
            value: cfg.autoCheckinOnStartup,
            onChanged: (v) => unawaited(
              _updateConfigWith(
                (c) => _cloneConfig(c, autoCheckinOnStartup: v),
              ),
            ),
          ),
          SwitchListTile(
            contentPadding: EdgeInsets.zero,
            title: const Text('签到时同步完成每日答题'),
            value: cfg.autoDailyQuestion,
            onChanged: (v) => unawaited(
              _updateConfigWith((c) => _cloneConfig(c, autoDailyQuestion: v)),
            ),
          ),
          SwitchListTile(
            contentPadding: EdgeInsets.zero,
            title: const Text('分享口令首行附带文件名标题'),
            subtitle: const Text('通过百度网盘分享的文件：文件名'),
            value: cfg.shareIncludeTitleHeader,
            onChanged: (v) => unawaited(
              _updateConfigWith(
                (c) => _cloneConfig(c, shareIncludeTitleHeader: v),
              ),
            ),
          ),
        ],
      ),
    );
  }
}
