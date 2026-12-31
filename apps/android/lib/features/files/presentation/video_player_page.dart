import 'dart:async';
import 'dart:io';
import 'dart:math' as math;
import 'dart:ui';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:media_kit/media_kit.dart';
import 'package:media_kit_video/media_kit_video.dart'
    show SubtitleViewConfiguration, Video, VideoController;

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../src/rust/api.dart' as rust_api;
import '../../../src/rust/dto.dart';
import 'video_player/auto_next_banner.dart';
import 'video_player/cinema_progress_bar.dart';
import 'video_player/episode_panel_content.dart';
import 'video_player/episode_sorter.dart';
import 'video_player/pandesk_player_pool.dart';
import 'video_player/player_center_controls.dart';
import 'video_player/player_hud_overlays.dart';
import 'video_player/player_icons.dart';

/// PanDesk Android 影院级内置视频播放器：
/// - `media_kit` (`libmpv`) 全格式硬解引擎 + 全局单例热池 `PanDeskPlayerPool` 零冷启动复用；
/// - 0 顿挫转场：路由动画完成后再挂载解码器，期间以缩略图封面铺底，首帧就绪 220ms 融合淡出；
/// - 定制 `LocalStreamProxy` 首尾 2MiB 预取 + 16MiB 后向缓存，支持多音轨/内嵌字幕/硬软解切换。
class VideoPlayerPage extends StatefulWidget {
  const VideoPlayerPage({
    super.key,
    required this.playlist,
    required this.initialIndex,
    required this.controller,
    this.initialPosterPath,
    this.preflightStreamFuture,
  });

  final List<FileEntryDto> playlist;
  final int initialIndex;
  final AppController controller;

  /// 来自文件网格缓存的封面缩略图本地路径（首帧就绪前防黑屏闪断）。
  final String? initialPosterPath;

  /// 点击视频卡片时前置发起的直链注册与首尾块预取 Future（零阻塞重叠转场动画）。
  final Future<MediaStreamDto>? preflightStreamFuture;

  @override
  State<VideoPlayerPage> createState() => _VideoPlayerPageState();
}

enum _DragMode { none, seek, brightness, volume }

enum _PlayerPanel { none, episodes, speed, tracks }

@immutable
class _PlaybackProgress {
  const _PlaybackProgress({
    this.position = Duration.zero,
    this.buffered = Duration.zero,
    this.duration = Duration.zero,
  });

  final Duration position;
  final Duration buffered;
  final Duration duration;

  _PlaybackProgress copyWith({
    Duration? position,
    Duration? buffered,
    Duration? duration,
  }) {
    return _PlaybackProgress(
      position: position ?? this.position,
      buffered: buffered ?? this.buffered,
      duration: duration ?? this.duration,
    );
  }
}

enum _VideoFitMode {
  contain('适应', BoxFit.contain),
  cover('填充', BoxFit.cover),
  fill('拉伸', BoxFit.fill);

  const _VideoFitMode(this.label, this.boxFit);
  final String label;
  final BoxFit boxFit;
}

class _VideoPlayerPageState extends State<VideoPlayerPage>
    with WidgetsBindingObserver {
  static const MethodChannel _deviceChannel = MethodChannel(
    'com.pandesk.app/player_device',
  );
  static const List<double> _speeds = <double>[
    0.5,
    0.75,
    1.0,
    1.25,
    1.5,
    2.0,
    2.5,
    3.0,
  ];
  static const double _portraitVerticalArThreshold = 0.85;

  late final List<FileEntryDto> _baseEpisodes;
  late final Map<String, int> _displayIndexByPath;
  List<FileEntryDto> _visibleEpisodes = const <FileEntryDto>[];
  late String _currentPath;
  final Set<String> _watchedPaths = <String>{};

  bool _isReversed = false;
  EpisodeViewMode _viewMode = EpisodeViewMode.list;
  EpisodePlayMode _playMode = EpisodePlayMode.sequential;
  _VideoFitMode _fitMode = _VideoFitMode.contain;
  String _searchQuery = '';
  bool _showSearchBar = false;
  _PlayerPanel _activePanel = _PlayerPanel.none;

  Player? _player;
  VideoController? _videoController;
  final List<StreamSubscription<dynamic>> _subs =
      <StreamSubscription<dynamic>>[];
  final ValueNotifier<_PlaybackProgress> _progress =
      ValueNotifier<_PlaybackProgress>(const _PlaybackProgress());

  String? _streamToken;
  String? _streamUrl;
  String? _mimeType;
  bool _preflightConsumed = false;
  int _openSeq = 0;

  bool _loading = true;
  bool _firstFrameReady = false;
  bool _isBuffering = true;
  bool _isPlaying = false;
  String? _error;
  bool _retriedOnce = false;
  bool _completionHandled = false;

  int _videoWidth = 0;
  int _videoHeight = 0;
  double _lastAspectRatio = 16 / 9;
  Tracks _tracks = const Tracks();
  Track _activeTrack = const Track();

  bool _showControls = true;
  bool _isLocked = false;
  bool _isFullscreen = false;
  double _playbackSpeed = 1.0;
  bool _speedBoosting = false;
  bool _preferHwdec = PanDeskPlayerPool.instance.preferHwdec;

  // 懒加载设备亮度/音量（仅首次垂直滑动时读取，零打开阻塞）
  _DragMode _dragMode = _DragMode.none;
  double _dragStartCoord = 0;
  double _dragStartValue = 0;
  Duration _dragPreviewPos = Duration.zero;
  double _brightness = 0.5;
  double _volume = 0.5;
  bool _deviceValuesLoaded = false;

  // 横屏顶部轻量时间与电量显示（30s 节流）
  int _batteryLevel = -1;
  bool _batteryCharging = false;
  String _clockLabel = '';
  Timer? _statusPollTimer;

  // 双击分区坐标与弧形涟漪反馈
  double _lastDoubleTapDx = 0;
  bool? _doubleTapRippleForward;
  String _doubleTapRippleText = '';
  Timer? _rippleTimer;

  // 顶部磨砂胶囊 HUD
  String? _hudText;
  IconData? _hudIcon;
  Color? _hudIconColor;
  double? _hudProgress;
  Timer? _hideTimer;
  Timer? _hudTimer;

  // ±15s 乐观进度与 260ms 连点防抖状态
  Duration? _optimisticPosition;
  Duration? _skipBasePos;
  int _accumulatedSkipSec = 0;
  Timer? _skipCommitTimer;

  Timer? _autoNextTimer;
  int _autoNextCountdown = 0;
  FileEntryDto? _pendingNextEpisode;

  // 横竖屏严格隔离滚动控制器，避免共享挂载冲突
  final ScrollController _portraitListCtrl = ScrollController();
  final ScrollController _drawerListCtrl = ScrollController();
  final TextEditingController _searchCtrl = TextEditingController();
  final FocusNode _searchFocusNode = FocusNode();

  FileEntryDto get _currentEntry {
    for (final item in _baseEpisodes) {
      if (item.path == _currentPath) return item;
    }
    return _baseEpisodes.first;
  }

  List<FileEntryDto> get _orderedBase => _isReversed
      ? _baseEpisodes.reversed.toList(growable: false)
      : _baseEpisodes;

  bool get _hasMultipleEpisodes => _baseEpisodes.length > 1;

  bool get _isLandscapeLayout =>
      _isFullscreen ||
      MediaQuery.orientationOf(context) == Orientation.landscape;

  bool get _isVerticalVideo => _lastAspectRatio < _portraitVerticalArThreshold;

  String? get _qualityBadgeLabel {
    final h = math.min(_videoWidth, _videoHeight);
    final w = math.max(_videoWidth, _videoHeight);
    if (w >= 3800 || h >= 2100) return '4K';
    if (w >= 2500 || h >= 1400) return '2K';
    if (w >= 1900 || h >= 1000) return '1080P';
    if (w >= 1200 || h >= 700) return '720P';
    if (h >= 400) return '480P';
    return null;
  }

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    final safeInitIdx = widget.initialIndex.clamp(
      0,
      widget.playlist.length - 1,
    );
    _currentPath = widget.playlist[safeInitIdx].path;
    _baseEpisodes = sortEpisodesNaturally(widget.playlist);
    _displayIndexByPath = <String, int>{
      for (var i = 0; i < _baseEpisodes.length; i++)
        _baseEpisodes[i].path: i + 1,
    };
    _recomputeVisibleEpisodes();
    _updateClockLabel();
    // 严格错峰：不在 initState 初始化播放器、不读写亮度/音量、不切系统栏，保证转场动画稳定 120fps
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      _scrollToCurrentEpisode(animate: false);
      _runAfterRouteTransition(_attachAndPlayInitial);
    });
  }

  void _runAfterRouteTransition(VoidCallback task) {
    final anim = ModalRoute.of(context)?.animation;
    if (anim == null || anim.status == AnimationStatus.completed) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) task();
      });
      return;
    }
    late final AnimationStatusListener listener;
    listener = (status) {
      if (status == AnimationStatus.completed) {
        anim.removeStatusListener(listener);
        if (mounted) task();
      }
    };
    anim.addStatusListener(listener);
  }

  Future<void> _attachAndPlayInitial() async {
    try {
      final acquired = await PanDeskPlayerPool.instance.acquire();
      if (!mounted) return;
      _player = acquired.player;
      _videoController = acquired.controller;
      _preferHwdec = PanDeskPlayerPool.instance.preferHwdec;
      _bindPlayerStreams(acquired.player);
      unawaited(
        acquired.controller.waitUntilFirstFrameRendered
            .then((_) {
              if (mounted && !_firstFrameReady) {
                setState(() => _firstFrameReady = true);
              }
            })
            .catchError((_) {}),
      );
      setState(() {});
      await _openByPath(_currentPath, usePreflight: true);
    } catch (err) {
      if (!mounted) return;
      setState(() {
        _loading = false;
        _isBuffering = false;
        _error = '播放器内核初始化失败：$err';
      });
    }
  }

  void _bindPlayerStreams(Player player) {
    for (final s in _subs) {
      unawaited(s.cancel());
    }
    _subs.clear();

    _subs.add(
      player.stream.position.listen((pos) {
        if (!mounted) return;
        _progress.value = _progress.value.copyWith(position: pos);
        if (!_firstFrameReady && pos > Duration.zero && _videoWidth > 0) {
          setState(() => _firstFrameReady = true);
        }
      }),
    );
    _subs.add(
      player.stream.buffer.listen((buf) {
        if (!mounted) return;
        _progress.value = _progress.value.copyWith(buffered: buf);
      }),
    );
    _subs.add(
      player.stream.duration.listen((dur) {
        if (!mounted) return;
        _progress.value = _progress.value.copyWith(duration: dur);
      }),
    );
    _subs.add(
      player.stream.playing.listen((playing) {
        if (!mounted || playing == _isPlaying) return;
        setState(() {
          _isPlaying = playing;
          if (playing) {
            _completionHandled = false;
          }
        });
        if (playing) _scheduleHide();
      }),
    );
    _subs.add(
      player.stream.buffering.listen((buffering) {
        if (!mounted || buffering == _isBuffering) return;
        setState(() => _isBuffering = buffering);
      }),
    );
    _subs.add(
      player.stream.width.listen((w) {
        if (!mounted || w == null || w <= 0) return;
        _videoWidth = w;
        _recomputeAspectRatio();
      }),
    );
    _subs.add(
      player.stream.height.listen((h) {
        if (!mounted || h == null || h <= 0) return;
        _videoHeight = h;
        _recomputeAspectRatio();
      }),
    );
    _subs.add(
      player.stream.tracks.listen((tracks) {
        if (!mounted) return;
        setState(() => _tracks = tracks);
      }),
    );
    _subs.add(
      player.stream.track.listen((track) {
        if (!mounted) return;
        setState(() => _activeTrack = track);
      }),
    );
    _subs.add(
      player.stream.completed.listen((completed) {
        if (!mounted || !completed || _completionHandled) return;
        if (_dragMode != _DragMode.none) return;
        _completionHandled = true;
        _watchedPaths.add(_currentPath);
        _handleEpisodeCompleted();
        setState(() {});
      }),
    );
    _subs.add(
      player.stream.error.listen((errMsg) {
        if (!mounted || errMsg.trim().isEmpty) return;
        // 仅记录致命错误或无画面且非瞬时缓冲告警
        final lower = errMsg.toLowerCase();
        final isFatal =
            lower.contains('failed to open') ||
            lower.contains('unsupported') ||
            lower.contains('error loading') ||
            lower.contains('http error 4') ||
            lower.contains('http error 5');
        if (isFatal) {
          setState(() {
            _loading = false;
            _isBuffering = false;
            _error = '播放异常：$errMsg';
          });
        }
      }),
    );
  }

  void _recomputeAspectRatio() {
    if (_videoWidth <= 0 || _videoHeight <= 0) return;
    final nextAr = _videoWidth / _videoHeight;
    if (nextAr.isFinite &&
        nextAr > 0 &&
        (nextAr - _lastAspectRatio).abs() > 0.02) {
      setState(() => _lastAspectRatio = nextAr);
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.inactive ||
        state == AppLifecycleState.paused) {
      unawaited(_player?.pause());
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _hideTimer?.cancel();
    _hudTimer?.cancel();
    _skipCommitTimer?.cancel();
    _autoNextTimer?.cancel();
    _statusPollTimer?.cancel();
    _rippleTimer?.cancel();
    for (final s in _subs) {
      unawaited(s.cancel());
    }
    _subs.clear();
    _progress.dispose();
    _portraitListCtrl.dispose();
    _drawerListCtrl.dispose();
    _searchCtrl.dispose();
    _searchFocusNode.dispose();

    // 若 preflight Future 尚未被消费即关闭页面，异步回收孤儿流令牌防泄露
    final preflight = widget.preflightStreamFuture;
    if (!_preflightConsumed && preflight != null) {
      unawaited(
        preflight
            .then((s) => rust_api.revokeMediaStream(token: s.token))
            .catchError((_) {}),
      );
    }

    final tok = _streamToken;
    _streamToken = null;
    if (tok != null) {
      unawaited(rust_api.revokeMediaStream(token: tok).catchError((_) {}));
    }

    // 仅 stop 释放流，保留全局热池壳体供下次毫秒复用
    unawaited(PanDeskPlayerPool.instance.releaseToIdle());

    unawaited(
      _deviceChannel
          .invokeMethod<void>('setBrightness', <String, dynamic>{'value': -1.0})
          .catchError((_) {}),
    );
    unawaited(SystemChrome.setPreferredOrientations(DeviceOrientation.values));
    unawaited(SystemChrome.setEnabledSystemUIMode(SystemUiMode.edgeToEdge));
    super.dispose();
  }

  void _recomputeVisibleEpisodes() {
    final ordered = _orderedBase;
    final query = _searchQuery.trim().toLowerCase();
    if (query.isEmpty) {
      _visibleEpisodes = ordered;
      return;
    }
    _visibleEpisodes = ordered
        .where((item) {
          final numStr = (_displayIndexByPath[item.path] ?? 0).toString();
          return item.name.toLowerCase().contains(query) ||
              numStr.contains(query);
        })
        .toList(growable: false);
  }

  Future<void> _ensureDeviceValuesLoaded() async {
    if (_deviceValuesLoaded) return;
    _deviceValuesLoaded = true;
    try {
      final b = await _deviceChannel.invokeMethod<double>('getBrightness');
      final v = await _deviceChannel.invokeMethod<double>('getVolume');
      if (!mounted) return;
      _brightness = b ?? 0.5;
      _volume = v ?? 0.5;
    } catch (_) {}
  }

  void _updateClockLabel() {
    final now = DateTime.now();
    _clockLabel =
        '${now.hour.toString().padLeft(2, '0')}:${now.minute.toString().padLeft(2, '0')}';
  }

  void _ensureStatusPolling(bool active) {
    if (!active) {
      _statusPollTimer?.cancel();
      _statusPollTimer = null;
      return;
    }
    if (_statusPollTimer != null) return;
    unawaited(_refreshBatteryStatus());
    _statusPollTimer = Timer.periodic(const Duration(seconds: 30), (_) {
      if (!mounted) return;
      _updateClockLabel();
      unawaited(_refreshBatteryStatus());
    });
  }

  Future<void> _refreshBatteryStatus() async {
    try {
      final res = await _deviceChannel.invokeMapMethod<String, dynamic>(
        'getBatteryStatus',
      );
      if (!mounted || res == null) return;
      final level = (res['level'] as num?)?.toInt() ?? -1;
      final charging = (res['charging'] as bool?) ?? false;
      if (level != _batteryLevel || charging != _batteryCharging) {
        setState(() {
          _batteryLevel = level;
          _batteryCharging = charging;
          _updateClockLabel();
        });
      }
    } catch (_) {}
  }

  void _cancelAutoNext({bool notify = true}) {
    _autoNextTimer?.cancel();
    _autoNextTimer = null;
    if (_pendingNextEpisode != null || _autoNextCountdown != 0) {
      if (notify && mounted) {
        setState(() {
          _pendingNextEpisode = null;
          _autoNextCountdown = 0;
        });
      } else {
        _pendingNextEpisode = null;
        _autoNextCountdown = 0;
      }
    }
  }

  Future<void> _openByPath(
    String path, {
    bool isRetry = false,
    bool usePreflight = false,
    Duration? startAt,
  }) async {
    final seq = ++_openSeq;
    _cancelAutoNext(notify: false);
    _skipCommitTimer?.cancel();
    _skipBasePos = null;
    _accumulatedSkipSec = 0;

    final prevToken = _streamToken;
    _streamToken = null;

    setState(() {
      _currentPath = path;
      _loading = true;
      _isBuffering = true;
      _error = null;
      if (!isRetry) _retriedOnce = false;
      _completionHandled = false;
      _optimisticPosition = null;
      _pendingNextEpisode = null;
      _autoNextCountdown = 0;
      _showControls = true;
      if (startAt == null) {
        _progress.value = const _PlaybackProgress();
      }
      if (!usePreflight && startAt == null) {
        _videoWidth = 0;
        _videoHeight = 0;
      }
    });

    final entry = _currentEntry;
    Future<MediaStreamDto> streamFuture;
    if (usePreflight &&
        !_preflightConsumed &&
        widget.preflightStreamFuture != null) {
      _preflightConsumed = true;
      streamFuture = widget.preflightStreamFuture!;
    } else {
      streamFuture = rust_api.registerMediaStream(
        remotePath: entry.path,
        fileName: entry.name,
        sizeBytes: entry.sizeBytes > BigInt.zero ? entry.sizeBytes : null,
      );
    }

    if (prevToken != null) {
      unawaited(
        rust_api.revokeMediaStream(token: prevToken).catchError((_) {}),
      );
    }

    try {
      final stream = await streamFuture;
      if (!mounted || seq != _openSeq) {
        unawaited(
          rust_api.revokeMediaStream(token: stream.token).catchError((_) {}),
        );
        return;
      }
      _streamToken = stream.token;
      _streamUrl = stream.streamUrl;
      _mimeType = stream.mimeType;

      final player = _player;
      if (player == null) {
        throw StateError('播放器尚未就绪');
      }
      await player.setPlaylistMode(
        _playMode == EpisodePlayMode.singleLoop
            ? PlaylistMode.single
            : PlaylistMode.none,
      );
      await player.setRate(_playbackSpeed);
      await player.open(Media(stream.streamUrl, start: startAt), play: true);
      if (!mounted || seq != _openSeq) return;
      setState(() => _loading = false);
      _scheduleHide();
      WidgetsBinding.instance.addPostFrameCallback((_) {
        _scrollToCurrentEpisode(animate: true);
      });
    } catch (err) {
      if (!mounted || seq != _openSeq) return;
      if (!_retriedOnce) {
        _retriedOnce = true;
        unawaited(_openByPath(path, isRetry: true, startAt: startAt));
        return;
      }
      setState(() {
        _loading = false;
        _isBuffering = false;
        _error = '播放失败：$err';
      });
    }
  }

  FileEntryDto? _findNextEpisode() {
    final ordered = _orderedBase;
    final idx = ordered.indexWhere((e) => e.path == _currentPath);
    if (idx < 0 || idx + 1 >= ordered.length) return null;
    return ordered[idx + 1];
  }

  void _handleEpisodeCompleted() {
    if (_playMode == EpisodePlayMode.singleLoop) return;
    if (_playMode == EpisodePlayMode.pauseOnEnd) {
      _showControls = true;
      _hideTimer?.cancel();
      return;
    }
    final next = _findNextEpisode();
    if (next == null) {
      _showControls = true;
      _hideTimer?.cancel();
      _flashHud('已播放至最后一集');
      return;
    }
    _autoNextTimer?.cancel();
    _pendingNextEpisode = next;
    _autoNextCountdown = 3;
    _showControls = true;
    _hideTimer?.cancel();
    _autoNextTimer = Timer.periodic(const Duration(seconds: 1), (timer) {
      if (!mounted) {
        timer.cancel();
        return;
      }
      if (_autoNextCountdown <= 1) {
        timer.cancel();
        final target = _pendingNextEpisode;
        _pendingNextEpisode = null;
        _autoNextCountdown = 0;
        if (target != null) {
          unawaited(_openByPath(target.path));
        }
      } else {
        setState(() => _autoNextCountdown--);
      }
    });
  }

  void _scheduleHide() {
    _hideTimer?.cancel();
    if (_activePanel != _PlayerPanel.none || _pendingNextEpisode != null) {
      return;
    }
    if (!_isPlaying) return;
    _hideTimer = Timer(const Duration(seconds: 3), () {
      if (mounted &&
          _dragMode == _DragMode.none &&
          !_speedBoosting &&
          _activePanel == _PlayerPanel.none &&
          _pendingNextEpisode == null) {
        setState(() => _showControls = false);
      }
    });
  }

  void _flashHud(
    String text, {
    IconData? icon,
    Color? iconColor,
    double? progress,
    Duration duration = const Duration(milliseconds: 950),
  }) {
    _hudTimer?.cancel();
    setState(() {
      _hudText = text;
      _hudIcon = icon;
      _hudIconColor = iconColor;
      _hudProgress = progress;
    });
    _hudTimer = Timer(duration, () {
      if (mounted) {
        setState(() {
          _hudText = null;
          _hudIcon = null;
          _hudIconColor = null;
          _hudProgress = null;
        });
      }
    });
  }

  void _showSeekRipple(bool isForward, int accumulatedSeconds) {
    _rippleTimer?.cancel();
    setState(() {
      _doubleTapRippleForward = isForward;
      _doubleTapRippleText =
          '${accumulatedSeconds > 0 ? '+' : ''}${accumulatedSeconds}s';
    });
    _rippleTimer = Timer(const Duration(milliseconds: 620), () {
      if (mounted) {
        setState(() => _doubleTapRippleForward = null);
      }
    });
  }

  void _triggerSkip15(int deltaSeconds, {bool withRipple = false}) {
    final player = _player;
    final dur = _progress.value.duration;
    if (player == null || dur <= Duration.zero || _isLocked) return;

    _cancelAutoNext();
    _completionHandled = false;
    _skipBasePos ??= _optimisticPosition ?? _progress.value.position;
    _accumulatedSkipSec += deltaSeconds;

    final maxMs = (dur.inMilliseconds - 500).clamp(0, dur.inMilliseconds);
    final targetMs = (_skipBasePos!.inMilliseconds + _accumulatedSkipSec * 1000)
        .clamp(0, maxMs);
    final target = Duration(milliseconds: targetMs);

    HapticFeedback.selectionClick();
    final accum = _accumulatedSkipSec;
    setState(() => _optimisticPosition = target);
    if (withRipple) {
      _showSeekRipple(accum >= 0, accum);
    }
    _flashHud(
      '${accum > 0 ? '+' : ''}${accum}s · ${_fmtDuration(target)}',
      icon: accum >= 0 ? Icons.fast_forward_rounded : Icons.fast_rewind_rounded,
      iconColor: Colors.white,
    );
    _scheduleHide();

    _skipCommitTimer?.cancel();
    _skipCommitTimer = Timer(const Duration(milliseconds: 220), () async {
      final commitTarget = _optimisticPosition;
      _skipBasePos = null;
      _accumulatedSkipSec = 0;
      if (commitTarget != null && mounted && _player == player) {
        await player.seek(commitTarget);
        if (mounted) {
          setState(() => _optimisticPosition = null);
        }
      }
    });
  }

  void _openPanel(_PlayerPanel panel) {
    _hideTimer?.cancel();
    setState(() {
      _activePanel = _activePanel == panel ? _PlayerPanel.none : panel;
      if (_activePanel == _PlayerPanel.none) {
        _searchFocusNode.unfocus();
      }
    });
    if (_activePanel == _PlayerPanel.episodes) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        _scrollToCurrentEpisode(animate: false);
      });
    } else if (_activePanel == _PlayerPanel.none) {
      _scheduleHide();
    }
  }

  void _closePanel() {
    _searchFocusNode.unfocus();
    if (_activePanel == _PlayerPanel.none) return;
    setState(() => _activePanel = _PlayerPanel.none);
    _scheduleHide();
  }

  ScrollController? get _activeEpisodeScrollController {
    final useDrawer = _isLandscapeLayout || _isVerticalVideo;
    final ctrl = useDrawer ? _drawerListCtrl : _portraitListCtrl;
    return ctrl.hasClients ? ctrl : null;
  }

  void _scrollToCurrentEpisode({required bool animate}) {
    final ctrl = _activeEpisodeScrollController;
    if (ctrl == null) return;
    final idx = _visibleEpisodes.indexWhere((e) => e.path == _currentPath);
    if (idx < 0) return;

    final useDrawer = _isLandscapeLayout || _isVerticalVideo;
    final viewportH = ctrl.position.viewportDimension;
    final maxScroll = ctrl.position.maxScrollExtent;
    double targetOffset;
    if (_viewMode == EpisodeViewMode.list) {
      final itemH = useDrawer ? 58.0 : 68.0;
      targetOffset = idx * itemH - (viewportH - itemH) / 2;
    } else {
      final cols = useDrawer ? 4 : 5;
      const pitch =
          EpisodePanelContent.gridTileHeight + EpisodePanelContent.gridSpacing;
      final row = idx ~/ cols;
      targetOffset =
          row * pitch - (viewportH - EpisodePanelContent.gridTileHeight) / 2;
    }

    final clamped = targetOffset.clamp(0.0, maxScroll);
    if (animate) {
      unawaited(
        ctrl.animateTo(
          clamped,
          duration: const Duration(milliseconds: 260),
          curve: Curves.easeOutCubic,
        ),
      );
    } else {
      ctrl.jumpTo(clamped);
    }
  }

  Future<void> _toggleFullscreen() async {
    final next = !_isFullscreen;
    _searchFocusNode.unfocus();
    setState(() {
      _isFullscreen = next;
      _activePanel = _PlayerPanel.none;
    });
    if (next) {
      await SystemChrome.setPreferredOrientations(<DeviceOrientation>[
        DeviceOrientation.landscapeLeft,
        DeviceOrientation.landscapeRight,
      ]);
      await SystemChrome.setEnabledSystemUIMode(SystemUiMode.immersiveSticky);
    } else {
      await SystemChrome.setPreferredOrientations(DeviceOrientation.values);
      await SystemChrome.setEnabledSystemUIMode(SystemUiMode.edgeToEdge);
      WidgetsBinding.instance.addPostFrameCallback((_) {
        _scrollToCurrentEpisode(animate: false);
      });
    }
    _scheduleHide();
  }

  Future<void> _setSpeed(double speed) async {
    _playbackSpeed = speed;
    await _player?.setRate(speed);
    if (!mounted) return;
    HapticFeedback.selectionClick();
    _closePanel();
    _flashHud('倍速 ${speed}x', icon: Icons.speed_rounded);
  }

  void _cycleFitMode() {
    const modes = _VideoFitMode.values;
    final nextIdx = (modes.indexOf(_fitMode) + 1) % modes.length;
    setState(() => _fitMode = modes[nextIdx]);
    HapticFeedback.selectionClick();
    _flashHud('画面：${_fitMode.label}', icon: Icons.aspect_ratio_rounded);
  }

  Future<void> _toggleHwdec(bool enabled) async {
    if (_preferHwdec == enabled) return;
    final curPos = _progress.value.position;
    setState(() => _preferHwdec = enabled);
    await PanDeskPlayerPool.instance.setPreferHwdec(enabled);
    if (!mounted) return;
    HapticFeedback.selectionClick();
    _closePanel();
    _flashHud(enabled ? '已切换至硬件解码' : '已切换至软件解码', icon: Icons.memory_rounded);
    if (_streamUrl != null && _player != null) {
      await _player!.open(Media(_streamUrl!, start: curPos), play: _isPlaying);
    }
  }

  void _cyclePlayMode() {
    final next = _playMode.next;
    setState(() => _playMode = next);
    unawaited(
      _player?.setPlaylistMode(
        next == EpisodePlayMode.singleLoop
            ? PlaylistMode.single
            : PlaylistMode.none,
      ),
    );
    if (next != EpisodePlayMode.sequential) {
      _cancelAutoNext();
    }
    HapticFeedback.selectionClick();
    _flashHud('播放模式：${next.label}');
  }

  void _toggleReverse() {
    setState(() {
      _isReversed = !_isReversed;
      _recomputeVisibleEpisodes();
    });
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _scrollToCurrentEpisode(animate: false);
    });
  }

  void _toggleViewMode() {
    setState(() {
      _viewMode = _viewMode == EpisodeViewMode.list
          ? EpisodeViewMode.grid
          : EpisodeViewMode.list;
    });
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _scrollToCurrentEpisode(animate: false);
    });
  }

  void _toggleSearch() {
    setState(() {
      _showSearchBar = !_showSearchBar;
      if (!_showSearchBar) {
        _searchQuery = '';
        _searchCtrl.clear();
        _searchFocusNode.unfocus();
        _recomputeVisibleEpisodes();
      }
    });
    if (_showSearchBar) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) _searchFocusNode.requestFocus();
      });
    } else {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        _scrollToCurrentEpisode(animate: false);
      });
    }
  }

  Future<void> _openExternal() async {
    final url = _streamUrl;
    if (url == null) return;
    try {
      await _player?.pause();
      await _deviceChannel.invokeMethod<bool>(
        'openExternalMedia',
        <String, dynamic>{'url': url, 'mimeType': _mimeType ?? 'video/*'},
      );
    } on PlatformException catch (e) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text(e.message ?? '未找到外部播放器')));
    }
  }

  void _handlePop() {
    if (_isLocked) {
      setState(() => _showControls = true);
      _flashHud('请先点击左侧锁屏图标解锁', icon: Icons.lock_rounded);
      return;
    }
    if (_searchFocusNode.hasFocus) {
      _searchFocusNode.unfocus();
      return;
    }
    if (_activePanel != _PlayerPanel.none) {
      _closePanel();
      return;
    }
    if (_isFullscreen) {
      unawaited(_toggleFullscreen());
      return;
    }
    _cancelAutoNext(notify: false);
    Navigator.of(context).pop();
  }

  String _fmtDuration(Duration d) {
    final total = d.inSeconds < 0 ? 0 : d.inSeconds;
    final h = total ~/ 3600;
    final m = (total % 3600) ~/ 60;
    final s = total % 60;
    final mm = m.toString().padLeft(2, '0');
    final ss = s.toString().padLeft(2, '0');
    if (h > 0) return '${h.toString().padLeft(2, '0')}:$mm:$ss';
    return '$mm:$ss';
  }

  Widget _buildEpisodePanel({
    required bool isCompactDrawer,
    required ScrollController scrollController,
    VoidCallback? onClose,
  }) {
    return EpisodePanelContent(
      episodes: _visibleEpisodes,
      displayIndexByPath: _displayIndexByPath,
      totalCount: _baseEpisodes.length,
      currentPath: _currentPath,
      watchedPaths: _watchedPaths,
      isPlaying: _isPlaying,
      isCompactDrawer: isCompactDrawer,
      isReversed: _isReversed,
      viewMode: _viewMode,
      playMode: _playMode,
      searchQuery: _searchQuery,
      showSearchBar: _showSearchBar,
      scrollController: scrollController,
      searchController: _searchCtrl,
      searchFocusNode: _searchFocusNode,
      onSelectEpisode: (item) {
        if (item.path == _currentPath) {
          if (onClose != null) onClose();
          return;
        }
        if (isCompactDrawer) _closePanel();
        unawaited(_openByPath(item.path));
      },
      onToggleReverse: _toggleReverse,
      onToggleViewMode: _toggleViewMode,
      onCyclePlayMode: _cyclePlayMode,
      onLocateCurrent: () => _scrollToCurrentEpisode(animate: true),
      onToggleSearch: _toggleSearch,
      onSearchChanged: (val) {
        setState(() {
          _searchQuery = val;
          _recomputeVisibleEpisodes();
        });
      },
      onClose: onClose,
    );
  }

  Widget _buildVideoStage({required bool isOverlayLayout}) {
    final tokens = context.tokens;
    final player = _player;
    final videoController = _videoController;
    final hasControls = _showControls && !_isLocked;
    final nextEp = _findNextEpisode();
    final activeNum = _displayIndexByPath[_currentPath] ?? 1;
    final isLandscape = _isLandscapeLayout;
    final posterPath = widget.initialPosterPath;
    final hasPoster = posterPath != null && posterPath.isNotEmpty;

    _ensureStatusPolling(isLandscape);

    final isReady = !_loading && videoController != null;

    return LayoutBuilder(
      builder: (_, box) {
        final double centerSize;
        final double centerIconSize;
        final double skipSize;
        final double skipIconSize;
        final double centerGap;
        if (isLandscape) {
          centerSize = 62;
          centerIconSize = 32;
          skipSize = 48;
          skipIconSize = 28;
          centerGap = 84;
        } else if (isOverlayLayout) {
          centerSize = 58;
          centerIconSize = 30;
          skipSize = 44;
          skipIconSize = 26;
          centerGap = 48;
        } else {
          centerSize = 52;
          centerIconSize = 26;
          skipSize = 40;
          skipIconSize = 24;
          centerGap = 40;
        }

        final showCenterTransport =
            _error == null &&
            _activePanel == _PlayerPanel.none &&
            _dragMode == _DragMode.none &&
            !_speedBoosting &&
            ((_showControls && !_isLocked) || _loading || _isBuffering);

        return ColoredBox(
          color: Colors.black,
          child: Stack(
            alignment: Alignment.center,
            children: [
              // 底层视频画布与手势层
              Positioned.fill(
                child: GestureDetector(
                  behavior: HitTestBehavior.opaque,
                  onTap: () {
                    if (_activePanel != _PlayerPanel.none) {
                      _closePanel();
                      return;
                    }
                    setState(() => _showControls = !_showControls);
                    if (_showControls) _scheduleHide();
                  },
                  onDoubleTapDown: (d) => _lastDoubleTapDx = d.localPosition.dx,
                  onDoubleTap:
                      _isLocked ||
                          player == null ||
                          _activePanel != _PlayerPanel.none
                      ? null
                      : () {
                          final ratio = box.maxWidth > 0
                              ? _lastDoubleTapDx / box.maxWidth
                              : 0.5;
                          if (ratio < 0.30) {
                            _triggerSkip15(-15, withRipple: true);
                          } else if (ratio > 0.70) {
                            _triggerSkip15(15, withRipple: true);
                          } else {
                            if (_isPlaying) {
                              unawaited(player.pause());
                              _flashHud('已暂停', icon: Icons.pause_rounded);
                            } else {
                              unawaited(player.play());
                              _flashHud('继续播放', icon: Icons.play_arrow_rounded);
                            }
                            _scheduleHide();
                          }
                        },
                  onLongPressStart:
                      _isLocked ||
                          player == null ||
                          _activePanel != _PlayerPanel.none
                      ? null
                      : (_) {
                          HapticFeedback.lightImpact();
                          setState(() => _speedBoosting = true);
                          unawaited(player.setRate(2.0));
                        },
                  onLongPressEnd: (_) {
                    if (_speedBoosting) {
                      setState(() => _speedBoosting = false);
                      unawaited(_player?.setRate(_playbackSpeed));
                      _scheduleHide();
                    }
                  },
                  onHorizontalDragStart:
                      _isLocked ||
                          player == null ||
                          _activePanel != _PlayerPanel.none ||
                          _progress.value.duration <= Duration.zero
                      ? null
                      : (details) {
                          _cancelAutoNext();
                          _dragMode = _DragMode.seek;
                          _dragStartCoord = details.localPosition.dx;
                          _dragPreviewPos =
                              _optimisticPosition ?? _progress.value.position;
                          _hideTimer?.cancel();
                        },
                  onHorizontalDragUpdate:
                      _isLocked ||
                          player == null ||
                          _activePanel != _PlayerPanel.none
                      ? null
                      : (details) {
                          if (_dragMode != _DragMode.seek) return;
                          final dur = _progress.value.duration;
                          final dx = details.localPosition.dx - _dragStartCoord;
                          final spanSecs = (dur.inSeconds * 0.25).clamp(
                            60,
                            180,
                          );
                          final deltaMs =
                              ((dx / math.max(1.0, box.maxWidth)) *
                                      spanSecs *
                                      1000)
                                  .round();
                          final targetMs =
                              (_progress.value.position.inMilliseconds +
                                      deltaMs)
                                  .clamp(0, dur.inMilliseconds);
                          final nextPos = Duration(milliseconds: targetMs);
                          setState(() {
                            _dragPreviewPos = nextPos;
                            _hudText =
                                '${_fmtDuration(nextPos)} / ${_fmtDuration(dur)}';
                            _hudIcon = deltaMs >= 0
                                ? Icons.fast_forward_rounded
                                : Icons.fast_rewind_rounded;
                            _hudProgress = null;
                          });
                        },
                  onHorizontalDragEnd: (_) {
                    if (_dragMode != _DragMode.seek) return;
                    final target = _dragPreviewPos;
                    _dragMode = _DragMode.none;
                    _completionHandled = false;
                    unawaited(_player?.seek(target));
                    _flashHud(
                      '已跳转至 ${_fmtDuration(target)}',
                      icon: Icons.play_arrow_rounded,
                    );
                    _scheduleHide();
                  },
                  onVerticalDragStart:
                      _isLocked || _activePanel != _PlayerPanel.none
                      ? null
                      : (details) {
                          final y = details.localPosition.dy;
                          if (y < 36 || y > box.maxHeight - 36) return;
                          unawaited(_ensureDeviceValuesLoaded());
                          if (details.localPosition.dx < box.maxWidth * 0.5) {
                            _dragMode = _DragMode.brightness;
                            _dragStartValue = _brightness;
                          } else {
                            _dragMode = _DragMode.volume;
                            _dragStartValue = _volume;
                          }
                          _dragStartCoord = y;
                        },
                  onVerticalDragUpdate:
                      _isLocked || _activePanel != _PlayerPanel.none
                      ? null
                      : (details) {
                          if (_dragMode != _DragMode.brightness &&
                              _dragMode != _DragMode.volume) {
                            return;
                          }
                          final delta =
                              (_dragStartCoord - details.localPosition.dy) /
                              math.max(1.0, box.maxHeight * 0.7);
                          final next = (_dragStartValue + delta).clamp(
                            0.0,
                            1.0,
                          );
                          if (_dragMode == _DragMode.brightness) {
                            _brightness = next;
                            unawaited(
                              _deviceChannel.invokeMethod<void>(
                                'setBrightness',
                                <String, dynamic>{
                                  'value': next.clamp(0.01, 1.0),
                                },
                              ),
                            );
                            setState(() {
                              _hudText = '${(next * 100).round()}%';
                              _hudIcon = Icons.brightness_6_rounded;
                              _hudProgress = next;
                            });
                          } else {
                            _volume = next;
                            unawaited(
                              _deviceChannel.invokeMethod<void>(
                                'setVolume',
                                <String, dynamic>{'value': next},
                              ),
                            );
                            setState(() {
                              _hudText = '${(next * 100).round()}%';
                              _hudIcon = next <= 0.01
                                  ? Icons.volume_off_rounded
                                  : Icons.volume_up_rounded;
                              _hudProgress = next;
                            });
                          }
                        },
                  onVerticalDragEnd: (_) {
                    if (_dragMode == _DragMode.brightness ||
                        _dragMode == _DragMode.volume) {
                      _dragMode = _DragMode.none;
                      _hudTimer?.cancel();
                      _hudTimer = Timer(const Duration(milliseconds: 620), () {
                        if (mounted) {
                          setState(() {
                            _hudText = null;
                            _hudIcon = null;
                            _hudProgress = null;
                          });
                        }
                      });
                    }
                  },
                  child: videoController != null
                      ? Video(
                          controller: videoController,
                          fit: _fitMode.boxFit,
                          fill: Colors.black,
                          controls: null,
                          wakelock: true,
                          pauseUponEnteringBackgroundMode: true,
                          subtitleViewConfiguration:
                              const SubtitleViewConfiguration(
                                style: TextStyle(
                                  height: 1.4,
                                  fontSize: 22.0,
                                  color: Colors.white,
                                  fontWeight: FontWeight.w500,
                                  shadows: <Shadow>[
                                    Shadow(
                                      blurRadius: 6,
                                      color: Color(0xCC000000),
                                    ),
                                  ],
                                ),
                                padding: EdgeInsets.all(20),
                              ),
                        )
                      : const ColoredBox(color: Colors.black),
                ),
              ),
              // 缩略图封面融合层：首帧解码完成前防黑屏闪断（严格 Positioned.fill 在外）
              if (hasPoster)
                Positioned.fill(
                  child: IgnorePointer(
                    child: AnimatedOpacity(
                      opacity: _firstFrameReady ? 0.0 : 1.0,
                      duration: const Duration(milliseconds: 220),
                      curve: Curves.easeOut,
                      child: Image.file(
                        File(posterPath),
                        fit: BoxFit.contain,
                        gaplessPlayback: true,
                        errorBuilder: (_, _, _) => const SizedBox.shrink(),
                      ),
                    ),
                  ),
                ),
              // 左右双击弧形涟漪反馈
              if (_doubleTapRippleForward != null)
                Positioned.fill(
                  child: DoubleTapSeekRipple(
                    isForward: _doubleTapRippleForward!,
                    secondsText: _doubleTapRippleText,
                  ),
                ),
              // 中轴无框播控组
              if (showCenterTransport)
                PlayerCenterControls(
                  isPlaying: _isPlaying,
                  isBuffering: _loading || _isBuffering,
                  isInitialized: isReady,
                  centerSize: centerSize,
                  centerIconSize: centerIconSize,
                  skipSize: skipSize,
                  skipIconSize: skipIconSize,
                  gap: centerGap,
                  onTogglePlay: () {
                    if (player == null) return;
                    _cancelAutoNext();
                    if (_isPlaying) {
                      unawaited(player.pause());
                      _flashHud('已暂停', icon: Icons.pause_rounded);
                    } else {
                      unawaited(player.play());
                      _flashHud('继续播放', icon: Icons.play_arrow_rounded);
                    }
                    _scheduleHide();
                  },
                  onSkipBackward: () => _triggerSkip15(-15),
                  onSkipForward: () => _triggerSkip15(15),
                ),
              // 错误兜底层
              if (_error != null)
                Center(
                  child: Padding(
                    padding: const EdgeInsets.all(AppSpacing.l),
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Text(
                          _error!,
                          textAlign: TextAlign.center,
                          style: const TextStyle(color: Colors.white),
                        ),
                        const SizedBox(height: AppSpacing.m),
                        Wrap(
                          spacing: AppSpacing.s,
                          children: [
                            OutlinedButton(
                              onPressed: () =>
                                  unawaited(_openByPath(_currentPath)),
                              child: const Text('重试播放'),
                            ),
                            FilledButton.icon(
                              onPressed: _openExternal,
                              icon: const Icon(Icons.open_in_new_rounded),
                              label: const Text('外部播放器打开'),
                            ),
                          ],
                        ),
                      ],
                    ),
                  ),
                ),
              // 顶部居中磨砂胶囊（长按倍速 / 亮度音量 / 跳转进度统一收口）
              if (_speedBoosting)
                Positioned(
                  top: isOverlayLayout ? 56 : 12,
                  child: const TopFrostedPillHud(
                    text: '2.0x 倍速播放中',
                    icon: Icons.fast_forward_rounded,
                  ),
                )
              else if (_hudText != null)
                Positioned(
                  top: isOverlayLayout ? 56 : 12,
                  child: TopFrostedPillHud(
                    text: _hudText!,
                    icon: _hudIcon,
                    iconColor: _hudIconColor,
                    progress: _hudProgress,
                  ),
                ),
              // 横屏 / 锁屏状态左侧悬浮锁钮
              if (_showControls && (_isLocked || isLandscape))
                Positioned(
                  left: AppSpacing.m,
                  child: SafeArea(
                    right: false,
                    top: false,
                    bottom: false,
                    child: ClipOval(
                      child: BackdropFilter(
                        filter: ImageFilter.blur(sigmaX: 12, sigmaY: 12),
                        child: IconButton(
                          tooltip: _isLocked ? '解锁屏幕' : '锁定屏幕防误触',
                          style: IconButton.styleFrom(
                            backgroundColor: const Color(0x6609111C),
                            foregroundColor: Colors.white,
                          ),
                          icon: Icon(
                            _isLocked
                                ? Icons.lock_rounded
                                : Icons.lock_open_rounded,
                            size: 20,
                          ),
                          onPressed: () {
                            setState(() {
                              _isLocked = !_isLocked;
                              if (_isLocked) {
                                _activePanel = _PlayerPanel.none;
                                _searchFocusNode.unfocus();
                              }
                            });
                            _flashHud(
                              _isLocked ? '已锁屏' : '已解锁',
                              icon: _isLocked
                                  ? Icons.lock_rounded
                                  : Icons.lock_open_rounded,
                            );
                            _scheduleHide();
                          },
                        ),
                      ),
                    ),
                  ),
                ),
              // 顶部三段式自然透明渐变控制栏
              Positioned(
                top: 0,
                left: 0,
                right: 0,
                child: IgnorePointer(
                  ignoring: !hasControls,
                  child: AnimatedOpacity(
                    opacity: hasControls ? 1.0 : 0.0,
                    duration: const Duration(milliseconds: 200),
                    curve: Curves.easeOutCubic,
                    child: AnimatedSlide(
                      offset: hasControls
                          ? Offset.zero
                          : const Offset(0, -0.06),
                      duration: const Duration(milliseconds: 200),
                      curve: Curves.easeOutCubic,
                      child: DecoratedBox(
                        decoration: BoxDecoration(
                          gradient: LinearGradient(
                            begin: Alignment.topCenter,
                            end: Alignment.bottomCenter,
                            stops: const <double>[0.0, 0.55, 1.0],
                            colors: <Color>[
                              Colors.black.withValues(alpha: 0.72),
                              Colors.black.withValues(alpha: 0.28),
                              Colors.transparent,
                            ],
                          ),
                        ),
                        child: SafeArea(
                          top: isOverlayLayout,
                          bottom: false,
                          child: SizedBox(
                            height: isOverlayLayout ? 56 : 48,
                            child: Row(
                              children: [
                                IconButton(
                                  icon: const Icon(
                                    Icons.arrow_back_ios_new_rounded,
                                    color: Colors.white,
                                    size: 19,
                                  ),
                                  onPressed: _handlePop,
                                ),
                                Expanded(
                                  child: Column(
                                    mainAxisAlignment: MainAxisAlignment.center,
                                    crossAxisAlignment:
                                        CrossAxisAlignment.start,
                                    children: [
                                      Text(
                                        stripFileExtension(_currentEntry.name),
                                        maxLines: 1,
                                        overflow: TextOverflow.ellipsis,
                                        style: const TextStyle(
                                          color: Colors.white,
                                          fontSize: 14.5,
                                          fontWeight: FontWeight.w600,
                                        ),
                                      ),
                                      if (_qualityBadgeLabel != null)
                                        Text(
                                          _preferHwdec
                                              ? '${_qualityBadgeLabel!} · 硬解'
                                              : '${_qualityBadgeLabel!} · 软解',
                                          style: TextStyle(
                                            color: Colors.white.withValues(
                                              alpha: 0.56,
                                            ),
                                            fontSize: 10,
                                            fontWeight: FontWeight.w500,
                                          ).tabular,
                                        ),
                                    ],
                                  ),
                                ),
                                if (isLandscape) _buildStatusCluster(),
                                IconButton(
                                  tooltip: '音轨 / 字幕 / 解码',
                                  icon: Icon(
                                    Icons.subtitles_outlined,
                                    color: _activePanel == _PlayerPanel.tracks
                                        ? tokens.accent
                                        : Colors.white,
                                    size: 20,
                                  ),
                                  onPressed: () =>
                                      _openPanel(_PlayerPanel.tracks),
                                ),
                                if (!isLandscape)
                                  IconButton(
                                    tooltip: '锁定屏幕防误触',
                                    icon: const Icon(
                                      Icons.lock_open_rounded,
                                      color: Colors.white,
                                      size: 19,
                                    ),
                                    onPressed: () {
                                      setState(() {
                                        _isLocked = true;
                                        _activePanel = _PlayerPanel.none;
                                        _searchFocusNode.unfocus();
                                      });
                                      _flashHud(
                                        '已锁屏',
                                        icon: Icons.lock_rounded,
                                      );
                                      _scheduleHide();
                                    },
                                  ),
                                IconButton(
                                  tooltip: '使用外部播放器打开',
                                  icon: const Icon(
                                    Icons.open_in_new_rounded,
                                    color: Colors.white,
                                    size: 19,
                                  ),
                                  onPressed: _openExternal,
                                ),
                              ],
                            ),
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
              ),
              // 自动连播 3 秒提示条
              if (_pendingNextEpisode != null && !_isLocked)
                Positioned(
                  left: AppSpacing.m,
                  right: AppSpacing.m,
                  bottom: isOverlayLayout ? 94 : 74,
                  child: Align(
                    alignment: Alignment.centerLeft,
                    child: AutoNextBanner(
                      nextTitle: stripFileExtension(_pendingNextEpisode!.name),
                      countdownSeconds: _autoNextCountdown,
                      onPlayNow: () {
                        final target = _pendingNextEpisode;
                        _cancelAutoNext();
                        if (target != null) {
                          unawaited(_openByPath(target.path));
                        }
                      },
                      onCancel: _cancelAutoNext,
                    ),
                  ),
                ),
              // 底部三段式自然透明渐变控制栏（局部监听 _progress，零整树重绘）
              Positioned(
                bottom: 0,
                left: 0,
                right: 0,
                child: IgnorePointer(
                  ignoring: !hasControls,
                  child: AnimatedOpacity(
                    opacity: hasControls ? 1.0 : 0.0,
                    duration: const Duration(milliseconds: 200),
                    curve: Curves.easeOutCubic,
                    child: AnimatedSlide(
                      offset: hasControls ? Offset.zero : const Offset(0, 0.06),
                      duration: const Duration(milliseconds: 200),
                      curve: Curves.easeOutCubic,
                      child: DecoratedBox(
                        decoration: BoxDecoration(
                          gradient: LinearGradient(
                            begin: Alignment.bottomCenter,
                            end: Alignment.topCenter,
                            stops: const <double>[0.0, 0.50, 1.0],
                            colors: <Color>[
                              Colors.black.withValues(alpha: 0.78),
                              Colors.black.withValues(alpha: 0.36),
                              Colors.transparent,
                            ],
                          ),
                        ),
                        child: SafeArea(
                          top: false,
                          bottom: isOverlayLayout,
                          child: Padding(
                            padding: EdgeInsets.fromLTRB(
                              AppSpacing.s,
                              AppSpacing.m,
                              AppSpacing.s,
                              isOverlayLayout ? AppSpacing.s : 4,
                            ),
                            child: ValueListenableBuilder<_PlaybackProgress>(
                              valueListenable: _progress,
                              builder: (_, prog, _) {
                                final pos = _dragMode == _DragMode.seek
                                    ? _dragPreviewPos
                                    : (_optimisticPosition ?? prog.position);
                                return Column(
                                  mainAxisSize: MainAxisSize.min,
                                  children: [
                                    Padding(
                                      padding: const EdgeInsets.symmetric(
                                        horizontal: AppSpacing.xs,
                                      ),
                                      child: CinemaProgressBar(
                                        position: pos,
                                        buffered: prog.buffered,
                                        duration: prog.duration,
                                        enabled:
                                            player != null &&
                                            prog.duration > Duration.zero,
                                        activeColor: Colors.white,
                                        onDragStart: (_) {
                                          _cancelAutoNext();
                                          _hideTimer?.cancel();
                                        },
                                        onDragUpdate: (target) {
                                          _dragMode = _DragMode.seek;
                                          _dragPreviewPos = target;
                                        },
                                        onSeekCommit: (target) {
                                          _dragMode = _DragMode.none;
                                          _completionHandled = false;
                                          _optimisticPosition = null;
                                          unawaited(player?.seek(target));
                                          _scheduleHide();
                                        },
                                      ),
                                    ),
                                    _buildControlsRow(
                                      player: player,
                                      pos: pos,
                                      dur: prog.duration,
                                      nextEp: nextEp,
                                      activeNum: activeNum,
                                      isOverlayLayout: isOverlayLayout,
                                      tokens: tokens,
                                    ),
                                  ],
                                );
                              },
                            ),
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            ],
          ),
        );
      },
    );
  }

  Widget _buildStatusCluster() {
    final IconData batteryIcon;
    if (_batteryCharging) {
      batteryIcon = Icons.battery_charging_full_rounded;
    } else if (_batteryLevel >= 80) {
      batteryIcon = Icons.battery_full_rounded;
    } else if (_batteryLevel >= 50) {
      batteryIcon = Icons.battery_5_bar_rounded;
    } else if (_batteryLevel >= 20) {
      batteryIcon = Icons.battery_3_bar_rounded;
    } else {
      batteryIcon = Icons.battery_1_bar_rounded;
    }
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 6),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (_batteryLevel >= 0) ...[
            Icon(
              batteryIcon,
              size: 16,
              color: Colors.white.withValues(alpha: 0.72),
            ),
            const SizedBox(width: 2),
            Text(
              '$_batteryLevel%',
              style: TextStyle(
                color: Colors.white.withValues(alpha: 0.72),
                fontSize: 10.5,
                fontWeight: FontWeight.w500,
              ).tabular,
            ),
            const SizedBox(width: 6),
          ],
          Text(
            _clockLabel,
            style: TextStyle(
              color: Colors.white.withValues(alpha: 0.78),
              fontSize: 11,
              fontWeight: FontWeight.w500,
            ).tabular,
          ),
        ],
      ),
    );
  }

  Widget _buildControlsRow({
    required Player? player,
    required Duration pos,
    required Duration dur,
    required FileEntryDto? nextEp,
    required int activeNum,
    required bool isOverlayLayout,
    required AppTokens tokens,
  }) {
    return Row(
      children: [
        SizedBox(
          width: 36,
          height: 36,
          child: IconButton(
            padding: EdgeInsets.zero,
            icon: MorphingPlayPauseIcon(
              isPlaying: _isPlaying,
              size: 20,
              color: Colors.white,
              withShadow: false,
            ),
            onPressed: player == null
                ? null
                : () {
                    _cancelAutoNext();
                    if (_isPlaying) {
                      unawaited(player.pause());
                    } else {
                      unawaited(player.play());
                    }
                    _scheduleHide();
                  },
          ),
        ),
        if (nextEp != null)
          SizedBox(
            width: 34,
            height: 36,
            child: IconButton(
              padding: EdgeInsets.zero,
              tooltip: '下一集',
              icon: const Icon(
                Icons.skip_next_rounded,
                color: Colors.white,
                size: 22,
              ),
              onPressed: () => unawaited(_openByPath(nextEp.path)),
            ),
          ),
        const SizedBox(width: 2),
        Text(
          '${_fmtDuration(pos)} / ${_fmtDuration(dur)}',
          style: TextStyle(
            color: Colors.white.withValues(alpha: 0.85),
            fontSize: 11.5,
            fontWeight: FontWeight.w500,
          ).tabular,
        ),
        const Spacer(),
        if (isOverlayLayout && _hasMultipleEpisodes)
          _buildTextPillButton(
            label: '选集 $activeNum/${_baseEpisodes.length}',
            active: _activePanel == _PlayerPanel.episodes,
            accent: tokens.accent,
            onTap: () => _openPanel(_PlayerPanel.episodes),
          ),
        _buildTextPillButton(
          label: '${_playbackSpeed}x',
          active: _activePanel == _PlayerPanel.speed,
          accent: tokens.accent,
          onTap: () => _openPanel(_PlayerPanel.speed),
        ),
        if (_isLandscapeLayout)
          _buildTextPillButton(
            label: _fitMode.label,
            active: false,
            accent: tokens.accent,
            onTap: _cycleFitMode,
          ),
        SizedBox(
          width: 36,
          height: 36,
          child: IconButton(
            padding: EdgeInsets.zero,
            tooltip: _isFullscreen ? '退出全屏' : '横屏全屏',
            icon: Icon(
              _isFullscreen
                  ? Icons.fullscreen_exit_rounded
                  : Icons.fullscreen_rounded,
              color: Colors.white,
              size: 22,
            ),
            onPressed: _toggleFullscreen,
          ),
        ),
      ],
    );
  }

  Widget _buildTextPillButton({
    required String label,
    required bool active,
    required Color accent,
    required VoidCallback onTap,
  }) {
    return Padding(
      padding: const EdgeInsets.only(left: 4),
      child: InkWell(
        borderRadius: BorderRadius.circular(999),
        onTap: onTap,
        child: Container(
          padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
          decoration: BoxDecoration(
            color: active
                ? accent.withValues(alpha: 0.22)
                : Colors.white.withValues(alpha: 0.12),
            borderRadius: BorderRadius.circular(999),
          ),
          child: Text(
            label,
            style: TextStyle(
              color: active ? accent : Colors.white,
              fontSize: 11.5,
              fontWeight: FontWeight.w600,
              height: 1.1,
            ).tabular,
          ),
        ),
      ),
    );
  }

  Widget _buildPortraitSpeedGridSheet(BuildContext context) {
    final tokens = context.tokens;
    return ClipRRect(
      borderRadius: const BorderRadius.vertical(top: Radius.circular(20)),
      child: BackdropFilter(
        filter: ImageFilter.blur(sigmaX: 18, sigmaY: 18),
        child: DecoratedBox(
          decoration: BoxDecoration(
            color: const Color(0xCC0B111A),
            borderRadius: const BorderRadius.vertical(top: Radius.circular(20)),
            border: Border(
              top: BorderSide(color: Colors.white.withValues(alpha: 0.12)),
            ),
          ),
          child: SafeArea(
            top: false,
            child: Padding(
              padding: const EdgeInsets.fromLTRB(
                AppSpacing.m,
                8,
                AppSpacing.m,
                AppSpacing.m,
              ),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Container(
                    width: 36,
                    height: 4,
                    margin: const EdgeInsets.only(bottom: 8),
                    decoration: BoxDecoration(
                      color: Colors.white24,
                      borderRadius: BorderRadius.circular(2),
                    ),
                  ),
                  Row(
                    children: [
                      const Text(
                        '播放倍速',
                        style: TextStyle(
                          color: Colors.white,
                          fontSize: 14.5,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                      const SizedBox(width: 8),
                      const Text(
                        '长按画面临时 2.0x',
                        style: TextStyle(color: Colors.white54, fontSize: 11),
                      ),
                      const Spacer(),
                      IconButton(
                        visualDensity: VisualDensity.compact,
                        icon: const Icon(
                          Icons.close_rounded,
                          color: Colors.white70,
                          size: 20,
                        ),
                        onPressed: _closePanel,
                      ),
                    ],
                  ),
                  const SizedBox(height: 8),
                  GridView.count(
                    crossAxisCount: 4,
                    shrinkWrap: true,
                    physics: const NeverScrollableScrollPhysics(),
                    mainAxisSpacing: 10,
                    crossAxisSpacing: 8,
                    childAspectRatio: 1.9,
                    children: _speeds
                        .map((s) {
                          final active = s == _playbackSpeed;
                          return Material(
                            color: active
                                ? tokens.accent.withValues(alpha: 0.22)
                                : Colors.white.withValues(alpha: 0.08),
                            shape: RoundedRectangleBorder(
                              borderRadius: BorderRadius.circular(12),
                              side: BorderSide(
                                width: active ? 1.2 : 0.6,
                                color: active
                                    ? tokens.accent
                                    : Colors.white.withValues(alpha: 0.10),
                              ),
                            ),
                            child: InkWell(
                              borderRadius: BorderRadius.circular(12),
                              onTap: () => unawaited(_setSpeed(s)),
                              child: Center(
                                child: Text(
                                  '${s}x',
                                  style: TextStyle(
                                    fontSize: 13.5,
                                    fontWeight: active
                                        ? FontWeight.w700
                                        : FontWeight.w500,
                                    color: active
                                        ? tokens.accent
                                        : const Color(0xFFD8E3EF),
                                  ).tabular,
                                ),
                              ),
                            ),
                          );
                        })
                        .toList(growable: false),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }

  Widget _buildSpeedOverlay(
    BuildContext context, {
    required bool isRightDrawer,
  }) {
    final tokens = context.tokens;
    final list = ListView(
      shrinkWrap: true,
      padding: const EdgeInsets.symmetric(vertical: AppSpacing.s),
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(
            AppSpacing.m,
            AppSpacing.xs,
            AppSpacing.xs,
            AppSpacing.xs,
          ),
          child: Row(
            children: [
              const Text(
                '播放倍速',
                style: TextStyle(
                  color: Colors.white,
                  fontSize: 14.5,
                  fontWeight: FontWeight.w600,
                ),
              ),
              const Spacer(),
              IconButton(
                visualDensity: VisualDensity.compact,
                icon: const Icon(Icons.close_rounded, color: Colors.white70),
                onPressed: _closePanel,
              ),
            ],
          ),
        ),
        ..._speeds.map(
          (s) => ListTile(
            dense: true,
            title: Text(
              '${s}x',
              style: TextStyle(
                color: s == _playbackSpeed ? tokens.accent : Colors.white,
                fontWeight: s == _playbackSpeed
                    ? FontWeight.w600
                    : FontWeight.w400,
              ).tabular,
            ),
            trailing: s == _playbackSpeed
                ? Icon(Icons.check_rounded, color: tokens.accent, size: 18)
                : null,
            onTap: () => unawaited(_setSpeed(s)),
          ),
        ),
      ],
    );
    return isRightDrawer
        ? SafeArea(left: false, child: list)
        : SafeArea(top: false, child: list);
  }

  Widget _buildTracksPanelContent({required bool isRightDrawer}) {
    final tokens = context.tokens;
    final audioTracks = _tracks.audio
        .where((t) => t.id != 'auto' && t.id != 'no')
        .toList(growable: false);
    final subtitleTracks = _tracks.subtitle
        .where((t) => t.id != 'auto')
        .toList(growable: false);

    String trackLabel(String id, String? title, String? lang, String? codec) {
      if (id == 'no') return '关闭';
      final parts = <String>[
        if (title != null && title.trim().isNotEmpty) title.trim(),
        if (lang != null && lang.trim().isNotEmpty) lang.trim().toUpperCase(),
        if (codec != null && codec.trim().isNotEmpty)
          codec.trim().toUpperCase(),
      ];
      return parts.isEmpty ? '轨道 #$id' : parts.join(' · ');
    }

    final body = ListView(
      padding: const EdgeInsets.fromLTRB(
        AppSpacing.m,
        AppSpacing.s,
        AppSpacing.m,
        AppSpacing.l,
      ),
      children: [
        Row(
          children: [
            const Text(
              '播放设置',
              style: TextStyle(
                color: Colors.white,
                fontSize: 15,
                fontWeight: FontWeight.w600,
              ),
            ),
            const Spacer(),
            IconButton(
              visualDensity: VisualDensity.compact,
              icon: const Icon(Icons.close_rounded, color: Colors.white70),
              onPressed: _closePanel,
            ),
          ],
        ),
        const SizedBox(height: 6),
        const Text(
          '画面比例',
          style: TextStyle(color: Colors.white60, fontSize: 11.5),
        ),
        const SizedBox(height: 6),
        Wrap(
          spacing: 8,
          children: _VideoFitMode.values
              .map((mode) {
                final active = _fitMode == mode;
                return ChoiceChip(
                  label: Text(mode.label),
                  selected: active,
                  onSelected: (_) {
                    setState(() => _fitMode = mode);
                    _flashHud('画面：${mode.label}');
                  },
                );
              })
              .toList(growable: false),
        ),
        const SizedBox(height: 14),
        const Text(
          '解码引擎（libmpv）',
          style: TextStyle(color: Colors.white60, fontSize: 11.5),
        ),
        const SizedBox(height: 6),
        Wrap(
          spacing: 8,
          children: [
            ChoiceChip(
              label: const Text('硬件解码（推荐）'),
              selected: _preferHwdec,
              onSelected: (_) => unawaited(_toggleHwdec(true)),
            ),
            ChoiceChip(
              label: const Text('软件解码（兼容）'),
              selected: !_preferHwdec,
              onSelected: (_) => unawaited(_toggleHwdec(false)),
            ),
          ],
        ),
        const SizedBox(height: 14),
        const Text(
          '音轨',
          style: TextStyle(color: Colors.white60, fontSize: 11.5),
        ),
        if (audioTracks.isEmpty)
          const Padding(
            padding: EdgeInsets.symmetric(vertical: 8),
            child: Text(
              '当前媒体使用默认音轨',
              style: TextStyle(color: Colors.white54, fontSize: 12.5),
            ),
          )
        else
          ...audioTracks.map((t) {
            final selected = _activeTrack.audio.id == t.id;
            return ListTile(
              dense: true,
              contentPadding: EdgeInsets.zero,
              title: Text(
                trackLabel(t.id, t.title, t.language, t.codec),
                style: TextStyle(
                  color: selected ? tokens.accent : Colors.white,
                  fontSize: 13,
                ),
              ),
              trailing: selected
                  ? Icon(Icons.check_rounded, color: tokens.accent, size: 18)
                  : null,
              onTap: () {
                unawaited(_player?.setAudioTrack(t));
                _closePanel();
                _flashHud('已切换音轨', icon: Icons.audiotrack_rounded);
              },
            );
          }),
        const SizedBox(height: 10),
        const Text(
          '字幕',
          style: TextStyle(color: Colors.white60, fontSize: 11.5),
        ),
        if (subtitleTracks.length <= 1)
          const Padding(
            padding: EdgeInsets.symmetric(vertical: 8),
            child: Text(
              '当前视频无内嵌字幕',
              style: TextStyle(color: Colors.white54, fontSize: 12.5),
            ),
          )
        else
          ...subtitleTracks.map((t) {
            final selected = _activeTrack.subtitle.id == t.id;
            return ListTile(
              dense: true,
              contentPadding: EdgeInsets.zero,
              title: Text(
                trackLabel(t.id, t.title, t.language, t.codec),
                style: TextStyle(
                  color: selected ? tokens.accent : Colors.white,
                  fontSize: 13,
                ),
              ),
              trailing: selected
                  ? Icon(Icons.check_rounded, color: tokens.accent, size: 18)
                  : null,
              onTap: () {
                unawaited(_player?.setSubtitleTrack(t));
                _closePanel();
                _flashHud(
                  t.id == 'no' ? '已关闭字幕' : '已切换字幕',
                  icon: Icons.subtitles_rounded,
                );
              },
            );
          }),
      ],
    );

    return isRightDrawer
        ? SafeArea(left: false, child: body)
        : SafeArea(top: false, child: body);
  }

  Widget _buildFrostedDrawer({
    required double width,
    required Widget child,
    GestureDragEndCallback? onHorizontalDragEnd,
  }) {
    return SizedBox(
      width: width,
      height: double.infinity,
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onHorizontalDragEnd: onHorizontalDragEnd,
        child: ClipRect(
          child: BackdropFilter(
            filter: ImageFilter.blur(sigmaX: 18, sigmaY: 18),
            child: DecoratedBox(
              decoration: BoxDecoration(
                color: const Color(0xBD09101A),
                border: Border(
                  left: BorderSide(
                    color: Colors.white.withValues(alpha: 0.12),
                    width: 0.6,
                  ),
                ),
              ),
              child: child,
            ),
          ),
        ),
      ),
    );
  }

  Widget _buildFrostedBottomSheet({
    required double height,
    required Widget child,
  }) {
    return SizedBox(
      width: double.infinity,
      height: height,
      child: ClipRRect(
        borderRadius: const BorderRadius.vertical(top: Radius.circular(20)),
        child: BackdropFilter(
          filter: ImageFilter.blur(sigmaX: 18, sigmaY: 18),
          child: DecoratedBox(
            decoration: BoxDecoration(
              color: const Color(0xCC0B111A),
              borderRadius: const BorderRadius.vertical(
                top: Radius.circular(20),
              ),
              border: Border(
                top: BorderSide(color: Colors.white.withValues(alpha: 0.12)),
              ),
            ),
            child: child,
          ),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final size = MediaQuery.sizeOf(context);
    final isLandscape = _isLandscapeLayout;
    final useOverlayLayout = isLandscape || _isVerticalVideo;

    return PopScope(
      canPop: false,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop) _handlePop();
      },
      child: Scaffold(
        backgroundColor: useOverlayLayout ? Colors.black : tokens.canvas,
        body: useOverlayLayout
            ? _buildOverlayScaffold(size, isLandscape: isLandscape)
            : _buildPortraitSplitScaffold(size, tokens),
      ),
    );
  }

  /// 竖屏 + 横向视频：顶部沉浸播放区 + 下方常驻选集面板。
  Widget _buildPortraitSplitScaffold(Size size, AppTokens tokens) {
    final clampedAr = _lastAspectRatio.clamp(4 / 3, 16 / 9);
    final stageH = math.min(size.width / clampedAr, size.height * 0.42);
    final extBadge = extractFileExtBadge(_currentEntry.name);
    final showSpeed = _activePanel == _PlayerPanel.speed;
    final showTracks = _activePanel == _PlayerPanel.tracks;

    return Stack(
      children: [
        Column(
          children: [
            Container(
              color: Colors.black,
              child: SafeArea(
                bottom: false,
                child: SizedBox(
                  width: double.infinity,
                  height: stageH,
                  child: _buildVideoStage(isOverlayLayout: false),
                ),
              ),
            ),
            Container(
              width: double.infinity,
              padding: const EdgeInsets.fromLTRB(
                AppSpacing.m,
                AppSpacing.m,
                AppSpacing.m,
                AppSpacing.xs,
              ),
              decoration: BoxDecoration(
                color: tokens.panel,
                border: Border(
                  bottom: BorderSide(color: tokens.borderHairline),
                ),
              ),
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Expanded(
                    child: Text(
                      stripFileExtension(_currentEntry.name),
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(
                        color: tokens.textPrimary,
                        fontSize: 15,
                        fontWeight: FontWeight.w600,
                        height: 1.3,
                      ),
                    ),
                  ),
                  const SizedBox(width: AppSpacing.s),
                  Container(
                    margin: const EdgeInsets.only(top: 2),
                    padding: const EdgeInsets.symmetric(
                      horizontal: 6,
                      vertical: 2,
                    ),
                    decoration: BoxDecoration(
                      color: const Color(0xFF18293D),
                      borderRadius: BorderRadius.circular(5),
                    ),
                    child: Text(
                      extBadge,
                      style: const TextStyle(
                        fontSize: 10,
                        fontWeight: FontWeight.w600,
                        color: Color(0xFF7DD3FC),
                      ),
                    ),
                  ),
                ],
              ),
            ),
            Expanded(
              child: SafeArea(
                top: false,
                child: _buildEpisodePanel(
                  isCompactDrawer: false,
                  scrollController: _portraitListCtrl,
                ),
              ),
            ),
          ],
        ),
        Positioned.fill(
          child: IgnorePointer(
            ignoring: !showSpeed && !showTracks,
            child: GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: _closePanel,
              child: AnimatedOpacity(
                opacity: (showSpeed || showTracks) ? 1.0 : 0.0,
                duration: const Duration(milliseconds: 200),
                child: const ColoredBox(color: Colors.black54),
              ),
            ),
          ),
        ),
        Positioned.fill(
          child: ClipRect(
            child: Align(
              alignment: Alignment.bottomCenter,
              child: IgnorePointer(
                ignoring: !showSpeed,
                child: ExcludeSemantics(
                  excluding: !showSpeed,
                  child: AnimatedSlide(
                    offset: showSpeed ? Offset.zero : const Offset(0, 1),
                    duration: const Duration(milliseconds: 220),
                    curve: Curves.easeOutCubic,
                    child: _buildPortraitSpeedGridSheet(context),
                  ),
                ),
              ),
            ),
          ),
        ),
        Positioned.fill(
          child: ClipRect(
            child: Align(
              alignment: Alignment.bottomCenter,
              child: IgnorePointer(
                ignoring: !showTracks,
                child: ExcludeSemantics(
                  excluding: !showTracks,
                  child: AnimatedSlide(
                    offset: showTracks ? Offset.zero : const Offset(0, 1),
                    duration: const Duration(milliseconds: 240),
                    curve: Curves.easeOutCubic,
                    child: _buildFrostedBottomSheet(
                      height: size.height * 0.56,
                      child: _buildTracksPanelContent(isRightDrawer: false),
                    ),
                  ),
                ),
              ),
            ),
          ),
        ),
      ],
    );
  }

  /// 横屏全屏 & 竖屏竖向视频：纯黑全屏 + 毛玻璃侧滑抽屉/底部面板。
  Widget _buildOverlayScaffold(Size size, {required bool isLandscape}) {
    final drawerWidth = (size.width * 0.40).clamp(300.0, 360.0);
    final sheetHeight = size.height * 0.56;
    final showEpisodes = _activePanel == _PlayerPanel.episodes;
    final showSpeed = _activePanel == _PlayerPanel.speed;
    final showTracks = _activePanel == _PlayerPanel.tracks;
    final hasAnyPanel = showEpisodes || showSpeed || showTracks;

    return Stack(
      children: [
        Positioned.fill(child: _buildVideoStage(isOverlayLayout: true)),
        if (hasAnyPanel)
          Positioned.fill(
            child: GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: _closePanel,
              onHorizontalDragStart: (_) {},
              onVerticalDragStart: (_) {},
              child: Container(
                color: Colors.black.withValues(
                  alpha: isLandscape ? 0.22 : 0.34,
                ),
              ),
            ),
          ),
        if (isLandscape) ...[
          Positioned.fill(
            child: ClipRect(
              child: Align(
                alignment: Alignment.centerRight,
                child: IgnorePointer(
                  ignoring: !showEpisodes,
                  child: ExcludeSemantics(
                    excluding: !showEpisodes,
                    child: AnimatedSlide(
                      offset: showEpisodes ? Offset.zero : const Offset(1, 0),
                      duration: const Duration(milliseconds: 240),
                      curve: Curves.easeOutCubic,
                      child: _buildFrostedDrawer(
                        width: drawerWidth,
                        onHorizontalDragEnd: (details) {
                          if ((details.primaryVelocity ?? 0) > 220) {
                            _closePanel();
                          }
                        },
                        child: SafeArea(
                          left: false,
                          child: _buildEpisodePanel(
                            isCompactDrawer: true,
                            scrollController: _drawerListCtrl,
                            onClose: _closePanel,
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
          Positioned.fill(
            child: ClipRect(
              child: Align(
                alignment: Alignment.centerRight,
                child: IgnorePointer(
                  ignoring: !showSpeed,
                  child: ExcludeSemantics(
                    excluding: !showSpeed,
                    child: AnimatedSlide(
                      offset: showSpeed ? Offset.zero : const Offset(1, 0),
                      duration: const Duration(milliseconds: 220),
                      curve: Curves.easeOutCubic,
                      child: _buildFrostedDrawer(
                        width: 240,
                        child: _buildSpeedOverlay(context, isRightDrawer: true),
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
          Positioned.fill(
            child: ClipRect(
              child: Align(
                alignment: Alignment.centerRight,
                child: IgnorePointer(
                  ignoring: !showTracks,
                  child: ExcludeSemantics(
                    excluding: !showTracks,
                    child: AnimatedSlide(
                      offset: showTracks ? Offset.zero : const Offset(1, 0),
                      duration: const Duration(milliseconds: 240),
                      curve: Curves.easeOutCubic,
                      child: _buildFrostedDrawer(
                        width: 290,
                        child: _buildTracksPanelContent(isRightDrawer: true),
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
        ] else ...[
          Positioned.fill(
            child: ClipRect(
              child: Align(
                alignment: Alignment.bottomCenter,
                child: IgnorePointer(
                  ignoring: !showEpisodes,
                  child: ExcludeSemantics(
                    excluding: !showEpisodes,
                    child: AnimatedSlide(
                      offset: showEpisodes ? Offset.zero : const Offset(0, 1),
                      duration: const Duration(milliseconds: 240),
                      curve: Curves.easeOutCubic,
                      child: _buildFrostedBottomSheet(
                        height: sheetHeight,
                        child: SafeArea(
                          top: false,
                          child: Column(
                            children: [
                              Container(
                                margin: const EdgeInsets.only(
                                  top: 8,
                                  bottom: 2,
                                ),
                                width: 36,
                                height: 4,
                                decoration: BoxDecoration(
                                  color: Colors.white24,
                                  borderRadius: BorderRadius.circular(2),
                                ),
                              ),
                              Expanded(
                                child: _buildEpisodePanel(
                                  isCompactDrawer: true,
                                  scrollController: _drawerListCtrl,
                                  onClose: _closePanel,
                                ),
                              ),
                            ],
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
          Positioned.fill(
            child: ClipRect(
              child: Align(
                alignment: Alignment.bottomCenter,
                child: IgnorePointer(
                  ignoring: !showSpeed,
                  child: ExcludeSemantics(
                    excluding: !showSpeed,
                    child: AnimatedSlide(
                      offset: showSpeed ? Offset.zero : const Offset(0, 1),
                      duration: const Duration(milliseconds: 220),
                      curve: Curves.easeOutCubic,
                      child: _buildPortraitSpeedGridSheet(context),
                    ),
                  ),
                ),
              ),
            ),
          ),
          Positioned.fill(
            child: ClipRect(
              child: Align(
                alignment: Alignment.bottomCenter,
                child: IgnorePointer(
                  ignoring: !showTracks,
                  child: ExcludeSemantics(
                    excluding: !showTracks,
                    child: AnimatedSlide(
                      offset: showTracks ? Offset.zero : const Offset(0, 1),
                      duration: const Duration(milliseconds: 240),
                      curve: Curves.easeOutCubic,
                      child: _buildFrostedBottomSheet(
                        height: sheetHeight,
                        child: _buildTracksPanelContent(isRightDrawer: false),
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
        ],
      ],
    );
  }
}
