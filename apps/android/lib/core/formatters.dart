/// 字节容量、传输速率与时间戳展示格式化工具（纯 Dart，零 Flutter 依赖）。
abstract final class AppFormatters {
  /// 将字节数格式化为人类可读单位（B / KB / MB / GB / TB）。
  static String formatBytes(int bytes) {
    if (bytes <= 0) return '0 B';
    const units = <String>['B', 'KB', 'MB', 'GB', 'TB'];
    var value = bytes.toDouble();
    var unitIndex = 0;
    while (value >= 1024 && unitIndex < units.length - 1) {
      value /= 1024;
      unitIndex++;
    }
    if (unitIndex == 0) {
      return '${value.toInt()} B';
    }
    return '${value.toStringAsFixed(value >= 100 ? 1 : 2)} ${units[unitIndex]}';
  }

  /// 将 `BigInt` 字节数格式化为人类可读单位（兼容 FRB `u64` 映射）。
  static String formatBigBytes(BigInt bytes) {
    return formatBytes(bytes.toInt());
  }

  /// 将每秒字节数格式化为速率文案。
  static String formatSpeed(int bytesPerSec) {
    if (bytesPerSec <= 0) return '0 B/s';
    return '${formatBytes(bytesPerSec)}/s';
  }

  /// 将 `BigInt` 每秒字节数格式化为速率文案。
  static String formatBigSpeed(BigInt bytesPerSec) {
    return formatSpeed(bytesPerSec.toInt());
  }

  /// 将 Unix 秒级时间戳格式化为 `YYYY-MM-DD HH:mm`。
  static String formatUnixSeconds(int seconds) {
    if (seconds <= 0) return '--';
    final dt = DateTime.fromMillisecondsSinceEpoch(seconds * 1000).toLocal();
    final y = dt.year.toString().padLeft(4, '0');
    final m = dt.month.toString().padLeft(2, '0');
    final d = dt.day.toString().padLeft(2, '0');
    final hh = dt.hour.toString().padLeft(2, '0');
    final mm = dt.minute.toString().padLeft(2, '0');
    return '$y-$m-$d $hh:$mm';
  }

  /// 从远端路径提取文件名或根目录名。
  static String basename(String remotePath) {
    if (remotePath.isEmpty || remotePath == '/') return '全部文件';
    final trimmed = remotePath.endsWith('/')
        ? remotePath.substring(0, remotePath.length - 1)
        : remotePath;
    final idx = trimmed.lastIndexOf('/');
    if (idx < 0 || idx == trimmed.length - 1) return trimmed;
    return trimmed.substring(idx + 1);
  }
}
