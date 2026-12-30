import 'dart:async';
import 'dart:io';

import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

import '../core/logger.dart';
import '../src/rust/api.dart' as rust_api;
import '../src/rust/dto.dart';
import '../src/rust/frb_generated.dart';

/// PanDesk Android 全局状态与应用用例编排控制器（单向数据流，全部业务委托 `pandesk-core`）。
class AppController extends ChangeNotifier {
  bool _initialized = false;
  bool _initializing = false;
  String? _initError;

  CoreInfoDto? _coreInfo;
  MobileConfigDto? _config;
  AuthSnapshotDto _auth = AuthSnapshotDto(
    accounts: const <AccountSummaryDto>[],
    switchEpoch: BigInt.zero,
  );
  VaultStateDto _vault = const VaultStateDto(
    state: 'unconfigured',
    label: '未设置主密码',
  );
  TransferQueueDto _transfers = TransferQueueDto(
    tasks: const <TransferTaskDto>[],
    activeDownloads: 0,
    activeUploads: 0,
    completedCount: 0,
    downloadSpeedBps: BigInt.zero,
    uploadSpeedBps: BigInt.zero,
  );
  late final ValueNotifier<TransferQueueDto> transferNotifier =
      ValueNotifier<TransferQueueDto>(_transfers);
  final ValueNotifier<int> activeTransferCountNotifier = ValueNotifier<int>(0);
  DailyTasksDto? _lastDailyTasks;

  Timer? _transferTimer;
  bool _transferTabVisible = false;
  final List<int> _downloadSpeedHistory = List<int>.filled(
    28,
    0,
    growable: true,
  );

  bool get initialized => _initialized;
  bool get initializing => _initializing;
  String? get initError => _initError;
  CoreInfoDto? get coreInfo => _coreInfo;
  MobileConfigDto? get config => _config;
  AuthSnapshotDto get auth => _auth;
  List<int> get downloadSpeedHistory =>
      List<int>.unmodifiable(_downloadSpeedHistory);

  AccountSummaryDto? get activeAccount {
    for (final acc in _auth.accounts) {
      if (acc.isActive) return acc;
    }
    return _auth.accounts.isEmpty ? null : _auth.accounts.first;
  }

  bool get hasAccount => activeAccount != null;
  VaultStateDto get vault => _vault;
  TransferQueueDto get transfers => _transfers;
  DailyTasksDto? get lastDailyTasks => _lastDailyTasks;

  int get activeTransferCount =>
      _transfers.activeDownloads + _transfers.activeUploads;

  ThemeMode get themeMode {
    return switch (_config?.theme) {
      'light' => ThemeMode.light,
      'system' => ThemeMode.system,
      _ => ThemeMode.dark,
    };
  }

  BigInt get switchEpoch => _auth.switchEpoch;

  /// 启动初始化 Rust FRB 桥接与本地数据目录。
  Future<void> bootstrap() async {
    if (_initializing || _initialized) return;
    _initializing = true;
    _initError = null;
    notifyListeners();

    try {
      await RustLib.init();
      final supportDir = await getApplicationSupportDirectory();
      final cacheDir = await getTemporaryDirectory();
      Directory? downloadDir;
      try {
        downloadDir = await getExternalStorageDirectory();
      } catch (_) {
        downloadDir = null;
      }
      final resolvedDownload = downloadDir != null
          ? Directory('${downloadDir.path}/PanDeskDownloads')
          : Directory('${supportDir.path}/downloads');

      final boot = await rust_api.initBackend(
        dataDir: supportDir.path,
        cacheDir: cacheDir.path,
        downloadDir: resolvedDownload.path,
      );

      _coreInfo = boot.coreInfo;
      _config = boot.config;
      _auth = boot.auth;
      _vault = boot.vault;
      _initialized = true;
      _initializing = false;
      notifyListeners();

      await refreshTransfers();
      if (hasAccount) {
        unawaited(_postLoginBackgroundTasks());
      }
    } catch (err, stack) {
      AppLogger.error('初始化 PanDesk Rust 核心失败', err, stack);
      _initError = err.toString();
      _initializing = false;
      notifyListeners();
    }
  }

  Future<void> _postLoginBackgroundTasks() async {
    try {
      final fresh = await rust_api.refreshActiveQuota();
      _auth = fresh;
      notifyListeners();
    } catch (err) {
      AppLogger.warn('后台刷新账号配额失败：$err');
    }
    final cfg = _config;
    if (cfg != null && cfg.autoCheckinOnStartup) {
      try {
        _lastDailyTasks = await rust_api.runDailyTasks(
          includeQuestion: cfg.autoDailyQuestion,
        );
        notifyListeners();
      } catch (err) {
        AppLogger.warn('后台自动签到失败：$err');
      }
    }
  }

  /// 标记当前是否停留在传输页，用于按需开启/关闭 800ms 轮询以节电。
  void setTransferTabVisible(bool visible) {
    _transferTabVisible = visible;
    if (visible) {
      unawaited(refreshTransfers());
    }
    _syncTransferPolling();
  }

  void _syncTransferPolling() {
    final shouldPoll =
        _transferTabVisible ||
        _transfers.tasks.any(
          (t) => t.status == 'running' || t.status == 'pending',
        );
    if (shouldPoll && _transferTimer == null) {
      _transferTimer = Timer.periodic(
        const Duration(milliseconds: 800),
        (_) => unawaited(refreshTransfers()),
      );
    } else if (!shouldPoll && _transferTimer != null) {
      _transferTimer?.cancel();
      _transferTimer = null;
    }
  }

  bool _hasQueueChanged(TransferQueueDto prev, TransferQueueDto next) {
    if (prev.activeDownloads != next.activeDownloads ||
        prev.activeUploads != next.activeUploads ||
        prev.completedCount != next.completedCount ||
        prev.downloadSpeedBps != next.downloadSpeedBps ||
        prev.uploadSpeedBps != next.uploadSpeedBps ||
        prev.tasks.length != next.tasks.length) {
      return true;
    }
    for (var i = 0; i < prev.tasks.length; i++) {
      final a = prev.tasks[i];
      final b = next.tasks[i];
      if (a.id != b.id ||
          a.status != b.status ||
          a.transferredBytes != b.transferredBytes ||
          a.speedBps != b.speedBps ||
          a.errorMessage != b.errorMessage) {
        return true;
      }
    }
    return false;
  }

  /// 刷新全量传输队列快照（细粒度通知，空闲轮询零全壳重绘）。
  Future<void> refreshTransfers() async {
    if (!_initialized) return;
    try {
      final prev = _transfers;
      final next = await rust_api.listTransfers();
      final hadNonZeroHistory = _downloadSpeedHistory.any((v) => v != 0);
      final speedNow = next.downloadSpeedBps.toInt();
      if (speedNow != 0 || hadNonZeroHistory) {
        if (_downloadSpeedHistory.length >= 28) {
          _downloadSpeedHistory.removeAt(0);
        }
        _downloadSpeedHistory.add(speedNow);
      }
      _transfers = next;
      _syncTransferPolling();
      final nextActive = next.activeDownloads + next.activeUploads;
      if (activeTransferCountNotifier.value != nextActive) {
        activeTransferCountNotifier.value = nextActive;
      }
      if (_hasQueueChanged(prev, next) || speedNow != 0 || hadNonZeroHistory) {
        transferNotifier.value = next;
      }
    } catch (err) {
      AppLogger.warn('拉取传输队列失败：$err');
    }
  }

  Future<String> loginWithCookie(String rawCookie) async {
    final snap = await rust_api.loginWithCookie(rawCookie: rawCookie);
    _auth = snap;
    notifyListeners();
    unawaited(_postLoginBackgroundTasks());
    return snap.notice ?? '账号登录成功';
  }

  void applyAuthSnapshot(AuthSnapshotDto snapshot) {
    _auth = snapshot;
    notifyListeners();
    if (hasAccount) {
      unawaited(_postLoginBackgroundTasks());
    }
  }

  Future<String> switchAccount(String accountId) async {
    final snap = await rust_api.switchAccount(accountId: accountId);
    _auth = snap;
    notifyListeners();
    return snap.notice ?? '已切换账号';
  }

  Future<String> removeAccount(String accountId) async {
    final snap = await rust_api.removeAccount(accountId: accountId);
    _auth = snap;
    notifyListeners();
    return snap.notice ?? '已退出账号';
  }

  Future<String> refreshActiveQuota() async {
    final snap = await rust_api.refreshActiveQuota();
    _auth = snap;
    notifyListeners();
    return snap.notice ?? '账号配额已刷新';
  }

  Future<DailyTasksDto> runDailyTasks() async {
    final includeQ = _config?.autoDailyQuestion ?? false;
    final res = await rust_api.runDailyTasks(includeQuestion: includeQ);
    _lastDailyTasks = res;
    notifyListeners();
    return res;
  }

  Future<void> updateConfig(MobileConfigDto next) async {
    final saved = await rust_api.updateAppConfig(patch: next);
    _config = saved;
    notifyListeners();
  }

  Future<void> togglePinnedDir(String remotePath) async {
    final cfg = _config;
    if (cfg == null) return;
    final list = List<String>.from(cfg.pinnedDirs);
    if (list.contains(remotePath)) {
      list.remove(remotePath);
    } else {
      list.add(remotePath);
    }
    await updateConfig(
      MobileConfigDto(
        theme: cfg.theme,
        downloadDir: cfg.downloadDir,
        downloadThreads: cfg.downloadThreads,
        maxConcurrentDownloads: cfg.maxConcurrentDownloads,
        downloadSpeedLimitKbps: cfg.downloadSpeedLimitKbps,
        maxConcurrentUploads: cfg.maxConcurrentUploads,
        uploadSpeedLimitKbps: cfg.uploadSpeedLimitKbps,
        enableRapidUpload: cfg.enableRapidUpload,
        autoCheckinOnStartup: cfg.autoCheckinOnStartup,
        autoDailyQuestion: cfg.autoDailyQuestion,
        shareIncludeTitleHeader: cfg.shareIncludeTitleHeader,
        encryptionEnabled: cfg.encryptionEnabled,
        encryptionAlgorithm: cfg.encryptionAlgorithm,
        encryptFilename: cfg.encryptFilename,
        proxyEnabled: cfg.proxyEnabled,
        proxyUrl: cfg.proxyUrl,
        pinnedDirs: list,
      ),
    );
  }

  Future<VaultStateDto> initOrUnlockVault(String passphrase) async {
    final next = await rust_api.initOrUnlockVault(passphrase: passphrase);
    _vault = next;
    notifyListeners();
    return next;
  }

  Future<VaultStateDto> lockVault() async {
    final next = await rust_api.lockVault();
    _vault = next;
    notifyListeners();
    return next;
  }

  Future<String> enqueueDownload(FileEntryDto entry) async {
    final res = await rust_api.enqueueDownload(entry: entry);
    await refreshTransfers();
    return res;
  }

  Future<int> enqueueUploadFiles(
    List<String> localPaths,
    String remoteDir,
  ) async {
    final count = await rust_api.enqueueUploadFiles(
      localPaths: localPaths,
      remoteDir: remoteDir,
    );
    await refreshTransfers();
    return count;
  }

  Future<void> pauseTransfer(String taskId) async {
    await rust_api.pauseTransfer(taskId: taskId);
    await refreshTransfers();
  }

  Future<void> resumeTransfer(String taskId) async {
    await rust_api.resumeTransfer(taskId: taskId);
    await refreshTransfers();
  }

  Future<void> cancelTransfer(String taskId) async {
    await rust_api.cancelTransfer(taskId: taskId);
    await refreshTransfers();
  }

  Future<void> pauseAllTransfers() async {
    await rust_api.pauseAllTransfers();
    await refreshTransfers();
  }

  Future<void> resumeAllTransfers() async {
    await rust_api.resumeAllTransfers();
    await refreshTransfers();
  }

  Future<void> clearCompletedTransfers() async {
    await rust_api.clearCompletedTransfers();
    await refreshTransfers();
  }

  static Uint64List toUint64List(Iterable<BigInt> values) {
    final ints = values.map((v) => v.toInt()).toList(growable: false);
    return Uint64List.fromList(ints);
  }

  @override
  void dispose() {
    _transferTimer?.cancel();
    transferNotifier.dispose();
    activeTransferCountNotifier.dispose();
    super.dispose();
  }
}
