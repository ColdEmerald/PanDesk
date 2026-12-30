import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../core/formatters.dart';
import '../../../core/logger.dart';
import '../../../core/widgets/section_card.dart';
import '../../../core/widgets/telemetry_widgets.dart';
import '../../../src/rust/dto.dart';
import '../../account/presentation/login_sheet.dart';

/// 账号管理、每日签到、端侧加密保险箱与 OpenLogi 风格分组设置页。
class AccountSettingsPage extends StatefulWidget {
  const AccountSettingsPage({super.key, required this.controller});

  final AppController controller;

  @override
  State<AccountSettingsPage> createState() => _AccountSettingsPageState();
}

class _AccountSettingsPageState extends State<AccountSettingsPage> {
  bool _busyCheckin = false;
  bool _busyRefresh = false;
  int _cacheBytes = 0;
  bool _clearingCache = false;

  @override
  void initState() {
    super.initState();
    unawaited(_refreshCacheSize());
  }

  Future<void> _refreshCacheSize() async {
    try {
      final dir = await getTemporaryDirectory();
      var total = 0;
      if (dir.existsSync()) {
        await for (final entity in dir.list(
          recursive: true,
          followLinks: false,
        )) {
          if (entity is File) {
            try {
              total += await entity.length();
            } catch (_) {
              // 忽略无权访问或瞬时消失的临时文件
            }
          }
        }
      }
      if (!mounted) return;
      setState(() => _cacheBytes = total);
    } catch (_) {
      // 统计失败保持 0
    }
  }

  Future<void> _confirmClearCache() async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('清除本地临时缓存'),
        content: Text(
          '当前临时缓存约 ${AppFormatters.formatBigBytes(BigInt.from(_cacheBytes))}。清除后不会影响已登录账号与已下载文件。',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(false),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(ctx).pop(true),
            child: const Text('立即清除'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;

    setState(() => _clearingCache = true);
    try {
      final dir = await getTemporaryDirectory();
      if (dir.existsSync()) {
        await for (final entity in dir.list(followLinks: false)) {
          try {
            await entity.delete(recursive: true);
          } catch (_) {
            // 跳过正在占用的系统临时文件
          }
        }
      }
      await _refreshCacheSize();
      if (!mounted) return;
      HapticFeedback.lightImpact();
      ScaffoldMessenger.of(context)
          .showSnackBar(const SnackBar(content: Text('已清理本地临时缓存')));
    } catch (err) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('清理缓存失败：$err')));
    } finally {
      if (mounted) setState(() => _clearingCache = false);
    }
  }

  void _showLogsSheet() {
    showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      useSafeArea: true,
      showDragHandle: true,
      builder: (ctx) => StatefulBuilder(
        builder: (ctx, setSheetState) {
          final tokens = ctx.tokens;
          final entries = AppLogger.recentEntries;
          final joined = entries.isEmpty ? '暂无运行日志记录' : entries.join('\n');
          return DraggableScrollableSheet(
            initialChildSize: 0.7,
            minChildSize: 0.45,
            maxChildSize: 0.92,
            expand: false,
            builder: (ctx, scrollCtrl) => Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Padding(
                  padding: const EdgeInsets.fromLTRB(
                    AppSpacing.l,
                    0,
                    AppSpacing.s,
                    AppSpacing.s,
                  ),
                  child: Row(
                    children: [
                      Expanded(
                        child: Text(
                          '运行日志（最近 ${entries.length} 条）',
                          style: Theme.of(ctx).textTheme.titleMedium?.tabular,
                        ),
                      ),
                      TextButton(
                        onPressed: entries.isEmpty
                            ? null
                            : () async {
                                await Clipboard.setData(
                                  ClipboardData(text: joined),
                                );
                                if (!ctx.mounted) return;
                                ScaffoldMessenger.of(ctx).showSnackBar(
                                  const SnackBar(content: Text('已复制全部日志')),
                                );
                              },
                        child: const Text('复制'),
                      ),
                      TextButton(
                        onPressed: entries.isEmpty
                            ? null
                            : () {
                                AppLogger.clear();
                                setSheetState(() {});
                              },
                        child: const Text('清空'),
                      ),
                    ],
                  ),
                ),
                Divider(height: 1, color: tokens.borderHairline),
                Expanded(
                  child: SingleChildScrollView(
                    controller: scrollCtrl,
                    padding: const EdgeInsets.all(AppSpacing.l),
                    child: SelectableText(
                      joined,
                      style: Theme.of(ctx).textTheme.labelSmall?.copyWith(
                        fontFamily: 'monospace',
                        color: tokens.textSecondary,
                        height: 1.55,
                      ),
                    ),
                  ),
                ),
              ],
            ),
          );
        },
      ),
    );
  }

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

  Future<void> _confirmLogout(AccountSummaryDto active) async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('退出账号'),
        content: Text('确定退出「${active.displayName}」吗？退出后将清除本机登录凭据，未完成的传输任务将暂停。'),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(false),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(ctx).pop(true),
            child: const Text('确认退出'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;
    final msg = await widget.controller.removeAccount(active.id);
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(msg)));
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

  Widget _sectionLabel(String title, AppTokens tokens, TextTheme textTheme) {
    return Padding(
      padding: const EdgeInsets.fromLTRB(
        AppSpacing.xs,
        AppSpacing.l,
        AppSpacing.xs,
        AppSpacing.s,
      ),
      child: Text(
        title,
        style: textTheme.labelSmall?.copyWith(
          color: tokens.textDim,
          fontWeight: FontWeight.w600,
          letterSpacing: 0.6,
        ),
      ),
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
            padding: const EdgeInsets.fromLTRB(
              AppSpacing.l,
              AppSpacing.s,
              AppSpacing.l,
              AppSpacing.xxl,
            ),
            children: [
              _buildAccountHeroCard(active, daily, tokens, textTheme),
              _sectionLabel('账号与加密', tokens, textTheme),
              SectionCard(
                padding: EdgeInsets.zero,
                child: Column(
                  children: [
                    if (widget.controller.auth.accounts.length > 1) ...[
                      for (final acc in widget.controller.auth.accounts) ...[
                        ListTile(
                          leading: Icon(
                            acc.isActive
                                ? Icons.radio_button_checked_rounded
                                : Icons.radio_button_unchecked_rounded,
                            color: acc.isActive
                                ? tokens.accent
                                : tokens.textDim,
                          ),
                          title: Text(acc.displayName),
                          subtitle: Text('${acc.vipLabel} · UID ${acc.id}'),
                          onTap: acc.isActive
                              ? null
                              : () async {
                                  final messenger = ScaffoldMessenger.of(
                                    context,
                                  );
                                  final msg = await widget.controller
                                      .switchAccount(acc.id);
                                  if (!mounted) return;
                                  messenger.showSnackBar(
                                    SnackBar(content: Text(msg)),
                                  );
                                },
                        ),
                        Divider(
                          height: 1,
                          indent: 56,
                          color: tokens.borderHairline,
                        ),
                      ],
                    ],
                    _buildVaultRows(vault, cfg, tokens, textTheme),
                  ],
                ),
              ),
              if (cfg != null) ...[
                _sectionLabel('传输与外观', tokens, textTheme),
                _buildAppearanceAndSpeedCard(cfg, tokens, textTheme),
                _sectionLabel('自动化与习惯', tokens, textTheme),
                _buildBehaviorCard(cfg, tokens, textTheme),
              ],
              _sectionLabel('存储与诊断', tokens, textTheme),
              SectionCard(
                padding: EdgeInsets.zero,
                child: Column(
                  children: [
                    ListTile(
                      leading: Icon(
                        Icons.cleaning_services_outlined,
                        color: tokens.textSecondary,
                      ),
                      title: const Text('清除本地临时缓存'),
                      trailing: _clearingCache
                          ? const SizedBox(
                              width: 18,
                              height: 18,
                              child: CircularProgressIndicator(strokeWidth: 2),
                            )
                          : Text(
                              AppFormatters.formatBigBytes(
                                BigInt.from(_cacheBytes),
                              ),
                              style: textTheme.labelSmall
                                  ?.copyWith(color: tokens.textDim)
                                  .tabular,
                            ),
                      onTap: _clearingCache ? null : _confirmClearCache,
                    ),
                    Divider(
                      height: 1,
                      indent: 56,
                      color: tokens.borderHairline,
                    ),
                    ListTile(
                      leading: Icon(
                        Icons.article_outlined,
                        color: tokens.textSecondary,
                      ),
                      title: const Text('查看运行日志'),
                      subtitle: const Text('排查异常与复制最近 200 条记录'),
                      trailing: Icon(
                        Icons.chevron_right_rounded,
                        color: tokens.textDim,
                      ),
                      onTap: _showLogsSheet,
                    ),
                  ],
                ),
              ),
              _sectionLabel('关于', tokens, textTheme),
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
                            '共享核心 pandesk-core v${coreInfo?.coreVersion ?? '0.4.0'} · 零中转直连',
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
              if (active != null) ...[
                const SizedBox(height: AppSpacing.xl),
                OutlinedButton.icon(
                  onPressed: () => _confirmLogout(active),
                  style: OutlinedButton.styleFrom(
                    foregroundColor: tokens.danger,
                    side: BorderSide(
                      color: tokens.danger.withValues(alpha: 0.45),
                    ),
                  ),
                  icon: const Icon(Icons.logout_rounded),
                  label: const Text('退出当前账号'),
                ),
              ],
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
              '支持百度官方短信验证码登录、Cookie 导入或扫码登录，多账号自由切换。',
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
                backgroundColor: tokens.accentSoftBg,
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
                            color: tokens.warning.withValues(alpha: 0.16),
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
                    InkWell(
                      borderRadius: AppRadius.borderXs,
                      onTap: () async {
                        await Clipboard.setData(ClipboardData(text: active.id));
                        if (!mounted) return;
                        HapticFeedback.selectionClick();
                        ScaffoldMessenger.of(context).showSnackBar(
                          const SnackBar(content: Text('已复制 UID')),
                        );
                      },
                      child: Text(
                        'UID: ${active.id}（点击复制）',
                        style: textTheme.labelSmall
                            ?.copyWith(
                              color: tokens.textDim,
                              fontFamily: 'monospace',
                            )
                            .tabular,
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
          FilledButton.icon(
            onPressed: _busyCheckin ? null : _runDailyCheckin,
            icon: _busyCheckin
                ? const SizedBox(
                    width: 16,
                    height: 16,
                    child: CircularProgressIndicator(strokeWidth: 2),
                  )
                : Icon(
                    daily?.signedIn == true
                        ? Icons.check_circle_rounded
                        : Icons.event_available_rounded,
                  ),
            label: Text(daily?.signedIn == true ? '今日已签到' : '每日签到'),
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

  Widget _buildVaultRows(
    VaultStateDto vault,
    MobileConfigDto? cfg,
    AppTokens tokens,
    TextTheme textTheme,
  ) {
    final unlocked = vault.state == 'unlocked';
    return Column(
      children: [
        ListTile(
          leading: Icon(
            unlocked ? Icons.lock_open_rounded : Icons.lock_rounded,
            color: unlocked ? tokens.success : tokens.warning,
          ),
          title: const Text('端侧加密保险箱（.pdesk）'),
          subtitle: Text('${vault.label} · 与桌面端完全互通'),
          trailing: OutlinedButton(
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
        ),
        if (cfg != null) ...[
          Divider(height: 1, indent: 56, color: tokens.borderHairline),
          SwitchListTile(
            secondary: Icon(
              Icons.enhanced_encryption_outlined,
              color: tokens.textSecondary,
            ),
            title: const Text('上传文件默认端侧加密'),
            subtitle: const Text('AES-256-GCM 流式分块加密后再上传'),
            value: cfg.encryptionEnabled,
            onChanged: (v) => unawaited(
              _updateConfigWith((c) => _cloneConfig(c, encryptionEnabled: v)),
            ),
          ),
        ],
      ],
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
      padding: EdgeInsets.zero,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: const EdgeInsets.all(AppSpacing.l),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  '外观主题',
                  style: textTheme.bodySmall?.copyWith(
                    color: tokens.textSecondary,
                  ),
                ),
                const SizedBox(height: AppSpacing.s),
                SegmentedButton<String>(
                  showSelectedIcon: false,
                  segments: const <ButtonSegment<String>>[
                    ButtonSegment<String>(value: 'dark', label: Text('深色')),
                    ButtonSegment<String>(value: 'light', label: Text('浅色')),
                    ButtonSegment<String>(value: 'system', label: Text('跟随系统')),
                  ],
                  selected: <String>{cfg.theme},
                  onSelectionChanged: (next) => unawaited(
                    _updateConfigWith(
                      (c) => _cloneConfig(c, theme: next.first),
                    ),
                  ),
                ),
                const SizedBox(height: AppSpacing.l),
                Text(
                  '全局下载限速（热生效）',
                  style: textTheme.bodySmall?.copyWith(
                    color: tokens.textSecondary,
                  ),
                ),
                const SizedBox(height: AppSpacing.s),
                Wrap(
                  spacing: AppSpacing.s,
                  runSpacing: AppSpacing.s,
                  children: dlPresets
                      .map(
                        (preset) => ChoiceChip(
                          label: Text(preset.$2),
                          selected:
                              cfg.downloadSpeedLimitKbps.toInt() == preset.$1,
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
          ),
          Divider(height: 1, indent: 56, color: tokens.borderHairline),
          ListTile(
            leading: Icon(
              Icons.folder_copy_outlined,
              color: tokens.textSecondary,
            ),
            title: const Text('本地下载保存目录'),
            subtitle: Text(
              cfg.downloadDir,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: textTheme.labelSmall?.copyWith(
                fontFamily: 'monospace',
                color: tokens.textDim,
              ),
            ),
            trailing: Icon(Icons.copy_rounded, size: 18, color: tokens.textDim),
            onTap: () async {
              await Clipboard.setData(ClipboardData(text: cfg.downloadDir));
              if (!mounted) return;
              HapticFeedback.selectionClick();
              ScaffoldMessenger.of(context)
                  .showSnackBar(const SnackBar(content: Text('已复制下载保存目录路径')));
            },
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
      padding: EdgeInsets.zero,
      child: Column(
        children: [
          SwitchListTile(
            secondary: Icon(
              Icons.event_repeat_rounded,
              color: tokens.textSecondary,
            ),
            title: const Text('启动时自动每日签到'),
            value: cfg.autoCheckinOnStartup,
            onChanged: (v) => unawaited(
              _updateConfigWith(
                (c) => _cloneConfig(c, autoCheckinOnStartup: v),
              ),
            ),
          ),
          Divider(height: 1, indent: 56, color: tokens.borderHairline),
          SwitchListTile(
            secondary: Icon(Icons.quiz_outlined, color: tokens.textSecondary),
            title: const Text('签到时同步完成每日答题'),
            value: cfg.autoDailyQuestion,
            onChanged: (v) => unawaited(
              _updateConfigWith((c) => _cloneConfig(c, autoDailyQuestion: v)),
            ),
          ),
          Divider(height: 1, indent: 56, color: tokens.borderHairline),
          SwitchListTile(
            secondary: Icon(Icons.title_rounded, color: tokens.textSecondary),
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
