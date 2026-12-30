import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../features/files/presentation/files_page.dart';
import '../features/settings/presentation/account_settings_page.dart';
import '../features/shares/presentation/shares_page.dart';
import '../features/transfers/presentation/transfers_page.dart';
import 'app_controller.dart';
import 'theme/app_theme.dart';
import 'theme/app_tokens.dart';

/// PanDesk Android 移动端主外壳（Edge-to-Edge + 拇指区四栏底部导航 + 返回键分层拦截）。
class PanDeskShell extends StatefulWidget {
  /// 构造主外壳。
  const PanDeskShell({super.key, required this.controller});

  final AppController controller;

  @override
  State<PanDeskShell> createState() => _PanDeskShellState();
}

class _PanDeskShellState extends State<PanDeskShell> {
  int _tabIndex = 0;
  DateTime? _lastBackPress;
  double _contentOpacity = 1.0;
  bool Function()? _filesBackHandler;

  void _selectTab(int index) {
    if (_tabIndex == index) return;
    HapticFeedback.selectionClick();
    setState(() {
      _tabIndex = index;
      _contentOpacity = 0.88;
    });
    widget.controller.setTransferTabVisible(index == 1);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      setState(() => _contentOpacity = 1.0);
    });
  }

  void _handlePopAttempt() {
    if (_tabIndex == 0 && (_filesBackHandler?.call() ?? false)) {
      return;
    }
    if (_tabIndex != 0) {
      _selectTab(0);
      return;
    }
    final now = DateTime.now();
    if (_lastBackPress == null ||
        now.difference(_lastBackPress!) > const Duration(seconds: 2)) {
      _lastBackPress = now;
      ScaffoldMessenger.of(context)
        ..hideCurrentSnackBar()
        ..showSnackBar(
          const SnackBar(
            content: Text('再按一次退出 PanDesk'),
            duration: Duration(seconds: 2),
          ),
        );
      return;
    }
    SystemNavigator.pop();
  }

  @override
  Widget build(BuildContext context) {
    final brightness = Theme.of(context).brightness;
    final tokens = context.tokens;

    return AnnotatedRegion<SystemUiOverlayStyle>(
      value: AppTheme.overlayStyleFor(brightness),
      child: ListenableBuilder(
        listenable: widget.controller,
        builder: (context, _) {
          if (!widget.controller.initialized) {
            return Scaffold(
              body: SafeArea(
                child: Center(
                  child: Padding(
                    padding: const EdgeInsets.all(AppSpacing.xl),
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Image.asset(
                          'assets/icons/app_logo.png',
                          width: 72,
                          height: 72,
                        ),
                        const SizedBox(height: AppSpacing.l),
                        if (widget.controller.initError != null) ...[
                          Text(
                            '核心引擎初始化失败',
                            style: Theme.of(context).textTheme.titleMedium,
                          ),
                          const SizedBox(height: AppSpacing.s),
                          Text(
                            widget.controller.initError!,
                            textAlign: TextAlign.center,
                            style: Theme.of(context).textTheme.bodySmall
                                ?.copyWith(color: tokens.danger),
                          ),
                          const SizedBox(height: AppSpacing.l),
                          FilledButton(
                            onPressed: widget.controller.bootstrap,
                            child: const Text('重试初始化'),
                          ),
                        ] else ...[
                          const CircularProgressIndicator(),
                          const SizedBox(height: AppSpacing.m),
                          Text(
                            '正在加载 PanDesk 共享核心...',
                            style: Theme.of(context).textTheme.bodySmall
                                ?.copyWith(color: tokens.textDim),
                          ),
                        ],
                      ],
                    ),
                  ),
                ),
              ),
            );
          }

          return PopScope(
            canPop: false,
            onPopInvokedWithResult: (didPop, _) {
              if (didPop) return;
              _handlePopAttempt();
            },
            child: Scaffold(
              body: AnimatedOpacity(
                opacity: _contentOpacity,
                duration: AppMotion.resolveDuration(
                  context,
                  const Duration(milliseconds: 150),
                ),
                curve: AppMotion.decelerate,
                child: IndexedStack(
                  index: _tabIndex,
                  children: <Widget>[
                    FilesPage(
                      controller: widget.controller,
                      registerBackHandler: (handler) =>
                          _filesBackHandler = handler,
                    ),
                    TransfersPage(controller: widget.controller),
                    SharesPage(controller: widget.controller),
                    AccountSettingsPage(controller: widget.controller),
                  ],
                ),
              ),
              bottomNavigationBar: DecoratedBox(
                decoration: BoxDecoration(
                  border: Border(
                    top: BorderSide(color: tokens.borderHighlight, width: 1),
                  ),
                ),
                child: NavigationBar(
                  selectedIndex: _tabIndex,
                  onDestinationSelected: _selectTab,
                  destinations: <NavigationDestination>[
                    const NavigationDestination(
                      icon: Icon(Icons.folder_outlined),
                      selectedIcon: Icon(Icons.folder_rounded),
                      label: '文件',
                    ),
                    NavigationDestination(
                      icon: ValueListenableBuilder<int>(
                        valueListenable:
                            widget.controller.activeTransferCountNotifier,
                        builder: (_, count, child) => Badge(
                          isLabelVisible: count > 0,
                          label: Text('$count'),
                          child: child,
                        ),
                        child: const Icon(Icons.swap_vert_outlined),
                      ),
                      selectedIcon: ValueListenableBuilder<int>(
                        valueListenable:
                            widget.controller.activeTransferCountNotifier,
                        builder: (_, count, child) => Badge(
                          isLabelVisible: count > 0,
                          label: Text('$count'),
                          child: child,
                        ),
                        child: const Icon(Icons.swap_vert_rounded),
                      ),
                      label: '传输',
                    ),
                    const NavigationDestination(
                      icon: Icon(Icons.share_outlined),
                      selectedIcon: Icon(Icons.share_rounded),
                      label: '分享',
                    ),
                    const NavigationDestination(
                      icon: Icon(Icons.person_outline_rounded),
                      selectedIcon: Icon(Icons.person_rounded),
                      label: '我的',
                    ),
                  ],
                ),
              ),
            ),
          );
        },
      ),
    );
  }
}
