import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:pandesk_android/app/theme/app_theme.dart';
import 'package:pandesk_android/features/files/presentation/video_player/cinema_progress_bar.dart';
import 'package:pandesk_android/features/files/presentation/video_player/player_hud_overlays.dart';
import 'package:pandesk_android/features/files/presentation/video_player/player_icons.dart';

void main() {
  testWidgets(
    'SeekSecondsButton renders >=48dp touch target and honors enabled',
    (tester) async {
      var tapped = 0;
      await tester.pumpWidget(
        MaterialApp(
          theme: AppTheme.dark(),
          home: Scaffold(
            backgroundColor: Colors.black,
            body: Row(
              children: [
                SeekSecondsButton(isForward: false, onTap: () => tapped++),
                SeekSecondsButton(
                  isForward: true,
                  enabled: false,
                  onTap: () => tapped += 10,
                ),
              ],
            ),
          ),
        ),
      );

      final buttons = find.byType(SeekSecondsButton);
      expect(buttons, findsNWidgets(2));
      expect(tester.getSize(buttons.first).width, greaterThanOrEqualTo(48));
      expect(tester.getSize(buttons.first).height, greaterThanOrEqualTo(48));

      await tester.tap(buttons.first);
      await tester.pumpAndSettle();
      expect(tapped, 1);

      await tester.tap(buttons.last);
      await tester.pumpAndSettle();
      expect(tapped, 1);
    },
  );

  testWidgets('MorphingPlayPauseIcon animates cleanly between states', (
    tester,
  ) async {
    await tester.pumpWidget(
      const MaterialApp(
        home: Scaffold(
          backgroundColor: Colors.black,
          body: Center(child: MorphingPlayPauseIcon(isPlaying: false)),
        ),
      ),
    );
    expect(find.byType(MorphingPlayPauseIcon), findsOneWidget);

    await tester.pumpWidget(
      const MaterialApp(
        home: Scaffold(
          backgroundColor: Colors.black,
          body: Center(child: MorphingPlayPauseIcon(isPlaying: true)),
        ),
      ),
    );
    await tester.pump(const Duration(milliseconds: 110));
    await tester.pumpAndSettle();
    expect(find.byType(MorphingPlayPauseIcon), findsOneWidget);
  });

  testWidgets('CinemaProgressBar commits seek only once on drag end', (
    tester,
  ) async {
    final commits = <Duration>[];
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          backgroundColor: Colors.black,
          body: Center(
            child: SizedBox(
              width: 300,
              child: CinemaProgressBar(
                position: const Duration(seconds: 30),
                buffered: const Duration(seconds: 90),
                duration: const Duration(minutes: 2),
                onSeekCommit: commits.add,
              ),
            ),
          ),
        ),
      ),
    );

    final bar = find.byType(CinemaProgressBar);
    await tester.drag(bar, const Offset(90, 0));
    await tester.pumpAndSettle();
    expect(commits.length, 1);
    expect(commits.single.inSeconds, greaterThan(60));
  });

  testWidgets('TopFrostedPillHud supports text and progress modes cleanly', (
    tester,
  ) async {
    await tester.pumpWidget(
      const MaterialApp(
        home: Scaffold(
          backgroundColor: Colors.black,
          body: Column(
            children: [
              TopFrostedPillHud(
                text: '2.0x 倍速播放中',
                icon: Icons.fast_forward_rounded,
              ),
              TopFrostedPillHud(
                text: '72%',
                icon: Icons.volume_up_rounded,
                progress: 0.72,
              ),
            ],
          ),
        ),
      ),
    );
    expect(find.text('2.0x 倍速播放中'), findsOneWidget);
    expect(find.text('72%'), findsOneWidget);
  });
}
