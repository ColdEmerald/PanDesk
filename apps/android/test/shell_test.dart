import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:pandesk_android/app/theme/app_theme.dart';
import 'package:pandesk_android/app/theme/app_tokens.dart';
import 'package:pandesk_android/core/widgets/empty_state_view.dart';
import 'package:pandesk_android/core/widgets/file_type_badge.dart';

void main() {
  testWidgets('EmptyStateView renders action CTA with >=48dp touch target', (
    tester,
  ) async {
    var tapped = false;
    await tester.pumpWidget(
      MaterialApp(
        theme: AppTheme.dark(),
        home: Scaffold(
          body: EmptyStateView(
            icon: Icons.cloud_queue_rounded,
            title: '欢迎使用 PanDesk',
            subtitle: '请先登录百度网盘账号',
            actionLabel: '立即登录',
            onAction: () => tapped = true,
          ),
        ),
      ),
    );

    final button = find.widgetWithText(FilledButton, '立即登录');
    expect(button, findsOneWidget);
    final size = tester.getSize(button);
    expect(size.height, greaterThanOrEqualTo(AppSpacing.minTouchTarget));

    await tester.tap(button);
    expect(tapped, isTrue);
  });

  testWidgets('FileTypeBadge distinguishes encrypted, dir, and media files', (
    tester,
  ) async {
    await tester.pumpWidget(
      MaterialApp(
        theme: AppTheme.dark(),
        home: const Scaffold(
          body: Row(
            children: [
              FileTypeBadge(category: 'folder', isDir: true),
              FileTypeBadge(category: 'image', isDir: false),
              FileTypeBadge(category: 'other', isDir: false, isEncrypted: true),
            ],
          ),
        ),
      ),
    );

    expect(find.byIcon(Icons.folder_rounded), findsOneWidget);
    expect(find.byIcon(Icons.image_rounded), findsOneWidget);
    expect(find.byIcon(Icons.enhanced_encryption_rounded), findsOneWidget);
  });
}
