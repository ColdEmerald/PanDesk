import 'dart:collection';
import 'dart:developer' as developer;

/// PanDesk Android 结构化日志封装（禁止使用 `print()`，禁止记录凭据或隐私正文）。
abstract final class AppLogger {
  static const String _tag = 'PanDesk';
  static const int _maxEntries = 200;
  static final ListQueue<String> _buffer = ListQueue<String>(_maxEntries);

  /// 获取最近保留的日志条目（只读快照，最多 200 条）。
  static List<String> get recentEntries => List<String>.unmodifiable(_buffer);

  /// 清空内存日志缓冲。
  static void clear() {
    _buffer.clear();
  }

  static void _record(String level, String message) {
    final now = DateTime.now();
    final hh = now.hour.toString().padLeft(2, '0');
    final mm = now.minute.toString().padLeft(2, '0');
    final ss = now.second.toString().padLeft(2, '0');
    final line = '$hh:$mm:$ss [$level] $message';
    if (_buffer.length >= _maxEntries) {
      _buffer.removeFirst();
    }
    _buffer.addLast(line);
  }

  /// 记录常规信息日志。
  static void info(String message) {
    _record('INFO', message);
    developer.log(message, name: _tag, level: 800);
  }

  /// 记录警告日志。
  static void warn(String message) {
    _record('WARN', message);
    developer.log(message, name: _tag, level: 900);
  }

  /// 记录错误日志（不直接输出凭据或敏感路径正文）。
  static void error(String message, [Object? error, StackTrace? stackTrace]) {
    final detail = error == null ? message : '$message ($error)';
    _record('ERROR', detail);
    developer.log(
      message,
      name: _tag,
      level: 1000,
      error: error,
      stackTrace: stackTrace,
    );
  }
}
