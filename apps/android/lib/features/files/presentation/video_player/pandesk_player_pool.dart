import 'dart:async';

import 'package:media_kit/media_kit.dart';
import 'package:media_kit_video/media_kit_video.dart'
    show VideoController, VideoControllerConfiguration;

/// PanDesk 全局视频播放器单例热池：
/// - 在浏览视频目录的空闲帧静默预热 `libmpv` 与 `VideoController`，消除打开首帧冷启动卡顿；
/// - 切集时复用同一实例直接 `open(Media(...))`，不销毁 SurfaceTexture，零黑闪；
/// - 退出播放页时仅调用 `stop()` 释放解码器与网络流，保留实例壳体供下次毫秒复用。
class PanDeskPlayerPool {
  PanDeskPlayerPool._();

  /// 全局唯一热池实例。
  static final PanDeskPlayerPool instance = PanDeskPlayerPool._();

  Player? _player;
  VideoController? _controller;
  bool _preferHwdec = true;
  bool _configured = false;
  Future<void>? _initFuture;

  /// 当前是否优先启用硬件解码。
  bool get preferHwdec => _preferHwdec;

  /// 当前热池是否已完成预热。
  bool get isWarmed => _configured && _player != null && _controller != null;

  /// 静默预热播放器与视频控制器（可重复安全调用）。
  Future<void> prewarm() {
    if (_configured && _player != null && _controller != null) {
      return Future<void>.value();
    }
    return _initFuture ??= _doPrewarm().whenComplete(() => _initFuture = null);
  }

  Future<void> _doPrewarm() async {
    if (_configured && _player != null && _controller != null) return;
    final player = Player(
      configuration: const PlayerConfiguration(
        logLevel: MPVLogLevel.warn,
        bufferSize: 32 * 1024 * 1024,
      ),
    );
    final controller = VideoController(
      player,
      configuration: const VideoControllerConfiguration(
        enableHardwareAcceleration: true,
        androidAttachSurfaceAfterVideoParameters: true,
      ),
    );
    await applyPanDeskMpvOptions(player, preferHwdec: _preferHwdec);
    _player = player;
    _controller = controller;
    _configured = true;
  }

  /// 获取已预热的 `(Player, VideoController)` 单例组合。
  Future<({Player player, VideoController controller})> acquire() async {
    if (!_configured || _player == null || _controller == null) {
      await prewarm();
    }
    return (player: _player!, controller: _controller!);
  }

  /// 动态切换硬件解码 (`auto-safe`) 与软件解码 (`no`) 兼容模式。
  Future<void> setPreferHwdec(bool enabled) async {
    _preferHwdec = enabled;
    final player = _player;
    if (player == null) return;
    final platform = player.platform;
    if (platform is NativePlayer) {
      try {
        await platform.setProperty('hwdec', enabled ? 'auto-safe' : 'no');
      } catch (_) {}
    }
  }

  /// 退出播放页时停止当前流与解码器，保留热池实例供下次复用。
  Future<void> releaseToIdle() async {
    final player = _player;
    if (player == null) return;
    try {
      await player.stop();
    } catch (_) {}
  }

  /// 针对 PanDesk Rust `LocalStreamProxy`（首尾 2MiB 预取 + 3 路 6MiB 预读 + 700ms 异主对冲）
  /// 定制的 `libmpv` 极速起播与双向缓存调优参数。
  static Future<void> applyPanDeskMpvOptions(
    Player player, {
    required bool preferHwdec,
  }) async {
    final platform = player.platform;
    if (platform is! NativePlayer) return;

    const baseProps = <String, String>{
      // 1. 极速起播：Rust 已在本地内存命中首尾 2MiB，显著压低 FFmpeg 探测窗口
      'demuxer-lavf-probesize': '524288',
      'demuxer-lavf-analyzeduration': '1000000',
      'demuxer-lavf-o': 'fflags=+fastseek',
      // 2. 轻量双向缓存：前向交给 Rust 流水线，后向保留 16MiB 支撑 -15s 零网络瞬跳
      'cache': 'yes',
      'cache-secs': '15',
      'demuxer-readahead-secs': '12',
      'demuxer-max-bytes': '33554432',
      'demuxer-max-back-bytes': '16777216',
      // 3. 硬解与音画同步稳定性
      'hwdec-codecs': 'all',
      'video-sync': 'audio',
      // 4. 本地代理断流自恢复
      'network-timeout': '15',
      'stream-lavf-o': 'reconnect=1,reconnect_streamed=1,reconnect_delay_max=2',
    };

    for (final entry in baseProps.entries) {
      try {
        await platform.setProperty(entry.key, entry.value);
      } catch (_) {}
    }
    try {
      await platform.setProperty('hwdec', preferHwdec ? 'auto-safe' : 'no');
    } catch (_) {}
  }
}
