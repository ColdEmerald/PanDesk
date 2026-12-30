import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:video_player/video_player.dart';

import '../../../app/app_controller.dart';
import '../../../app/theme/app_tokens.dart';
import '../../../core/formatters.dart';
import '../../../src/rust/api.dart' as rust_api;
import '../../../src/rust/dto.dart';

/// 音频在线流播预览页（复用 Media3 `video_player` 直连 `LocalStreamProxy`，边下边播 + 倍速 + 切歌）。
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
  static const List<double> _speeds = <double>[0.5, 0.75, 1.0, 1.25, 1.5, 2.0];

  late int _currentIndex;
  VideoPlayerController? _audioCtrl;
  String? _streamToken;
  bool _loading = true;
  String? _error;
  double _speed = 1.0;

  FileEntryDto get _currentEntry => widget.playlist[_currentIndex];

  @override
  void initState() {
    super.initState();
    _currentIndex = widget.initialIndex.clamp(0, widget.playlist.length - 1);
    unawaited(_openTrack(_currentIndex));
  }

  @override
  void dispose() {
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

  Future<void> _openTrack(int index) async {
    setState(() {
      _currentIndex = index;
      _loading = true;
      _error = null;
    });
    await _release();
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
      final ctrl = VideoPlayerController.networkUrl(
        Uri.parse(stream.streamUrl),
        videoPlayerOptions: VideoPlayerOptions(mixWithOthers: false),
      );
      _audioCtrl = ctrl;
      await ctrl.initialize();
      if (!mounted) return;
      await ctrl.setPlaybackSpeed(_speed);
      await ctrl.play();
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
    if (mounted) setState(() {});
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
    final val = ctrl?.value;
    final dur = val?.duration ?? Duration.zero;
    final pos = val?.position ?? Duration.zero;
    final playing = val?.isPlaying ?? false;

    return Scaffold(
      appBar: AppBar(
        title: const Text('音频播放'),
        actions: [
          IconButton(
            tooltip: '下载到本地',
            icon: const Icon(Icons.download_rounded),
            onPressed: () async {
              final messenger = ScaffoldMessenger.of(context);
              try {
                await widget.controller.enqueueDownload(_currentEntry);
                if (!mounted) return;
                messenger.showSnackBar(
                  SnackBar(content: Text('已加入下载队列：${_currentEntry.name}')),
                );
              } catch (err) {
                if (!mounted) return;
                messenger.showSnackBar(SnackBar(content: Text('下载失败：$err')));
              }
            },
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
                width: 180,
                height: 180,
                decoration: BoxDecoration(
                  color: tokens.accentSoftBg,
                  shape: BoxShape.circle,
                  border: Border.all(color: tokens.accentBorder, width: 2),
                ),
                child: Icon(
                  Icons.music_note_rounded,
                  size: 72,
                  color: tokens.accent,
                ),
              ),
              const SizedBox(height: AppSpacing.xl),
              Text(
                _currentEntry.name,
                textAlign: TextAlign.center,
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
                style: textTheme.titleLarge,
              ),
              const SizedBox(height: AppSpacing.xs),
              Text(
                AppFormatters.formatBigBytes(_currentEntry.sizeBytes),
                style: textTheme.bodySmall
                    ?.copyWith(color: tokens.textDim)
                    .tabular,
              ),
              const Spacer(),
              if (_error != null)
                Text(
                  _error!,
                  textAlign: TextAlign.center,
                  style: textTheme.bodySmall?.copyWith(color: tokens.danger),
                ),
              if (_loading) const CircularProgressIndicator(),
              if (ctrl != null && dur > Duration.zero) ...[
                Slider(
                  value: pos.inMilliseconds
                      .clamp(0, dur.inMilliseconds)
                      .toDouble(),
                  max: dur.inMilliseconds.toDouble(),
                  onChanged: (v) =>
                      unawaited(ctrl.seekTo(Duration(milliseconds: v.round()))),
                ),
                Row(
                  mainAxisAlignment: MainAxisAlignment.spaceBetween,
                  children: [
                    Text(_fmt(pos), style: textTheme.labelSmall?.tabular),
                    Text(_fmt(dur), style: textTheme.labelSmall?.tabular),
                  ],
                ),
              ],
              const SizedBox(height: AppSpacing.l),
              Row(
                mainAxisAlignment: MainAxisAlignment.center,
                children: [
                  IconButton(
                    tooltip: '上一首',
                    icon: const Icon(Icons.skip_previous_rounded, size: 32),
                    onPressed: _currentIndex > 0
                        ? () => unawaited(_openTrack(_currentIndex - 1))
                        : null,
                  ),
                  IconButton(
                    tooltip: '快退 15 秒',
                    icon: const Icon(Icons.replay_10_rounded, size: 28),
                    onPressed: ctrl == null
                        ? null
                        : () => unawaited(
                            ctrl.seekTo(pos - const Duration(seconds: 15)),
                          ),
                  ),
                  const SizedBox(width: AppSpacing.s),
                  FilledButton(
                    style: FilledButton.styleFrom(
                      shape: const CircleBorder(),
                      minimumSize: const Size(64, 64),
                    ),
                    onPressed: ctrl == null
                        ? null
                        : () => playing ? ctrl.pause() : ctrl.play(),
                    child: Icon(
                      playing ? Icons.pause_rounded : Icons.play_arrow_rounded,
                      size: 32,
                    ),
                  ),
                  const SizedBox(width: AppSpacing.s),
                  IconButton(
                    tooltip: '快进 15 秒',
                    icon: const Icon(Icons.forward_10_rounded, size: 28),
                    onPressed: ctrl == null
                        ? null
                        : () => unawaited(
                            ctrl.seekTo(pos + const Duration(seconds: 15)),
                          ),
                  ),
                  IconButton(
                    tooltip: '下一首',
                    icon: const Icon(Icons.skip_next_rounded, size: 32),
                    onPressed: _currentIndex + 1 < widget.playlist.length
                        ? () => unawaited(_openTrack(_currentIndex + 1))
                        : null,
                  ),
                ],
              ),
              const SizedBox(height: AppSpacing.l),
              Wrap(
                spacing: AppSpacing.s,
                children: _speeds
                    .map(
                      (s) => ChoiceChip(
                        label: Text('${s}x'),
                        selected: s == _speed,
                        showCheckmark: false,
                        onSelected: (_) {
                          setState(() => _speed = s);
                          unawaited(_audioCtrl?.setPlaybackSpeed(s));
                        },
                      ),
                    )
                    .toList(growable: false),
              ),
              const SizedBox(height: AppSpacing.l),
            ],
          ),
        ),
      ),
    );
  }
}
