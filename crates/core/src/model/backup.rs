//! 自动备份规则与状态模型。

use serde::Deserialize;
use serde::Serialize;
use uuid::Uuid;

use crate::model::AccountId;
use crate::model::RemotePath;

/// 自动备份规则 ID Newtype。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BackupRuleId(Uuid);

impl BackupRuleId {
    /// 生成新的备份规则 ID。
    #[must_use]
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for BackupRuleId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for BackupRuleId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// 备份同步模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupMode {
    /// 仅本地上传到云端（单向增量备份）。
    #[default]
    UploadOnly,
    /// 云端镜像到本地。
    DownloadOnly,
    /// 双向同步。
    TwoWay,
}

impl BackupMode {
    /// 返回面向界面的中文模式标签。
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::UploadOnly => "单向增量上传",
            Self::DownloadOnly => "云端镜像下载",
            Self::TwoWay => "双向同步",
        }
    }
}

/// 备份规则当前运行状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupStatus {
    /// 空闲待命。
    #[default]
    Idle,
    /// 正在扫描或监听变更。
    Watching,
    /// 正在同步文件。
    Syncing,
    /// 已暂停。
    Paused,
    /// 出现错误。
    Error,
}

impl BackupStatus {
    /// 返回面向界面的中文状态标签。
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Idle => "待命中",
            Self::Watching => "监听中",
            Self::Syncing => "扫描同步中",
            Self::Paused => "已暂停",
            Self::Error => "同步异常",
        }
    }
}

/// 单条自动备份规则。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupRule {
    /// 规则 ID。
    pub id: BackupRuleId,
    /// 规则名称。
    pub name: String,
    /// 可选绑定的百度账号 ID；留空时使用当前活跃账号。
    #[serde(default)]
    pub account_id: Option<AccountId>,
    /// 本地目录路径。
    pub local_dir: String,
    /// 网盘目标路径。
    pub remote_dir: RemotePath,
    /// 同步模式。
    #[serde(default)]
    pub mode: BackupMode,
    /// 是否开启端侧加密上传。
    #[serde(default)]
    pub encrypt: bool,
    /// 是否启用该规则。
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 单条规则轮询间隔（秒）；`0` 表示沿用全局默认轮询间隔。
    #[serde(default)]
    pub poll_interval_secs: u64,
    /// 排除规则模式（支持精确名与 `*` 通配符）。
    #[serde(default)]
    pub exclude_patterns: Vec<String>,
    /// 当前运行状态。
    #[serde(default)]
    pub status: BackupStatus,
    /// 最近一次完成增量扫描的 Unix 时间戳（秒）。
    #[serde(default)]
    pub last_sync_at: Option<i64>,
    /// 最近一次扫描新入队上传的文件数量。
    #[serde(default)]
    pub last_synced_files: u64,
    /// 当前同步基线已追踪的文件总数。
    #[serde(default)]
    pub total_tracked_files: u64,
    /// 最近一次失败原因（成功同步后清空）。
    #[serde(default)]
    pub last_error: Option<String>,
}

const fn default_true() -> bool {
    true
}

/// 单次执行备份规则后的扫描与入队摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupRunSummary {
    /// 规则 ID。
    pub rule_id: BackupRuleId,
    /// 规则名称。
    pub rule_name: String,
    /// 本次扫描到的有效本地文件总数（已排除忽略项）。
    pub scanned_files: usize,
    /// 本次新增或发生变更、实际入队上传的文件数。
    pub enqueued_files: usize,
    /// 因未变化而跳过的文件数。
    pub skipped_files: usize,
}

/// 解析逗号/换行分隔的排除规则文本，自动去空白与去重。
#[must_use]
pub fn parse_exclude_patterns(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for token in raw.split([',', '，', ';', '\n', '\r']) {
        let trimmed = token.trim();
        if !trimmed.is_empty() && !out.iter().any(|existing: &String| existing == trimmed) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

/// 返回推荐的默认排除规则列表。
#[must_use]
pub fn default_exclude_patterns() -> Vec<String> {
    vec![
        "*.tmp".to_owned(),
        "*.part".to_owned(),
        "~$*".to_owned(),
        ".git".to_owned(),
        "node_modules".to_owned(),
        "Thumbs.db".to_owned(),
    ]
}

/// 判断相对路径（以 `/` 分隔）是否命中某条排除规则（支持目录/文件名精确匹配与 `*` 通配符）。
#[must_use]
pub fn matches_exclude_pattern(rel_posix_path: &str, pattern: &str) -> bool {
    let pat = pattern.trim().replace('\\', "/");
    let pat = pat.trim_matches('/');
    if pat.is_empty() {
        return false;
    }
    let normalized = rel_posix_path.trim_matches('/');
    if normalized.is_empty() {
        return false;
    }
    if pat.contains('/') {
        return wildcard_match_ci(normalized, pat);
    }
    normalized
        .split('/')
        .any(|segment| wildcard_match_ci(segment, pat))
}

fn wildcard_match_ci(text: &str, pattern: &str) -> bool {
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let (mut ti, mut pi) = (0_usize, 0_usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0_usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            ti += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(star) = star_idx {
            pi = star + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclude_pattern_matches_segments_wildcards_and_paths() {
        assert!(matches_exclude_pattern("notes/draft.tmp", "*.tmp"));
        assert!(matches_exclude_pattern("docs/~$report.docx", "~$*"));
        assert!(matches_exclude_pattern("repo/.git/HEAD", ".git"));
        assert!(matches_exclude_pattern(
            "web/node_modules/pkg/index.js",
            "node_modules"
        ));
        assert!(matches_exclude_pattern("sub/cache/a.dat", "sub/cache/*"));
        assert!(!matches_exclude_pattern("notes/final.pdf", "*.tmp"));
        assert!(!matches_exclude_pattern("notes/git_guide.md", ".git"));
    }

    #[test]
    fn parse_exclude_patterns_splits_and_deduplicates() {
        let parsed = parse_exclude_patterns(" *.tmp , .git，*.tmp; node_modules \n Thumbs.db ");
        assert_eq!(parsed, vec!["*.tmp", ".git", "node_modules", "Thumbs.db"]);
    }
}
