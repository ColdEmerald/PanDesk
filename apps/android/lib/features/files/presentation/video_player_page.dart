import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:video_player/video_player.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../src/rust/api.dart' as rust_api;
import '../../../src/rust/dto.dart';
import 'video_player/auto_next_banner.dart';
import 'video_player/episode_panel_content.dart';
import 'video_player/episode_sorter.dart';

/// PanDesk Android 官方级内置视频播放器（直连 LocalStreamProxy + 横竖屏自适应选集系统/倍速/手势/全屏/锁屏/连播/外置兜底）。
class VideoPlayerPage extends StatefulWidget {
  const VideoPlayerPage({
    super.key,
    required this.playlist,
    required this.initialIndex,
    required this.controller,
  });

  final List<FileEntryDto> playlist;
  final int initialIndex;
  final AppController controller;

  @override
  State<VideoPlayerPage> createState() => _VideoPlayerPageState();
}

enum _DragMode { none, seek, brightness, volume }

enum _PlayerPanel { none, episodes, speed }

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
  String _searchQuery = '';
  bool _showSearchBar = false;
  _PlayerPanel _activePanel = _PlayerPanel.none;

  VideoPlayerController? _videoCtrl;
  String? _streamToken;
  String? _streamUrl;
  String? _mimeType;

  bool _loading = true;
  String? _error;
  bool _retriedOnce = false;
  bool _completionHandled = false;

  // 低频状态缓存：避免在 _onVideoTick 中每帧调用整树 setState
  bool _lastIsPlaying = false;
  bool _lastHasError = false;
  double _lastAspectRatio = 16 / 9;

  bool _showControls = true;
  bool _isLocked = false;
  bool _isFullscreen = false;
  double _playbackSpeed = 1.0;
  bool _speedBoosting = false;

  _DragMode _dragMode = _DragMode.none;
  double _dragStartCoord = 0;
  double _dragStartValue = 0;
  Duration _dragPreviewPos = Duration.zero;
  double _brightness = 0.5;
  double _volume = 0.5;
  String? _osdText;
  Timer? _hideTimer;
  Timer? _osdTimer;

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
    unawaited(_initDeviceValues());
    unawaited(_openByPath(_currentPath));
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _scrollToCurrentEpisode(animate: false);
    });
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.inactive ||
        state == AppLifecycleState.paused) {
      _videoCtrl?.pause();
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _hideTimer?.cancel();
    _osdTimer?.cancel();
    _autoNextTimer?.cancel();
    _portraitListCtrl.dispose();
    _drawerListCtrl.dispose();
    _searchCtrl.dispose();
    _searchFocusNode.dispose();
    unawaited(_releaseCurrentStream());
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

  Future<void> _initDeviceValues() async {
    try {
      final b = await _deviceChannel.invokeMethod<double>('getBrightness');
      final v = await _deviceChannel.invokeMethod<double>('getVolume');
      if (!mounted) return;
      _brightness = b ?? 0.5;
      _volume = v ?? 0.5;
    } catch (_) {}
  }

  Future<void> _releaseCurrentStream() async {
    final ctrl = _videoCtrl;
    _videoCtrl = null;
    if (ctrl != null) {
      ctrl.removeListener(_onVideoTick);
      await ctrl.pause();
      await ctrl.dispose();
    }
    final tok = _streamToken;
    _streamToken = null;
    if (tok != null) {
      unawaited(rust_api.revokeMediaStream(token: tok).catchError((_) {}));
    }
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

  Future<void> _openByPath(String path, {bool isRetry = false}) async {
    _cancelAutoNext(notify: false);
    setState(() {
      _currentPath = path;
      _loading = true;
      _error = null;
      if (!isRetry) _retriedOnce = false;
      _completionHandled = false;
      _lastHasError = false;
      _pendingNextEpisode = null;
      _autoNextCountdown = 0;
      _showControls = true;
    });
    await _releaseCurrentStream();
    final entry = _currentEntry;
    try {
      final stream = await rust_api.registerMediaStream(
        remotePath: entry.path,
        fileName: entry.name,
      );
      if (!mounted) {
        unawaited(rust_api.revokeMediaStream(token: stream.token));
        return;
      }
      _streamToken = stream.token;
      _streamUrl = stream.streamUrl;
      _mimeType = stream.mimeType;

      final ctrl = VideoPlayerController.networkUrl(
        Uri.parse(stream.streamUrl),
        videoPlayerOptions: VideoPlayerOptions(mixWithOthers: false),
      );
      _videoCtrl = ctrl;
      await ctrl.initialize();
      if (!mounted || _videoCtrl != ctrl) {
        await ctrl.dispose();
        return;
      }
      final ar = ctrl.value.aspectRatio;
      _lastAspectRatio = (ar > 0 && ar.isFinite) ? ar : (16 / 9);
      await ctrl.setLooping(_playMode == EpisodePlayMode.singleLoop);
      await ctrl.setPlaybackSpeed(_playbackSpeed);
      await ctrl.play();
      _lastIsPlaying = ctrl.value.isPlaying;
      ctrl.addListener(_onVideoTick);
      setState(() => _loading = false);
      _scheduleHide();
      WidgetsBinding.instance.addPostFrameCallback((_) {
        _scrollToCurrentEpisode(animate: true);
      });
    } catch (err) {
      if (!mounted) return;
      if (!_retriedOnce) {
        _retriedOnce = true;
        unawaited(_openByPath(path, isRetry: true));
        return;
      }
      setState(() {
        _loading = false;
        _error = '播放失败：$err';
      });
    }
  }

  void _onVideoTick() {
    if (!mounted) return;
    final ctrl = _videoCtrl;
    if (ctrl == null) return;
    final val = ctrl.value;
    var needsRebuild = false;

    if (val.hasError && !_lastHasError) {
      _lastHasError = true;
      _error = '当前视频编码暂不被内核支持：${val.errorDescription ?? '未知错误'}';
      needsRebuild = true;
    }

    if (val.isPlaying != _lastIsPlaying) {
      _lastIsPlaying = val.isPlaying;
      needsRebuild = true;
      if (val.isPlaying) {
        _completionHandled = false;
      }
    }

    if (val.isInitialized && val.aspectRatio > 0 && val.aspectRatio.isFinite) {
      if ((val.aspectRatio - _lastAspectRatio).abs() > 0.02) {
        _lastAspectRatio = val.aspectRatio;
        needsRebuild = true;
      }
    }

    // 严格播完判定，避免暂停/拖拽误触发自动连播
    final dur = val.duration;
    final pos = val.position;
    if (dur > Duration.zero &&
        pos >= dur - const Duration(milliseconds: 350) &&
        !val.isPlaying &&
        _dragMode == _DragMode.none &&
        !val.hasError &&
        !_completionHandled) {
      _completionHandled = true;
      _watchedPaths.add(_currentPath);
      _handleEpisodeCompleted();
      needsRebuild = true;
    }

    if (needsRebuild) {
      setState(() {});
    }
  }

  FileEntryDto? _findNextEpisode() {
    final ordered = _orderedBase;
    final idx = ordered.indexWhere((e) => e.path == _currentPath);
    if (idx < 0 || idx + 1 >= ordered.length) return null;
    return ordered[idx + 1];
  }

  void _handleEpisodeCompleted() {
    if (_playMode == EpisodePlayMode.singleLoop) {
      return;
    }
    if (_playMode == EpisodePlayMode.pauseOnEnd) {
      _showControls = true;
      _hideTimer?.cancel();
      return;
    }
    final next = _findNextEpisode();
    if (next == null) {
      _showControls = true;
      _hideTimer?.cancel();
      _flashOsd('已播放至最后一集');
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
    if (_videoCtrl?.value.isPlaying != true) return;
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

  void _flashOsd(String text) {
    _osdTimer?.cancel();
    setState(() => _osdText = text);
    _osdTimer = Timer(const Duration(milliseconds: 950), () {
      if (mounted) setState(() => _osdText = null);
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
    await _videoCtrl?.setPlaybackSpeed(speed);
    if (!mounted) return;
    HapticFeedback.selectionClick();
    _closePanel();
    _flashOsd('倍速 ${speed}x');
  }

  void _cyclePlayMode() {
    final next = _playMode.next;
    setState(() => _playMode = next);
    unawaited(_videoCtrl?.setLooping(next == EpisodePlayMode.singleLoop));
    if (next != EpisodePlayMode.sequential) {
      _cancelAutoNext();
    }
    HapticFeedback.selectionClick();
    _flashOsd('播放模式：${next.label}');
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
      await _videoCtrl?.pause();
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
      _flashOsd('请先点击左侧锁屏图标解锁');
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
      isPlaying: _lastIsPlaying,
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
        if (isCompactDrawer) {
          _closePanel();
        }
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
    final ctrl = _videoCtrl;
    final val = ctrl?.value;
    final hasControls = _showControls && !_isLocked;
    final nextEp = _findNextEpisode();
    final activeNum = _displayIndexByPath[_currentPath] ?? 1;

    return LayoutBuilder(
      builder: (ctx, box) => GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: () {
          if (_activePanel != _PlayerPanel.none) {
            _closePanel();
            return;
          }
          setState(() => _showControls = !_showControls);
          if (_showControls) _scheduleHide();
        },
        onDoubleTap:
            _isLocked || ctrl == null || _activePanel != _PlayerPanel.none
            ? null
            : () {
                final playing = ctrl.value.isPlaying;
                if (playing) {
                  unawaited(ctrl.pause());
                  _flashOsd('已暂停');
                } else {
                  unawaited(ctrl.play());
                  _flashOsd('继续播放');
                }
                _scheduleHide();
              },
        onLongPressStart:
            _isLocked || ctrl == null || _activePanel != _PlayerPanel.none
            ? null
            : (details) {
                if (details.localPosition.dx >= box.maxWidth * 0.5) {
                  HapticFeedback.lightImpact();
                  setState(() => _speedBoosting = true);
                  unawaited(ctrl.setPlaybackSpeed(2.0));
                }
              },
        onLongPressEnd: (_) {
          if (_speedBoosting) {
            setState(() => _speedBoosting = false);
            unawaited(_videoCtrl?.setPlaybackSpeed(_playbackSpeed));
            _scheduleHide();
          }
        },
        onHorizontalDragStart:
            _isLocked ||
                ctrl == null ||
                _activePanel != _PlayerPanel.none ||
                ctrl.value.duration <= Duration.zero
            ? null
            : (details) {
                _cancelAutoNext();
                _dragMode = _DragMode.seek;
                _dragStartCoord = details.localPosition.dx;
                _dragPreviewPos = ctrl.value.position;
                _hideTimer?.cancel();
              },
        onHorizontalDragUpdate:
            _isLocked || ctrl == null || _activePanel != _PlayerPanel.none
            ? null
            : (details) {
                if (_dragMode != _DragMode.seek) return;
                final dur = ctrl.value.duration;
                final dx = details.localPosition.dx - _dragStartCoord;
                final spanSecs = (dur.inSeconds * 0.25).clamp(60, 180);
                final deltaMs = ((dx / box.maxWidth) * spanSecs * 1000).round();
                final targetMs = (ctrl.value.position.inMilliseconds + deltaMs)
                    .clamp(0, dur.inMilliseconds);
                setState(() {
                  _dragPreviewPos = Duration(milliseconds: targetMs);
                  _osdText =
                      '${_fmtDuration(_dragPreviewPos)} / ${_fmtDuration(dur)}';
                });
              },
        onHorizontalDragEnd: (_) {
          if (_dragMode != _DragMode.seek) return;
          final target = _dragPreviewPos;
          _dragMode = _DragMode.none;
          _completionHandled = false;
          unawaited(_videoCtrl?.seekTo(target));
          _flashOsd('已跳转至 ${_fmtDuration(target)}');
          _scheduleHide();
        },
        onVerticalDragStart: _isLocked || _activePanel != _PlayerPanel.none
            ? null
            : (details) {
                final y = details.localPosition.dy;
                if (y < 36 || y > box.maxHeight - 36) return;
                if (details.localPosition.dx < box.maxWidth * 0.5) {
                  _dragMode = _DragMode.brightness;
                  _dragStartValue = _brightness;
                } else {
                  _dragMode = _DragMode.volume;
                  _dragStartValue = _volume;
                }
                _dragStartCoord = y;
              },
        onVerticalDragUpdate: _isLocked || _activePanel != _PlayerPanel.none
            ? null
            : (details) {
                if (_dragMode != _DragMode.brightness &&
                    _dragMode != _DragMode.volume) {
                  return;
                }
                final delta =
                    (_dragStartCoord - details.localPosition.dy) /
                    (box.maxHeight * 0.7);
                final next = (_dragStartValue + delta).clamp(0.0, 1.0);
                if (_dragMode == _DragMode.brightness) {
                  _brightness = next;
                  unawaited(
                    _deviceChannel.invokeMethod<void>(
                      'setBrightness',
                      <String, dynamic>{'value': next.clamp(0.01, 1.0)},
                    ),
                  );
                  setState(() => _osdText = '亮度 ${(next * 100).round()}%');
                } else {
                  _volume = next;
                  unawaited(
                    _deviceChannel.invokeMethod<void>(
                      'setVolume',
                      <String, dynamic>{'value': next},
                    ),
                  );
                  setState(() => _osdText = '音量 ${(next * 100).round()}%');
                }
              },
        onVerticalDragEnd: (_) {
          if (_dragMode == _DragMode.brightness ||
              _dragMode == _DragMode.volume) {
            _dragMode = _DragMode.none;
            _osdTimer?.cancel();
            _osdTimer = Timer(const Duration(milliseconds: 600), () {
              if (mounted) setState(() => _osdText = null);
            });
          }
        },
        child: Container(
          color: Colors.black,
          child: Stack(
            alignment: Alignment.center,
            children: [
              if (ctrl != null && val != null && val.isInitialized)
                Center(
                  child: AspectRatio(
                    aspectRatio: _lastAspectRatio,
                    child: VideoPlayer(ctrl),
                  ),
                ),
              if (_loading)
                const Center(
                  child: CircularProgressIndicator(color: Colors.white),
                ),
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
              if (_speedBoosting)
                Positioned(
                  top: isOverlayLayout ? 60 : 12,
                  child: Container(
                    padding: const EdgeInsets.symmetric(
                      horizontal: AppSpacing.m,
                      vertical: AppSpacing.xs,
                    ),
                    decoration: BoxDecoration(
                      color: Colors.black.withValues(alpha: 0.72),
                      borderRadius: AppRadius.borderPill,
                    ),
                    child: const Text(
                      '▶▶ 2.0x 倍速播放中',
                      style: TextStyle(
                        color: Colors.white,
                        fontSize: 12.5,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                  ),
                ),
              if (_osdText != null)
                Container(
                  padding: const EdgeInsets.symmetric(
                    horizontal: AppSpacing.l,
                    vertical: AppSpacing.s,
                  ),
                  decoration: BoxDecoration(
                    color: Colors.black.withValues(alpha: 0.76),
                    borderRadius: AppRadius.borderM,
                  ),
                  child: Text(
                    _osdText!,
                    style: const TextStyle(
                      color: Colors.white,
                      fontSize: 14.5,
                      fontWeight: FontWeight.w600,
                    ).tabular,
                  ),
                ),
              if (_showControls)
                Positioned(
                  left: AppSpacing.s,
                  child: IconButton.filledTonal(
                    tooltip: _isLocked ? '解锁屏幕' : '锁定屏幕防误触',
                    style: IconButton.styleFrom(
                      backgroundColor: Colors.black54,
                      foregroundColor: Colors.white,
                    ),
                    icon: Icon(
                      _isLocked ? Icons.lock_rounded : Icons.lock_open_rounded,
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
                      _flashOsd(_isLocked ? '已锁屏' : '已解锁');
                      _scheduleHide();
                    },
                  ),
                ),
              if (hasControls)
                Positioned(
                  top: 0,
                  left: 0,
                  right: 0,
                  child: DecoratedBox(
                    decoration: BoxDecoration(
                      gradient: LinearGradient(
                        begin: Alignment.topCenter,
                        end: Alignment.bottomCenter,
                        colors: <Color>[
                          Colors.black.withValues(alpha: 0.78),
                          Colors.transparent,
                        ],
                      ),
                    ),
                    child: SafeArea(
                      top: isOverlayLayout,
                      bottom: false,
                      child: Row(
                        children: [
                          IconButton(
                            icon: const Icon(
                              Icons.arrow_back_rounded,
                              color: Colors.white,
                            ),
                            onPressed: _handlePop,
                          ),
                          Expanded(
                            child: Text(
                              stripFileExtension(_currentEntry.name),
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: const TextStyle(
                                color: Colors.white,
                                fontSize: 14.5,
                                fontWeight: FontWeight.w600,
                              ),
                            ),
                          ),
                          if (isOverlayLayout && _hasMultipleEpisodes)
                            TextButton.icon(
                              onPressed: () =>
                                  _openPanel(_PlayerPanel.episodes),
                              icon: const Icon(
                                Icons.video_library_rounded,
                                size: 17,
                                color: Colors.white,
                              ),
                              label: Text(
                                '选集 ($activeNum/${_baseEpisodes.length})',
                                style: const TextStyle(
                                  color: Colors.white,
                                  fontSize: 13,
                                ).tabular,
                              ),
                            ),
                          IconButton(
                            tooltip: '使用外部播放器打开',
                            icon: const Icon(
                              Icons.open_in_new_rounded,
                              color: Colors.white,
                              size: 20,
                            ),
                            onPressed: _openExternal,
                          ),
                        ],
                      ),
                    ),
                  ),
                ),
              if (_pendingNextEpisode != null && !_isLocked)
                Positioned(
                  left: AppSpacing.m,
                  right: AppSpacing.m,
                  bottom: isOverlayLayout ? 88 : 66,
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
              if (hasControls)
                Positioned(
                  bottom: 0,
                  left: 0,
                  right: 0,
                  child: DecoratedBox(
                    decoration: BoxDecoration(
                      gradient: LinearGradient(
                        begin: Alignment.bottomCenter,
                        end: Alignment.topCenter,
                        colors: <Color>[
                          Colors.black.withValues(alpha: 0.85),
                          Colors.transparent,
                        ],
                      ),
                    ),
                    child: SafeArea(
                      top: false,
                      bottom: isOverlayLayout,
                      child: Padding(
                        padding: EdgeInsets.fromLTRB(
                          AppSpacing.xs,
                          AppSpacing.s,
                          AppSpacing.xs,
                          isOverlayLayout ? AppSpacing.s : 2,
                        ),
                        child: ctrl == null
                            ? _buildControlsRow(
                                ctrl: null,
                                isPlaying: false,
                                pos: Duration.zero,
                                dur: Duration.zero,
                                nextEp: nextEp,
                                tokens: tokens,
                              )
                            : ValueListenableBuilder<VideoPlayerValue>(
                                valueListenable: ctrl,
                                builder: (_, liveVal, _) {
                                  final dur = liveVal.duration;
                                  final pos = _dragMode == _DragMode.seek
                                      ? _dragPreviewPos
                                      : liveVal.position;
                                  return Column(
                                    mainAxisSize: MainAxisSize.min,
                                    children: [
                                      if (dur > Duration.zero)
                                        SliderTheme(
                                          data: SliderTheme.of(context).copyWith(
                                            trackHeight: 2.8,
                                            thumbShape:
                                                const RoundSliderThumbShape(
                                                  enabledThumbRadius: 5.5,
                                                ),
                                            overlayShape:
                                                const RoundSliderOverlayShape(
                                                  overlayRadius: 12,
                                                ),
                                            activeTrackColor: tokens.accent,
                                            inactiveTrackColor: Colors.white24,
                                            thumbColor: Colors.white,
                                          ),
                                          child: Slider(
                                            value: pos.inMilliseconds
                                                .clamp(0, dur.inMilliseconds)
                                                .toDouble(),
                                            max: dur.inMilliseconds.toDouble(),
                                            onChanged: (v) {
                                              _cancelAutoNext();
                                              _hideTimer?.cancel();
                                              setState(() {
                                                _dragMode = _DragMode.seek;
                                                _dragPreviewPos = Duration(
                                                  milliseconds: v.round(),
                                                );
                                              });
                                            },
                                            onChangeEnd: (v) {
                                              _dragMode = _DragMode.none;
                                              _completionHandled = false;
                                              unawaited(
                                                ctrl.seekTo(
                                                  Duration(
                                                    milliseconds: v.round(),
                                                  ),
                                                ),
                                              );
                                              _scheduleHide();
                                            },
                                          ),
                                        ),
                                      _buildControlsRow(
                                        ctrl: ctrl,
                                        isPlaying: liveVal.isPlaying,
                                        pos: pos,
                                        dur: dur,
                                        nextEp: nextEp,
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
            ],
          ),
        ),
      ),
    );
  }

  Widget _buildControlsRow({
    required VideoPlayerController? ctrl,
    required bool isPlaying,
    required Duration pos,
    required Duration dur,
    required FileEntryDto? nextEp,
    required AppTokens tokens,
  }) {
    return Row(
      children: [
        IconButton(
          visualDensity: VisualDensity.compact,
          icon: Icon(
            isPlaying ? Icons.pause_rounded : Icons.play_arrow_rounded,
            color: Colors.white,
            size: 26,
          ),
          onPressed: ctrl == null
              ? null
              : () {
                  _cancelAutoNext();
                  if (isPlaying) {
                    unawaited(ctrl.pause());
                  } else {
                    unawaited(ctrl.play());
                  }
                  _scheduleHide();
                },
        ),
        if (nextEp != null)
          IconButton(
            visualDensity: VisualDensity.compact,
            tooltip: '下一集',
            icon: const Icon(
              Icons.skip_next_rounded,
              color: Colors.white,
              size: 22,
            ),
            onPressed: () => unawaited(_openByPath(nextEp.path)),
          ),
        Text(
          '${_fmtDuration(pos)} / ${_fmtDuration(dur)}',
          style: const TextStyle(color: Colors.white70, fontSize: 11.5).tabular,
        ),
        const Spacer(),
        TextButton(
          style: TextButton.styleFrom(
            visualDensity: VisualDensity.compact,
            padding: const EdgeInsets.symmetric(horizontal: 8),
          ),
          onPressed: () => _openPanel(_PlayerPanel.speed),
          child: Text(
            '${_playbackSpeed}x',
            style: TextStyle(
              color: _activePanel == _PlayerPanel.speed
                  ? tokens.accent
                  : Colors.white,
              fontWeight: FontWeight.w600,
              fontSize: 12.5,
            ).tabular,
          ),
        ),
        IconButton(
          visualDensity: VisualDensity.compact,
          tooltip: _isFullscreen ? '退出全屏' : '横屏全屏',
          icon: Icon(
            _isFullscreen
                ? Icons.fullscreen_exit_rounded
                : Icons.fullscreen_rounded,
            color: Colors.white,
          ),
          onPressed: _toggleFullscreen,
        ),
      ],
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

    if (isRightDrawer) {
      return SafeArea(left: false, child: list);
    }
    return SafeArea(top: false, child: list);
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

  /// 竖屏 + 横向视频（16:9 / 4:3）：顶部沉浸播放区 + 下方常驻 Deep Pool 选集面板。
  Widget _buildPortraitSplitScaffold(Size size, AppTokens tokens) {
    final clampedAr = _lastAspectRatio.clamp(4 / 3, 16 / 9);
    final stageH = math.min(size.width / clampedAr, size.height * 0.42);
    final extBadge = extractFileExtBadge(_currentEntry.name);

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
        if (_activePanel == _PlayerPanel.speed) ...[
          Positioned.fill(
            child: GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: _closePanel,
              child: Container(color: Colors.black54),
            ),
          ),
          Positioned(
            left: 0,
            right: 0,
            bottom: 0,
            child: Material(
              color: const Color(0xF50D1520),
              borderRadius: const BorderRadius.vertical(
                top: Radius.circular(20),
              ),
              child: _buildSpeedOverlay(context, isRightDrawer: false),
            ),
          ),
        ],
      ],
    );
  }

  /// 横屏全屏 & 竖屏 9:16 竖向视频：纯黑全屏 + 分层遮罩与滑入抽屉（绝不打断播放、绝不穿透手势）。
  Widget _buildOverlayScaffold(Size size, {required bool isLandscape}) {
    final drawerWidth = (size.width * 0.40).clamp(320.0, 380.0);
    final sheetHeight = size.height * 0.56;
    final showEpisodes = _activePanel == _PlayerPanel.episodes;
    final showSpeed = _activePanel == _PlayerPanel.speed;

    return Stack(
      children: [
        Positioned.fill(child: _buildVideoStage(isOverlayLayout: true)),
        if (showEpisodes || showSpeed)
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
          AnimatedPositioned(
            duration: const Duration(milliseconds: 240),
            curve: Curves.easeOutCubic,
            top: 0,
            bottom: 0,
            right: showEpisodes ? 0 : -drawerWidth - 8,
            width: drawerWidth,
            child: GestureDetector(
              behavior: HitTestBehavior.opaque,
              onHorizontalDragEnd: (details) {
                if ((details.primaryVelocity ?? 0) > 220) {
                  _closePanel();
                }
              },
              child: DecoratedBox(
                decoration: BoxDecoration(
                  gradient: const LinearGradient(
                    begin: Alignment.centerLeft,
                    end: Alignment.centerRight,
                    colors: <Color>[Color(0xE009111C), Color(0xF6080E17)],
                  ),
                  border: Border(
                    left: BorderSide(
                      color: const Color(0xFF7DD3FC).withValues(alpha: 0.16),
                    ),
                  ),
                ),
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
          AnimatedPositioned(
            duration: const Duration(milliseconds: 220),
            curve: Curves.easeOutCubic,
            top: 0,
            bottom: 0,
            right: showSpeed ? 0 : -240,
            width: 220,
            child: DecoratedBox(
              decoration: BoxDecoration(
                color: const Color(0xF2080E17),
                border: Border(
                  left: BorderSide(
                    color: const Color(0xFF7DD3FC).withValues(alpha: 0.16),
                  ),
                ),
              ),
              child: _buildSpeedOverlay(context, isRightDrawer: true),
            ),
          ),
        ] else ...[
          AnimatedPositioned(
            duration: const Duration(milliseconds: 240),
            curve: Curves.easeOutCubic,
            left: 0,
            right: 0,
            bottom: showEpisodes ? 0 : -sheetHeight - 16,
            height: sheetHeight,
            child: DecoratedBox(
              decoration: BoxDecoration(
                color: const Color(0xF20D1520),
                borderRadius: const BorderRadius.vertical(
                  top: Radius.circular(20),
                ),
                border: Border(
                  top: BorderSide(
                    color: const Color(0xFF7DD3FC).withValues(alpha: 0.16),
                  ),
                ),
              ),
              child: SafeArea(
                top: false,
                child: Column(
                  children: [
                    Container(
                      margin: const EdgeInsets.only(top: 8, bottom: 2),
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
          AnimatedPositioned(
            duration: const Duration(milliseconds: 220),
            curve: Curves.easeOutCubic,
            left: 0,
            right: 0,
            bottom: showSpeed ? 0 : -340,
            child: Material(
              color: const Color(0xF50D1520),
              borderRadius: const BorderRadius.vertical(
                top: Radius.circular(20),
              ),
              child: _buildSpeedOverlay(context, isRightDrawer: false),
            ),
          ),
        ],
      ],
    );
  }
}
