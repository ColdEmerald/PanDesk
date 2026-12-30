import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:video_player/video_player.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../src/rust/api.dart' as rust_api;
import '../../../src/rust/dto.dart';

/// PanDesk Android 官方级内置视频播放器（直连 LocalStreamProxy + 倍速/手势/全屏/锁屏/选集/外置兜底）。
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

  late int _currentIndex;
  VideoPlayerController? _videoCtrl;
  String? _streamToken;
  String? _streamUrl;
  String? _mimeType;

  bool _loading = true;
  String? _error;
  bool _retriedOnce = false;

  bool _showControls = true;
  bool _isLocked = false;
  bool _isFullscreen = false;
  double _playbackSpeed = 1.0;
  bool _speedBoosting = false;

  _DragMode _dragMode = _DragMode.none;
  double _dragStartX = 0;
  double _dragStartValue = 0;
  Duration _dragPreviewPos = Duration.zero;
  double _brightness = 0.5;
  double _volume = 0.5;
  String? _osdText;
  Timer? _hideTimer;
  Timer? _osdTimer;

  FileEntryDto get _currentEntry => widget.playlist[_currentIndex];

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _currentIndex = widget.initialIndex.clamp(0, widget.playlist.length - 1);
    unawaited(_initDeviceValues());
    unawaited(_openIndex(_currentIndex));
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

  Future<void> _openIndex(int index) async {
    setState(() {
      _currentIndex = index;
      _loading = true;
      _error = null;
      _retriedOnce = false;
      _showControls = true;
    });
    await _releaseCurrentStream();
    try {
      final stream = await rust_api.registerMediaStream(
        remotePath: _currentEntry.path,
        fileName: _currentEntry.name,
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
      if (!mounted) return;
      await ctrl.setPlaybackSpeed(_playbackSpeed);
      await ctrl.play();
      ctrl.addListener(_onVideoTick);
      setState(() => _loading = false);
      _scheduleHide();
    } catch (err) {
      if (!mounted) return;
      if (!_retriedOnce) {
        _retriedOnce = true;
        unawaited(_openIndex(index));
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
    if (ctrl.value.hasError && _error == null) {
      setState(() {
        _error = '当前视频编码暂不被内核支持：${ctrl.value.errorDescription ?? '未知错误'}';
      });
      return;
    }
    setState(() {});
  }

  void _scheduleHide() {
    _hideTimer?.cancel();
    if (_videoCtrl?.value.isPlaying != true) return;
    _hideTimer = Timer(const Duration(seconds: 3), () {
      if (mounted && _dragMode == _DragMode.none && !_speedBoosting) {
        setState(() => _showControls = false);
      }
    });
  }

  void _flashOsd(String text) {
    _osdTimer?.cancel();
    setState(() => _osdText = text);
    _osdTimer = Timer(const Duration(milliseconds: 900), () {
      if (mounted) setState(() => _osdText = null);
    });
  }

  Future<void> _toggleFullscreen() async {
    final next = !_isFullscreen;
    setState(() => _isFullscreen = next);
    if (next) {
      await SystemChrome.setPreferredOrientations(<DeviceOrientation>[
        DeviceOrientation.landscapeLeft,
        DeviceOrientation.landscapeRight,
      ]);
      await SystemChrome.setEnabledSystemUIMode(SystemUiMode.immersiveSticky);
    } else {
      await SystemChrome.setPreferredOrientations(DeviceOrientation.values);
      await SystemChrome.setEnabledSystemUIMode(SystemUiMode.edgeToEdge);
    }
    _scheduleHide();
  }

  Future<void> _setSpeed(double speed) async {
    _playbackSpeed = speed;
    await _videoCtrl?.setPlaybackSpeed(speed);
    if (!mounted) return;
    HapticFeedback.selectionClick();
    _flashOsd('倍速 ${speed}x');
    _scheduleHide();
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

  void _showSpeedSheet() {
    _hideTimer?.cancel();
    showModalBottomSheet<void>(
      context: context,
      useSafeArea: true,
      showDragHandle: true,
      builder: (ctx) => SafeArea(
        child: Wrap(
          children: _speeds
              .map(
                (s) => ListTile(
                  title: Text(
                    '${s}x',
                    style: TextStyle(
                      color: s == _playbackSpeed
                          ? ctx.tokens.accent
                          : ctx.tokens.textPrimary,
                      fontWeight: s == _playbackSpeed
                          ? FontWeight.w600
                          : FontWeight.w400,
                    ),
                  ),
                  trailing: s == _playbackSpeed
                      ? Icon(Icons.check_rounded, color: ctx.tokens.accent)
                      : null,
                  onTap: () {
                    Navigator.of(ctx).pop();
                    unawaited(_setSpeed(s));
                  },
                ),
              )
              .toList(growable: false),
        ),
      ),
    ).whenComplete(_scheduleHide);
  }

  void _showPlaylistSheet() {
    _hideTimer?.cancel();
    showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      useSafeArea: true,
      showDragHandle: true,
      builder: (ctx) => SafeArea(
        child: ConstrainedBox(
          constraints: BoxConstraints(
            maxHeight: MediaQuery.sizeOf(ctx).height * 0.7,
          ),
          child: ListView.builder(
            shrinkWrap: true,
            itemCount: widget.playlist.length,
            itemBuilder: (_, idx) {
              final item = widget.playlist[idx];
              final active = idx == _currentIndex;
              return ListTile(
                leading: Icon(
                  active ? Icons.play_arrow_rounded : Icons.movie_outlined,
                  color: active ? ctx.tokens.accent : ctx.tokens.textDim,
                ),
                title: Text(
                  item.name,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                    color: active ? ctx.tokens.accent : ctx.tokens.textPrimary,
                  ),
                ),
                onTap: () {
                  Navigator.of(ctx).pop();
                  if (!active) unawaited(_openIndex(idx));
                },
              );
            },
          ),
        ),
      ),
    ).whenComplete(_scheduleHide);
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

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final ctrl = _videoCtrl;
    final val = ctrl?.value;
    final dur = val?.duration ?? Duration.zero;
    final pos = _dragMode == _DragMode.seek
        ? _dragPreviewPos
        : (val?.position ?? Duration.zero);
    final isPlaying = val?.isPlaying ?? false;

    return PopScope(
      canPop: !_isFullscreen,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop && _isFullscreen) {
          unawaited(_toggleFullscreen());
        }
      },
      child: Scaffold(
        backgroundColor: Colors.black,
        body: LayoutBuilder(
          builder: (ctx, box) => GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTap: () {
              setState(() => _showControls = !_showControls);
              if (_showControls) _scheduleHide();
            },
            onDoubleTap: _isLocked || ctrl == null
                ? null
                : () {
                    if (isPlaying) {
                      unawaited(ctrl.pause());
                      _flashOsd('已暂停');
                    } else {
                      unawaited(ctrl.play());
                      _flashOsd('继续播放');
                    }
                    _scheduleHide();
                  },
            onLongPressStart: _isLocked || ctrl == null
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
                _isLocked || ctrl == null || dur <= Duration.zero
                ? null
                : (details) {
                    _dragMode = _DragMode.seek;
                    _dragStartX = details.localPosition.dx;
                    _dragPreviewPos = val!.position;
                    _hideTimer?.cancel();
                  },
            onHorizontalDragUpdate: _isLocked || ctrl == null
                ? null
                : (details) {
                    if (_dragMode != _DragMode.seek) return;
                    final dx = details.localPosition.dx - _dragStartX;
                    final spanSecs = (dur.inSeconds * 0.25).clamp(60, 180);
                    final deltaMs = ((dx / box.maxWidth) * spanSecs * 1000)
                        .round();
                    final targetMs = (val!.position.inMilliseconds + deltaMs)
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
              unawaited(_videoCtrl?.seekTo(target));
              _flashOsd('已跳转至 ${_fmtDuration(target)}');
              _scheduleHide();
            },
            onVerticalDragStart: _isLocked
                ? null
                : (details) {
                    final y = details.localPosition.dy;
                    if (y < 48 || y > box.maxHeight - 48) return;
                    if (details.localPosition.dx < box.maxWidth * 0.5) {
                      _dragMode = _DragMode.brightness;
                      _dragStartValue = _brightness;
                    } else {
                      _dragMode = _DragMode.volume;
                      _dragStartValue = _volume;
                    }
                    _dragStartX = y;
                  },
            onVerticalDragUpdate: _isLocked
                ? null
                : (details) {
                    if (_dragMode != _DragMode.brightness &&
                        _dragMode != _DragMode.volume) {
                      return;
                    }
                    final delta =
                        (_dragStartX - details.localPosition.dy) /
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
            child: Stack(
              alignment: Alignment.center,
              children: [
                if (ctrl != null && val != null && val.isInitialized)
                  Center(
                    child: AspectRatio(
                      aspectRatio: val.aspectRatio,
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
                      padding: const EdgeInsets.all(AppSpacing.xl),
                      child: Column(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          Text(
                            _error!,
                            textAlign: TextAlign.center,
                            style: const TextStyle(color: Colors.white),
                          ),
                          const SizedBox(height: AppSpacing.l),
                          Wrap(
                            spacing: AppSpacing.m,
                            children: [
                              OutlinedButton(
                                onPressed: () =>
                                    unawaited(_openIndex(_currentIndex)),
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
                    top: 64,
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
                        fontSize: 15,
                        fontWeight: FontWeight.w600,
                      ).tabular,
                    ),
                  ),
                if (_showControls)
                  Positioned(
                    left: AppSpacing.m,
                    child: IconButton.filledTonal(
                      tooltip: _isLocked ? '解锁屏幕' : '锁定屏幕防误触',
                      style: IconButton.styleFrom(
                        backgroundColor: Colors.black54,
                        foregroundColor: Colors.white,
                      ),
                      icon: Icon(
                        _isLocked
                            ? Icons.lock_rounded
                            : Icons.lock_open_rounded,
                      ),
                      onPressed: () {
                        setState(() => _isLocked = !_isLocked);
                        _flashOsd(_isLocked ? '已锁屏' : '已解锁');
                        _scheduleHide();
                      },
                    ),
                  ),
                if (_showControls && !_isLocked) ...[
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
                        bottom: false,
                        child: Row(
                          children: [
                            IconButton(
                              icon: const Icon(
                                Icons.arrow_back_rounded,
                                color: Colors.white,
                              ),
                              onPressed: () {
                                if (_isFullscreen) {
                                  unawaited(_toggleFullscreen());
                                } else {
                                  Navigator.of(context).pop();
                                }
                              },
                            ),
                            Expanded(
                              child: Text(
                                _currentEntry.name,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: const TextStyle(
                                  color: Colors.white,
                                  fontSize: 15,
                                  fontWeight: FontWeight.w600,
                                ),
                              ),
                            ),
                            if (widget.playlist.length > 1)
                              TextButton(
                                onPressed: _showPlaylistSheet,
                                child: Text(
                                  '选集 (${_currentIndex + 1}/${widget.playlist.length})',
                                  style: const TextStyle(color: Colors.white),
                                ),
                              ),
                            IconButton(
                              tooltip: '使用外部播放器打开',
                              icon: const Icon(
                                Icons.open_in_new_rounded,
                                color: Colors.white,
                              ),
                              onPressed: _openExternal,
                            ),
                          ],
                        ),
                      ),
                    ),
                  ),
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
                        child: Padding(
                          padding: const EdgeInsets.fromLTRB(
                            AppSpacing.s,
                            AppSpacing.m,
                            AppSpacing.s,
                            AppSpacing.s,
                          ),
                          child: Column(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              if (ctrl != null && dur > Duration.zero)
                                SliderTheme(
                                  data: SliderTheme.of(context).copyWith(
                                    trackHeight: 3,
                                    thumbShape: const RoundSliderThumbShape(
                                      enabledThumbRadius: 6,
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
                                      unawaited(
                                        ctrl.seekTo(
                                          Duration(milliseconds: v.round()),
                                        ),
                                      );
                                      _scheduleHide();
                                    },
                                  ),
                                ),
                              Row(
                                children: [
                                  IconButton(
                                    icon: Icon(
                                      isPlaying
                                          ? Icons.pause_rounded
                                          : Icons.play_arrow_rounded,
                                      color: Colors.white,
                                      size: 28,
                                    ),
                                    onPressed: ctrl == null
                                        ? null
                                        : () {
                                            if (isPlaying) {
                                              unawaited(ctrl.pause());
                                            } else {
                                              unawaited(ctrl.play());
                                            }
                                            _scheduleHide();
                                          },
                                  ),
                                  if (_currentIndex + 1 <
                                      widget.playlist.length)
                                    IconButton(
                                      tooltip: '下一集',
                                      icon: const Icon(
                                        Icons.skip_next_rounded,
                                        color: Colors.white,
                                      ),
                                      onPressed: () => unawaited(
                                        _openIndex(_currentIndex + 1),
                                      ),
                                    ),
                                  Text(
                                    '${_fmtDuration(pos)} / ${_fmtDuration(dur)}',
                                    style: const TextStyle(
                                      color: Colors.white70,
                                      fontSize: 12,
                                    ).tabular,
                                  ),
                                  const Spacer(),
                                  TextButton(
                                    onPressed: _showSpeedSheet,
                                    child: Text(
                                      '${_playbackSpeed}x',
                                      style: const TextStyle(
                                        color: Colors.white,
                                        fontWeight: FontWeight.w600,
                                      ).tabular,
                                    ),
                                  ),
                                  IconButton(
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
                              ),
                            ],
                          ),
                        ),
                      ),
                    ),
                  ),
                ],
              ],
            ),
          ),
        ),
      ),
    );
  }
}
