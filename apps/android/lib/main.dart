import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:media_kit/media_kit.dart';

import 'app/app_controller.dart';
import 'app/pandesk_shell.dart';
import 'app/theme/app_theme.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  MediaKit.ensureInitialized();
  await SystemChrome.setEnabledSystemUIMode(SystemUiMode.edgeToEdge);
  runApp(const PanDeskAndroidApp());
}

/// PanDesk Android 应用根组件。
class PanDeskAndroidApp extends StatefulWidget {
  /// 构造应用根组件。
  const PanDeskAndroidApp({super.key});

  @override
  State<PanDeskAndroidApp> createState() => _PanDeskAndroidAppState();
}

class _PanDeskAndroidAppState extends State<PanDeskAndroidApp> {
  final AppController _controller = AppController();

  @override
  void initState() {
    super.initState();
    unawaited(_controller.bootstrap());
  }

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: _controller,
      builder: (context, _) {
        return MaterialApp(
          title: 'PanDesk',
          debugShowCheckedModeBanner: false,
          themeMode: _controller.themeMode,
          theme: AppTheme.light(),
          darkTheme: AppTheme.dark(),
          home: PanDeskShell(controller: _controller),
        );
      },
    );
  }
}
