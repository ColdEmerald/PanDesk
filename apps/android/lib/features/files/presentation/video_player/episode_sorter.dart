import 'package:material_ui/material_ui.dart';

import '../../../../src/rust/dto.dart';

/// 选集视图模式（列表适合长标题网课，宫格适合百集快速选号）。
enum EpisodeViewMode { list, grid }

/// 播放完当前集后的连播策略。
enum EpisodePlayMode {
  sequential,
  singleLoop,
  pauseOnEnd;

  String get label {
    switch (this) {
      case EpisodePlayMode.sequential:
        return '顺序连播';
      case EpisodePlayMode.singleLoop:
        return '单集循环';
      case EpisodePlayMode.pauseOnEnd:
        return '播完暂停';
    }
  }

  IconData get icon {
    switch (this) {
      case EpisodePlayMode.sequential:
        return Icons.playlist_play_rounded;
      case EpisodePlayMode.singleLoop:
        return Icons.repeat_one_rounded;
      case EpisodePlayMode.pauseOnEnd:
        return Icons.pause_circle_outline_rounded;
    }
  }

  EpisodePlayMode get next {
    switch (this) {
      case EpisodePlayMode.sequential:
        return EpisodePlayMode.singleLoop;
      case EpisodePlayMode.singleLoop:
        return EpisodePlayMode.pauseOnEnd;
      case EpisodePlayMode.pauseOnEnd:
        return EpisodePlayMode.sequential;
    }
  }
}

/// 剥离文件名末尾扩展名，仅用于 UI 标题展示（不修改真实文件名）。
String stripFileExtension(String name) {
  final idx = name.lastIndexOf('.');
  if (idx <= 0 || idx == name.length - 1) return name;
  return name.substring(0, idx);
}

/// 提取文件名扩展名的大写微标签（如 `MP4` / `MKV`）。
String extractFileExtBadge(String name) {
  final idx = name.lastIndexOf('.');
  if (idx < 0 || idx == name.length - 1) return 'VIDEO';
  final ext = name.substring(idx + 1).trim();
  if (ext.isEmpty) return 'VIDEO';
  return ext.toUpperCase();
}

const Map<String, int> _chineseDigits = <String, int>{
  '零': 0,
  '〇': 0,
  '一': 1,
  '二': 2,
  '两': 2,
  '三': 3,
  '四': 4,
  '五': 5,
  '六': 6,
  '七': 7,
  '八': 8,
  '九': 9,
};

final RegExp _chineseEpisodePattern = RegExp(r'第([零〇一二两三四五六七八九十百]+)');

int? _parseChineseNumeral(String raw) {
  var total = 0;
  var current = 0;
  for (var i = 0; i < raw.length; i++) {
    final ch = raw[i];
    if (ch == '百') {
      final base = current == 0 ? 1 : current;
      total += base * 100;
      current = 0;
    } else if (ch == '十') {
      final base = current == 0 ? 1 : current;
      total += base * 10;
      current = 0;
    } else {
      final d = _chineseDigits[ch];
      if (d == null) return null;
      current = d;
    }
  }
  final result = total + current;
  if (result <= 0 || result > 999) return null;
  return result;
}

String _normalizeChineseEpisodeKey(String input) {
  if (!input.contains('第')) return input;
  return input.replaceAllMapped(_chineseEpisodePattern, (match) {
    final numText = match.group(1);
    if (numText == null) return match.group(0)!;
    final parsed = _parseChineseNumeral(numText);
    if (parsed == null) return match.group(0)!;
    return '第$parsed';
  });
}

bool _isAsciiDigit(int codeUnit) => codeUnit >= 0x30 && codeUnit <= 0x39;

/// 纯 Dart 零依赖自然排序比较器：
/// - 兼容 `第[一二三...十百]+` 中文集数与阿拉伯数字混排；
/// - 连续数字段按「去前导零有效长度 -> 逐位字典序」比较，免疫 64 位整数溢出；
/// - 非数字段忽略大小写比较。
int compareNaturalNames(String a, String b) {
  final ka = _normalizeChineseEpisodeKey(a).toLowerCase();
  final kb = _normalizeChineseEpisodeKey(b).toLowerCase();
  final lenA = ka.length;
  final lenB = kb.length;
  var ia = 0;
  var ib = 0;

  while (ia < lenA && ib < lenB) {
    final ca = ka.codeUnitAt(ia);
    final cb = kb.codeUnitAt(ib);

    if (_isAsciiDigit(ca) && _isAsciiDigit(cb)) {
      final startA = ia;
      final startB = ib;
      while (ia < lenA && _isAsciiDigit(ka.codeUnitAt(ia))) {
        ia++;
      }
      while (ib < lenB && _isAsciiDigit(kb.codeUnitAt(ib))) {
        ib++;
      }

      // 跳过前导零比较数值大小
      var nzA = startA;
      while (nzA < ia && ka.codeUnitAt(nzA) == 0x30) {
        nzA++;
      }
      var nzB = startB;
      while (nzB < ib && kb.codeUnitAt(nzB) == 0x30) {
        nzB++;
      }

      final sigLenA = ia - nzA;
      final sigLenB = ib - nzB;
      if (sigLenA != sigLenB) {
        return sigLenA < sigLenB ? -1 : 1;
      }

      for (var k = 0; k < sigLenA; k++) {
        final da = ka.codeUnitAt(nzA + k);
        final db = kb.codeUnitAt(nzB + k);
        if (da != db) {
          return da < db ? -1 : 1;
        }
      }

      // 数值相同（如 02 vs 2）时按原始数字长度做稳定次级排序
      final rawLenA = ia - startA;
      final rawLenB = ib - startB;
      if (rawLenA != rawLenB) {
        return rawLenA < rawLenB ? -1 : 1;
      }
      continue;
    }

    if (ca != cb) {
      return ca < cb ? -1 : 1;
    }
    ia++;
    ib++;
  }

  if (lenA != lenB) return lenA < lenB ? -1 : 1;
  return a.compareTo(b);
}

/// 返回按文件名自然排序（正序）的新视频列表，不修改原入参。
List<FileEntryDto> sortEpisodesNaturally(List<FileEntryDto> raw) {
  final copy = List<FileEntryDto>.of(raw);
  copy.sort((a, b) => compareNaturalNames(a.name, b.name));
  return copy;
}
