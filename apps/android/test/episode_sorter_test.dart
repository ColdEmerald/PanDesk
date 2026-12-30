import 'package:flutter_test/flutter_test.dart';
import 'package:pandesk_android/features/files/presentation/video_player/episode_sorter.dart';

void main() {
  test('compareNaturalNames orders numeric and Chinese episode titles', () {
    expect(compareNaturalNames('第2课.mp4', '第10课.mp4'), lessThan(0));
    expect(compareNaturalNames('ep2.mp4', 'ep10.mp4'), lessThan(0));
    expect(compareNaturalNames('第二讲 导数.mp4', '第十一讲 积分.mp4'), lessThan(0));
    expect(
      compareNaturalNames('20261230153000.mp4', '20261230153001.mp4'),
      lessThan(0),
    );
    expect(compareNaturalNames('02.mp4', '2.mp4'), greaterThan(0));
  });

  test('stripFileExtension and extractFileExtBadge clean video labels', () {
    expect(stripFileExtension('第01讲 极限.mp4'), '第01讲 极限');
    expect(stripFileExtension('no_extension'), 'no_extension');
    expect(extractFileExtBadge('movie.mkv'), 'MKV');
    expect(extractFileExtBadge('no_extension'), 'VIDEO');
  });
}
