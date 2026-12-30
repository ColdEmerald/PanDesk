import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:pandesk_android/app/theme/app_theme.dart';

/// 基线验证：模拟粗粒度 ChangeNotifier 每次传输轮询触发整个外壳重建 vs 细粒度 ValueNotifier 局部重建。
void main() {
  testWidgets('Coarse notifyListeners rebuilds shell on every idle poll', (
    tester,
  ) async {
    var shellBuilds = 0;
    final notifier = _CoarsePollingController();

    await tester.pumpWidget(
      MaterialApp(
        theme: AppTheme.dark(),
        home: ListenableBuilder(
          listenable: notifier,
          builder: (_, _) {
            shellBuilds++;
            return Text('idle:${notifier.count}');
          },
        ),
      ),
    );
    shellBuilds = 0;

    for (var i = 0; i < 10; i++) {
      notifier.pollIdle();
      await tester.pump();
    }
    // 基线：10 次空闲轮询触发 10 次全壳重建
    expect(shellBuilds, 10);
  });

  testWidgets('Fine-grained ValueNotifier triggers 0 shell rebuilds on idle', (
    tester,
  ) async {
    var shellBuilds = 0;
    final activeCount = ValueNotifier<int>(0);
    final transferTick = ValueNotifier<int>(0);

    await tester.pumpWidget(
      MaterialApp(
        theme: AppTheme.dark(),
        home: Builder(
          builder: (_) {
            shellBuilds++;
            return ValueListenableBuilder<int>(
              valueListenable: activeCount,
              builder: (_, count, _) => Text('active:$count'),
            );
          },
        ),
      ),
    );
    shellBuilds = 0;

    for (var i = 0; i < 10; i++) {
      // 队列无变化时不更新 activeCount / transferTick
      if (activeCount.value != 0) activeCount.value = 0;
      await tester.pump();
    }
    expect(shellBuilds, 0);
    activeCount.dispose();
    transferTick.dispose();
  });
}

class _CoarsePollingController extends ChangeNotifier {
  int count = 0;
  void pollIdle() {
    notifyListeners();
  }
}
