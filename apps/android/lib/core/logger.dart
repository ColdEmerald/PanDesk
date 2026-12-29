import 'dart:developer' as developer;

/// PanDesk Android 结构化日志封装（禁止使用 `print()`，禁止记录凭据或隐私正文）。
abstract final class AppLogger {
  static const String _tag = 'PanDesk';

  /// 记录常规信息日志。
  static void info(String message) {
    developer.log(message, name: _tag, level: 800);
  }

  /// 记录警告日志。
  static void warn(String message) {
    developer.log(message, name: _tag, level: 900);
  }

  /// 记录错误日志（不直接输出凭据或敏感路径正文）。
  static void error(String message, [Object? error, StackTrace? stackTrace]) {
    developer.log(
      message,
      name: _tag,
      level: 1000,
      error: error,
      stackTrace: stackTrace,
    );
  }
}
