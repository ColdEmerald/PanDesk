import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:pandesk_android/app/theme/app_theme.dart';
import 'package:pandesk_android/app/theme/app_tokens.dart';
import 'package:pandesk_android/core/formatters.dart';
import 'package:pandesk_android/features/files/presentation/files_page.dart';

void main() {
  group('AppFormatters', () {
    test('formats byte sizes cleanly across units', () {
      expect(AppFormatters.formatBytes(0), '0 B');
      expect(AppFormatters.formatBytes(512), '512 B');
      expect(AppFormatters.formatBytes(1024), '1.00 KB');
      expect(AppFormatters.formatBytes(1024 * 1024 * 5), '5.00 MB');
      expect(AppFormatters.formatBytes(1024 * 1024 * 1024 * 2), '2.00 GB');
    });

    test('formats speed and basename safely', () {
      expect(AppFormatters.formatSpeed(0), '0 B/s');
      expect(AppFormatters.formatSpeed(2 * 1024 * 1024), '2.00 MB/s');
      expect(AppFormatters.basename('/'), '全部文件');
      expect(AppFormatters.basename('/资料/报告.pdf'), '报告.pdf');
    });
  });

  group('AppTheme', () {
    test('registers dark and light AppTokens matching design-tokens.json', () {
      final darkTheme = AppTheme.dark();
      final lightTheme = AppTheme.light();

      final darkTokens = darkTheme.extension<AppTokens>();
      final lightTokens = lightTheme.extension<AppTokens>();

      expect(darkTokens, isNotNull);
      expect(lightTokens, isNotNull);
      expect(darkTokens!.canvas, const Color(0xFF0F1114));
      expect(darkTokens.accent, const Color(0xFF4F8EF7));
      expect(lightTokens!.canvas, const Color(0xFFF1F3F6));
      expect(lightTokens.accent, const Color(0xFF3B7DF0));
    });
  });

  group('FileLayoutMode', () {
    test('roundtrips all layout storage keys and falls back to list', () {
      for (final mode in FileLayoutMode.values) {
        expect(FileLayoutMode.fromStorageKey(mode.storageKey), mode);
      }
      expect(FileLayoutMode.fromStorageKey(null), FileLayoutMode.list);
      expect(FileLayoutMode.fromStorageKey('unknown'), FileLayoutMode.list);
      expect(FileLayoutMode.fromStorageKey('  grid  '), FileLayoutMode.grid);
    });
  });
}
