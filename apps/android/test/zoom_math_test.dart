import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:pandesk_android/app/theme/app_theme.dart';
import 'package:pandesk_android/features/files/presentation/file_preview_page.dart';
import 'package:pandesk_android/features/files/presentation/widgets/zoomable_paged_document_view.dart';

void main() {
  test(
    'clampDocumentCameraTranslation keeps zoomed viewport inside bounds',
    () {
      const vp = Size(400, 800);
      // 1.0x 居中无偏移
      final at1x = clampDocumentCameraTranslation(
        tx: 50,
        ty: 100,
        scale: 1.0,
        viewportSize: vp,
        totalDocHeight: 1600,
      );
      expect(at1x.dx, closeTo(0, 0.001));
      expect(at1x.dy, closeTo(0, 0.001));

      // 2.0x 右下超界必须 clamp 到 [vp - scaled, 0]
      final at2x = clampDocumentCameraTranslation(
        tx: -999,
        ty: -9999,
        scale: 2.0,
        viewportSize: vp,
        totalDocHeight: 1600,
      );
      expect(at2x.dx, closeTo(-400, 0.001));
      expect(at2x.dy, closeTo(-2400, 0.001));
    },
  );

  test(
    'clampGalleryImageTranslation prevents black borders on corner zoom',
    () {
      const vp = Size(400, 800);
      // 16:9 横图在竖屏中 fitW=400, fitH=225, oy=287.5
      final clamped = clampGalleryImageTranslation(
        tx: -1000,
        ty: -1000,
        scale: 2.5,
        viewportSize: vp,
        imageNaturalSize: const Size(1600, 900),
      );
      expect(clamped.dx, closeTo(-600, 0.001));
      // 2.5 * 225 = 562.5 <= 800，纵向应保持居中 400 * (1 - 2.5) = -600
      expect(clamped.dy, closeTo(-600, 0.001));
    },
  );

  testWidgets('ZoomablePagedDocumentView renders HUD with page and zoom', (
    tester,
  ) async {
    await tester.pumpWidget(
      MaterialApp(
        theme: AppTheme.dark(),
        home: Scaffold(
          body: ZoomablePagedDocumentView(
            pages: const <DocumentPageMeta>[
              DocumentPageMeta(index: 0, aspectRatio: 0.707),
              DocumentPageMeta(index: 1, aspectRatio: 0.707),
            ],
            pageBuilder: (_, idx, _, _) => Container(color: Colors.white),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('1 / 2'), findsOneWidget);
    expect(find.text('100%'), findsOneWidget);
  });

  testWidgets('ZoomablePagedDocumentView flings smoothly past page 1', (
    tester,
  ) async {
    int latestPage = 0;
    await tester.pumpWidget(
      MaterialApp(
        theme: AppTheme.dark(),
        home: Scaffold(
          body: ZoomablePagedDocumentView(
            pages: List<DocumentPageMeta>.generate(
              10,
              (i) => DocumentPageMeta(index: i, aspectRatio: 0.707),
            ),
            onCurrentPageChanged: (idx) => latestPage = idx,
            pageBuilder: (_, idx, _, _) => Container(color: Colors.white),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('1 / 10'), findsOneWidget);

    await tester.fling(
      find.byType(ZoomablePagedDocumentView),
      const Offset(0, -1800),
      2500,
    );
    await tester.pumpAndSettle();

    expect(latestPage, greaterThanOrEqualTo(2));
    expect(find.text('${latestPage + 1} / 10'), findsOneWidget);
  });
}
