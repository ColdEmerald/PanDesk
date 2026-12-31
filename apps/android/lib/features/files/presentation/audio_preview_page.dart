import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:media_kit/media_kit.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../core/formatters.dart';
import '../../../src/rust/api.dart' as rust_api;
import '../../../src/rust/dto.dart';
import 'video_player/episode_sorter.dart';
import 'video_player/player_icons.dart';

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

/// 增强版音频在线流播页（基于 `media_kit` / `libmpv`，支持全格式无损解码、8 档倍速、±15s 精致矢量按钮、定时关闭）。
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

  late final Player _player;
  final List<StreamSubscription<dynamic>> _subs =
      <StreamSubscription<dynamic>>[];
  final ValueNotifier<({Duration position, Duration duration})> _progress =
      ValueNotifier<({Duration position, Duration duration})>((
        position: Duration.zero,
        duration: Duration.zero,
      ));

  String? _streamToken;
  int _openSeq = 0;
  bool _loading = true;
  bool _isPlaying = false;
  String? _error;
  double _speed = 1.0;
  _AudioPlayMode _playMode = _AudioPlayMode.sequential;
  bool _completionHandled = false;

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
    _player = Player(
      configuration: const PlayerConfiguration(
        logLevel: MPVLogLevel.warn,
        bufferSize: 16 * 1024 * 1024,
      ),
    );
    _bindStreams();
    unawaited(_openByPath(_currentPath));
  }

  void _bindStreams() {
    _subs.add(
      _player.stream.position.listen((pos) {
        if (!mounted) return;
        _progress.value = (position: pos, duration: _progress.value.duration);
      }),
    );
    _subs.add(
      _player.stream.duration.listen((dur) {
        if (!mounted) return;
        _progress.value = (position: _progress.value.position, duration: dur);
      }),
    );
    _subs.add(
      _player.stream.playing.listen((playing) {
        if (!mounted || playing == _isPlaying) return;
        setState(() {
          _isPlaying = playing;
          if (playing) _completionHandled = false;
        });
      }),
    );
    _subs.add(
      _player.stream.completed.listen((completed) {
        if (!mounted || !completed || _completionHandled) return;
        _completionHandled = true;
        if (_playMode != _AudioPlayMode.singleLoop && _tracks.length > 1) {
          _playNext();
        }
      }),
    );
    _subs.add(
      _player.stream.error.listen((errMsg) {
        if (!mounted || errMsg.trim().isEmpty) return;
        final lower = errMsg.toLowerCase();
        if (lower.contains('failed to open') ||
            lower.contains('unsupported') ||
            lower.contains('http error')) {
          setState(() {
            _loading = false;
            _error = '加载音频失败：$errMsg';
          });
        }
      }),
    );
  }

  @override
  void dispose() {
    _sleepTimer?.cancel();
    _sleepTick?.cancel();
    for (final s in _subs) {
      unawaited(s.cancel());
    }
    _subs.clear();
    _progress.dispose();
    final tok = _streamToken;
    _streamToken = null;
    if (tok != null) {
      unawaited(rust_api.revokeMediaStream(token: tok).catchError((_) {}));
    }
    unawaited(_player.dispose());
    super.dispose();
  }

  Future<void> _openByPath(String path) async {
    final seq = ++_openSeq;
    final prevToken = _streamToken;
    _streamToken = null;
    setState(() {
      _currentPath = path;
      _loading = true;
      _error = null;
      _completionHandled = false;
      _progress.value = (position: Duration.zero, duration: Duration.zero);
    });
    final entry = _currentEntry;
    final streamFuture = rust_api.registerMediaStream(
      remotePath: entry.path,
      fileName: entry.name,
      sizeBytes: entry.sizeBytes > BigInt.zero ? entry.sizeBytes : null,
    );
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
      await _player.setPlaylistMode(
        _playMode == _AudioPlayMode.singleLoop
            ? PlaylistMode.single
            : PlaylistMode.none,
      );
      await _player.setRate(_speed);
      await _player.open(Media(stream.streamUrl), play: true);
      if (!mounted || seq != _openSeq) return;
      setState(() => _loading = false);
    } catch (err) {
      if (!mounted || seq != _openSeq) return;
      setState(() {
        _loading = false;
        _error = '加载音频失败：$err';
      });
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
    final dur = _progress.value.duration;
    if (dur <= Duration.zero) return;
    final nextMs =
        (_progress.value.position.inMilliseconds + deltaSeconds * 1000).clamp(
          0,
          dur.inMilliseconds,
        );
    HapticFeedback.selectionClick();
    unawaited(_player.seek(Duration(milliseconds: nextMs)));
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
      unawaited(_player.pause());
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
                        unawaited(_player.setRate(s));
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
              ValueListenableBuilder<({Duration position, Duration duration})>(
                valueListenable: _progress,
                builder: (_, prog, _) {
                  final dur = prog.duration;
                  final pos = prog.position;
                  final ready = !_loading && dur > Duration.zero;
                  return Column(
                    children: [
                      if (dur > Duration.zero)
                        Slider(
                          value: pos.inMilliseconds
                              .clamp(0, dur.inMilliseconds)
                              .toDouble(),
                          max: dur.inMilliseconds.toDouble(),
                          onChanged: (v) => unawaited(
                            _player.seek(Duration(milliseconds: v.round())),
                          ),
                        ),
                      Row(
                        mainAxisAlignment: MainAxisAlignment.spaceBetween,
                        children: [
                          Text(_fmt(pos), style: textTheme.labelSmall?.tabular),
                          Text(_fmt(dur), style: textTheme.labelSmall?.tabular),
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
                          SeekSecondsButton(
                            isForward: false,
                            size: 32,
                            hitSize: 48,
                            enabled: ready,
                            color: tokens.textPrimary,
                            withShadow: false,
                            onTap: () => _seekBy(-15),
                          ),
                          FilledButton(
                            style: FilledButton.styleFrom(
                              shape: const CircleBorder(),
                              minimumSize: const Size(64, 64),
                            ),
                            onPressed: () {
                              if (_isPlaying) {
                                unawaited(_player.pause());
                              } else {
                                unawaited(_player.play());
                              }
                            },
                            child: MorphingPlayPauseIcon(
                              isPlaying: _isPlaying,
                              size: 28,
                              color: tokens.onAccent,
                              withShadow: false,
                            ),
                          ),
                          SeekSecondsButton(
                            isForward: true,
                            size: 32,
                            hitSize: 48,
                            enabled: ready,
                            color: tokens.textPrimary,
                            withShadow: false,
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
                        _player.setPlaylistMode(
                          next == _AudioPlayMode.singleLoop
                              ? PlaylistMode.single
                              : PlaylistMode.none,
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
