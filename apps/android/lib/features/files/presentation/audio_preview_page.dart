import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:video_player/video_player.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../core/formatters.dart';
import '../../../src/rust/api.dart' as rust_api;
import '../../../src/rust/dto.dart';
import 'video_player/episode_sorter.dart';
import 'video_player/player_center_controls.dart';

enum _AudioPlayMode {
  sequential,
  singleLoop,
  shuffle;

  String get label {
    switch (this) {
      case _AudioPlayMode.sequential:
        return '顺序连播';
      case _AudioPlayMode.singleLoop:
        return '单曲循环';
      case _AudioPlayMode.shuffle:
        return '随机播放';
    }
  }

  IconData get icon {
    switch (this) {
      case _AudioPlayMode.sequential:
        return Icons.repeat_rounded;
      case _AudioPlayMode.singleLoop:
        return Icons.repeat_one_rounded;
      case _AudioPlayMode.shuffle:
        return Icons.shuffle_rounded;
    }
  }

  _AudioPlayMode get next {
    switch (this) {
      case _AudioPlayMode.sequential:
        return _AudioPlayMode.singleLoop;
      case _AudioPlayMode.singleLoop:
        return _AudioPlayMode.shuffle;
      case _AudioPlayMode.shuffle:
        return _AudioPlayMode.sequential;
    }
  }
}

/// 增强版音频在线流播页（8 档倍速、±15s、自然排序选集、顺序/单曲/随机、定时关闭）。
class AudioPreviewPage extends StatefulWidget {
  const AudioPreviewPage({
    super.key,
    required this.playlist,
    required this.initialIndex,
    required this.controller,
  });

  final List<FileEntryDto> playlist;
  final int initialIndex;
  final AppController controller;

  @override
  State<AudioPreviewPage> createState() => _AudioPreviewPageState();
}

class _AudioPreviewPageState extends State<AudioPreviewPage> {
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
  static const List<int> _sleepOptions = <int>[0, 15, 30, 60];

  late final List<FileEntryDto> _tracks;
  late String _currentPath;
  final math.Random _rng = math.Random();

  VideoPlayerController? _audioCtrl;
  String? _streamToken;
  bool _loading = true;
  String? _error;
  double _speed = 1.0;
  _AudioPlayMode _playMode = _AudioPlayMode.sequential;
  bool _completionHandled = false;
  bool _lastIsPlaying = false;

  Timer? _sleepTimer;
  Timer? _sleepTick;
  DateTime? _sleepEndAt;
  int _sleepRemainingSec = 0;

  FileEntryDto get _currentEntry {
    for (final item in _tracks) {
      if (item.path == _currentPath) return item;
    }
    return _tracks.first;
  }

  int get _currentIndex {
    final idx = _tracks.indexWhere((e) => e.path == _currentPath);
    return idx < 0 ? 0 : idx;
  }

  @override
  void initState() {
    super.initState();
    final safeInit = widget.initialIndex.clamp(0, widget.playlist.length - 1);
    _currentPath = widget.playlist[safeInit].path;
    _tracks = sortEpisodesNaturally(widget.playlist);
    unawaited(_openByPath(_currentPath));
  }

  @override
  void dispose() {
    _sleepTimer?.cancel();
    _sleepTick?.cancel();
    unawaited(_release());
    super.dispose();
  }

  Future<void> _release() async {
    final ctrl = _audioCtrl;
    _audioCtrl = null;
    if (ctrl != null) {
      ctrl.removeListener(_onTick);
      await ctrl.pause();
      await ctrl.dispose();
    }
    final tok = _streamToken;
    _streamToken = null;
    if (tok != null) {
      unawaited(rust_api.revokeMediaStream(token: tok).catchError((_) {}));
    }
  }

  Future<void> _openByPath(String path) async {
    setState(() {
      _currentPath = path;
      _loading = true;
      _error = null;
      _completionHandled = false;
    });
    final entry = _currentEntry;
    final streamFuture = rust_api.registerMediaStream(
      remotePath: entry.path,
      fileName: entry.name,
      sizeBytes: entry.sizeBytes > BigInt.zero ? entry.sizeBytes : null,
    );
    await _release();
    try {
      final stream = await streamFuture;
      if (!mounted) {
        unawaited(rust_api.revokeMediaStream(token: stream.token));
        return;
      }
      _streamToken = stream.token;
      final ctrl = VideoPlayerController.networkUrl(
        Uri.parse(stream.streamUrl),
        videoPlayerOptions: VideoPlayerOptions(mixWithOthers: false),
      );
      _audioCtrl = ctrl;
      await ctrl.initialize();
      if (!mounted || _audioCtrl != ctrl) {
        await ctrl.dispose();
        return;
      }
      await ctrl.setLooping(_playMode == _AudioPlayMode.singleLoop);
      await ctrl.setPlaybackSpeed(_speed);
      await ctrl.play();
      _lastIsPlaying = ctrl.value.isPlaying;
      ctrl.addListener(_onTick);
      setState(() => _loading = false);
    } catch (err) {
      if (!mounted) return;
      setState(() {
        _loading = false;
        _error = '加载音频失败：$err';
      });
    }
  }

  void _onTick() {
    if (!mounted) return;
    final ctrl = _audioCtrl;
    if (ctrl == null) return;
    final val = ctrl.value;
    if (val.isPlaying != _lastIsPlaying) {
      _lastIsPlaying = val.isPlaying;
      if (val.isPlaying) _completionHandled = false;
      setState(() {});
    }
    final dur = val.duration;
    final pos = val.position;
    if (dur > Duration.zero &&
        pos >= dur - const Duration(milliseconds: 350) &&
        !val.isPlaying &&
        !_completionHandled) {
      _completionHandled = true;
      if (_playMode != _AudioPlayMode.singleLoop && _tracks.length > 1) {
        _playNext();
      }
    }
  }

  void _playPrev() {
    if (_tracks.length <= 1) return;
    final idx = (_currentIndex - 1 + _tracks.length) % _tracks.length;
    unawaited(_openByPath(_tracks[idx].path));
  }

  void _playNext() {
    if (_tracks.length <= 1) return;
    int nextIdx;
    if (_playMode == _AudioPlayMode.shuffle) {
      nextIdx = _currentIndex;
      while (nextIdx == _currentIndex) {
        nextIdx = _rng.nextInt(_tracks.length);
      }
    } else {
      nextIdx = (_currentIndex + 1) % _tracks.length;
    }
    unawaited(_openByPath(_tracks[nextIdx].path));
  }

  void _seekBy(int deltaSeconds) {
    final ctrl = _audioCtrl;
    if (ctrl == null || !ctrl.value.isInitialized) return;
    final dur = ctrl.value.duration;
    if (dur <= Duration.zero) return;
    final nextMs = (ctrl.value.position.inMilliseconds + deltaSeconds * 1000)
        .clamp(0, dur.inMilliseconds);
    HapticFeedback.selectionClick();
    unawaited(ctrl.seekTo(Duration(milliseconds: nextMs)));
  }

  void _setSleepMinutes(int minutes) {
    _sleepTimer?.cancel();
    _sleepTick?.cancel();
    if (minutes <= 0) {
      setState(() {
        _sleepEndAt = null;
        _sleepRemainingSec = 0;
      });
      return;
    }
    final endAt = DateTime.now().add(Duration(minutes: minutes));
    setState(() {
      _sleepEndAt = endAt;
      _sleepRemainingSec = minutes * 60;
    });
    _sleepTick = Timer.periodic(const Duration(seconds: 1), (t) {
      if (!mounted || _sleepEndAt == null) {
        t.cancel();
        return;
      }
      final rem = _sleepEndAt!.difference(DateTime.now()).inSeconds;
      if (rem <= 0) {
        t.cancel();
        setState(() => _sleepRemainingSec = 0);
      } else {
        setState(() => _sleepRemainingSec = rem);
      }
    });
    _sleepTimer = Timer(Duration(minutes: minutes), () {
      _sleepTick?.cancel();
      unawaited(_audioCtrl?.pause());
      if (mounted) {
        setState(() {
          _sleepEndAt = null;
          _sleepRemainingSec = 0;
        });
        ScaffoldMessenger.of(context)
            .showSnackBar(const SnackBar(content: Text('定时关闭已生效，音频已暂停')));
      }
    });
  }

  void _showSpeedSheet() {
    showModalBottomSheet<void>(
      context: context,
      useSafeArea: true,
      showDragHandle: true,
      builder: (ctx) => SafeArea(
        child: Padding(
          padding: const EdgeInsets.fromLTRB(
            AppSpacing.l,
            0,
            AppSpacing.l,
            AppSpacing.l,
          ),
          child: GridView.count(
            crossAxisCount: 4,
            shrinkWrap: true,
            physics: const NeverScrollableScrollPhysics(),
            mainAxisSpacing: 10,
            crossAxisSpacing: 8,
            childAspectRatio: 1.9,
            children: _speeds
                .map((s) {
                  final active = s == _speed;
                  return Material(
                    color: active
                        ? ctx.tokens.accentSoftBg
                        : ctx.tokens.surfaceHover,
                    shape: RoundedRectangleBorder(
                      borderRadius: AppRadius.borderM,
                      side: BorderSide(
                        color: active
                            ? ctx.tokens.accent
                            : ctx.tokens.borderSubtle,
                      ),
                    ),
                    child: InkWell(
                      borderRadius: AppRadius.borderM,
                      onTap: () {
                        Navigator.of(ctx).pop();
                        setState(() => _speed = s);
                        unawaited(_audioCtrl?.setPlaybackSpeed(s));
                      },
                      child: Center(
                        child: Text(
                          '${s}x',
                          style: TextStyle(
                            color: active
                                ? ctx.tokens.accent
                                : ctx.tokens.textPrimary,
                            fontWeight: active
                                ? FontWeight.w700
                                : FontWeight.w500,
                          ).tabular,
                        ),
                      ),
                    ),
                  );
                })
                .toList(growable: false),
          ),
        ),
      ),
    );
  }

  void _showPlaylistSheet() {
    showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      useSafeArea: true,
      showDragHandle: true,
      builder: (ctx) => SafeArea(
        child: ConstrainedBox(
          constraints: BoxConstraints(
            maxHeight: MediaQuery.sizeOf(ctx).height * 0.68,
          ),
          child: ListView.builder(
            itemCount: _tracks.length,
            itemBuilder: (_, idx) {
              final item = _tracks[idx];
              final active = item.path == _currentPath;
              return ListTile(
                leading: Icon(
                  active ? Icons.equalizer_rounded : Icons.music_note_rounded,
                  color: active ? ctx.tokens.accent : ctx.tokens.textDim,
                ),
                title: Text(
                  stripFileExtension(item.name),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                    color: active ? ctx.tokens.accent : ctx.tokens.textPrimary,
                    fontWeight: active ? FontWeight.w600 : FontWeight.w400,
                  ),
                ),
                subtitle: Text(
                  AppFormatters.formatBigBytes(item.sizeBytes),
                  style: TextStyle(
                    color: ctx.tokens.textDim,
                    fontSize: 11.5,
                  ).tabular,
                ),
                onTap: () {
                  Navigator.of(ctx).pop();
                  if (!active) unawaited(_openByPath(item.path));
                },
              );
            },
          ),
        ),
      ),
    );
  }

  void _showSleepSheet() {
    showModalBottomSheet<void>(
      context: context,
      useSafeArea: true,
      showDragHandle: true,
      builder: (ctx) => SafeArea(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: _sleepOptions
              .map(
                (mins) => ListTile(
                  leading: const Icon(Icons.bedtime_outlined),
                  title: Text(mins == 0 ? '关闭定时' : '$mins 分钟后暂停'),
                  onTap: () {
                    Navigator.of(ctx).pop();
                    _setSleepMinutes(mins);
                  },
                ),
              )
              .toList(growable: false),
        ),
      ),
    );
  }

  String _fmt(Duration d) {
    final total = d.inSeconds < 0 ? 0 : d.inSeconds;
    final m = (total ~/ 60).toString().padLeft(2, '0');
    final s = (total % 60).toString().padLeft(2, '0');
    return '$m:$s';
  }

  @override
  Widget build(BuildContext context) {
    final tokens = context.tokens;
    final textTheme = Theme.of(context).textTheme;
    final ctrl = _audioCtrl;

    return Scaffold(
      appBar: AppBar(
        title: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            const Text('音频在线预览'),
            if (_sleepRemainingSec > 0)
              Text(
                '${_fmt(Duration(seconds: _sleepRemainingSec))} 后暂停',
                style: textTheme.labelSmall
                    ?.copyWith(color: tokens.accent)
                    .tabular,
              ),
          ],
        ),
        actions: [
          if (_tracks.length > 1)
            IconButton(
              tooltip: '播放列表',
              onPressed: _showPlaylistSheet,
              icon: const Icon(Icons.queue_music_rounded),
            ),
          IconButton(
            tooltip: '定时关闭',
            onPressed: _showSleepSheet,
            icon: Icon(
              _sleepRemainingSec > 0
                  ? Icons.bedtime_rounded
                  : Icons.bedtime_outlined,
              color: _sleepRemainingSec > 0 ? tokens.accent : null,
            ),
          ),
          IconButton(
            tooltip: '下载到本地',
            onPressed: () async {
              final messenger = ScaffoldMessenger.of(context);
              try {
                await widget.controller.enqueueDownload(_currentEntry);
                messenger.showSnackBar(
                  SnackBar(content: Text('已加入下载队列：${_currentEntry.name}')),
                );
              } catch (err) {
                messenger.showSnackBar(SnackBar(content: Text('下载失败：$err')));
              }
            },
            icon: const Icon(Icons.download_rounded),
          ),
        ],
      ),
      body: SafeArea(
        child: Padding(
          padding: const EdgeInsets.all(AppSpacing.xl),
          child: Column(
            children: [
              const Spacer(),
              Container(
                width: 192,
                height: 192,
                decoration: BoxDecoration(
                  shape: BoxShape.circle,
                  gradient: RadialGradient(
                    colors: <Color>[
                      tokens.accent.withValues(alpha: 0.28),
                      tokens.panel,
                    ],
                  ),
                  border: Border.all(color: tokens.accentBorder, width: 1.5),
                ),
                child: _loading
                    ? const Center(child: CircularProgressIndicator())
                    : Icon(
                        Icons.music_note_rounded,
                        size: 76,
                        color: tokens.accent,
                      ),
              ),
              const SizedBox(height: AppSpacing.xl),
              Text(
                stripFileExtension(_currentEntry.name),
                textAlign: TextAlign.center,
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
                style: textTheme.titleLarge,
              ),
              const SizedBox(height: AppSpacing.xs),
              Text(
                '${extractFileExtBadge(_currentEntry.name)} · ${AppFormatters.formatBigBytes(_currentEntry.sizeBytes)} · ${_currentIndex + 1}/${_tracks.length}',
                style: textTheme.bodySmall
                    ?.copyWith(color: tokens.textDim)
                    .tabular,
              ),
              if (_error != null) ...[
                const SizedBox(height: AppSpacing.m),
                Text(
                  _error!,
                  textAlign: TextAlign.center,
                  style: TextStyle(color: tokens.danger, fontSize: 13),
                ),
              ],
              const Spacer(),
              if (ctrl != null)
                ValueListenableBuilder<VideoPlayerValue>(
                  valueListenable: ctrl,
                  builder: (_, val, _) {
                    final dur = val.duration;
                    final pos = val.position;
                    final playing = val.isPlaying;
                    return Column(
                      children: [
                        if (dur > Duration.zero)
                          Slider(
                            value: pos.inMilliseconds
                                .clamp(0, dur.inMilliseconds)
                                .toDouble(),
                            max: dur.inMilliseconds.toDouble(),
                            onChanged: (v) => unawaited(
                              ctrl.seekTo(Duration(milliseconds: v.round())),
                            ),
                          ),
                        Row(
                          mainAxisAlignment: MainAxisAlignment.spaceBetween,
                          children: [
                            Text(
                              _fmt(pos),
                              style: textTheme.labelSmall?.tabular,
                            ),
                            Text(
                              _fmt(dur),
                              style: textTheme.labelSmall?.tabular,
                            ),
                          ],
                        ),
                        const SizedBox(height: AppSpacing.l),
                        Row(
                          mainAxisAlignment: MainAxisAlignment.spaceEvenly,
                          children: [
                            IconButton(
                              tooltip: '上一首',
                              iconSize: 30,
                              onPressed: _tracks.length > 1 ? _playPrev : null,
                              icon: const Icon(Icons.skip_previous_rounded),
                            ),
                            Skip15Button(
                              isForward: false,
                              size: 44,
                              iconSize: 24,
                              enabled: val.isInitialized,
                              onTap: () => _seekBy(-15),
                            ),
                            FilledButton(
                              style: FilledButton.styleFrom(
                                shape: const CircleBorder(),
                                minimumSize: const Size(64, 64),
                              ),
                              onPressed: () {
                                if (playing) {
                                  unawaited(ctrl.pause());
                                } else {
                                  unawaited(ctrl.play());
                                }
                              },
                              child: Icon(
                                playing
                                    ? Icons.pause_rounded
                                    : Icons.play_arrow_rounded,
                                size: 32,
                              ),
                            ),
                            Skip15Button(
                              isForward: true,
                              size: 44,
                              iconSize: 24,
                              enabled: val.isInitialized,
                              onTap: () => _seekBy(15),
                            ),
                            IconButton(
                              tooltip: '下一首',
                              iconSize: 30,
                              onPressed: _tracks.length > 1 ? _playNext : null,
                              icon: const Icon(Icons.skip_next_rounded),
                            ),
                          ],
                        ),
                      ],
                    );
                  },
                ),
              const SizedBox(height: AppSpacing.l),
              Row(
                mainAxisAlignment: MainAxisAlignment.spaceBetween,
                children: [
                  OutlinedButton.icon(
                    onPressed: () {
                      final next = _playMode.next;
                      setState(() => _playMode = next);
                      unawaited(
                        _audioCtrl?.setLooping(
                          next == _AudioPlayMode.singleLoop,
                        ),
                      );
                    },
                    icon: Icon(_playMode.icon, size: 17),
                    label: Text(_playMode.label),
                  ),
                  OutlinedButton(
                    onPressed: _showSpeedSheet,
                    child: Text(
                      '倍速 ${_speed}x',
                      style: textTheme.labelLarge?.tabular,
                    ),
                  ),
                ],
              ),
              const SizedBox(height: AppSpacing.s),
            ],
          ),
        ),
      ),
    );
  }
}
