//! 百度网盘每日签到与成长值任务领域模型。

use serde::Deserialize;
use serde::Serialize;

/// 会员等级与成长值信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrowthInfo {
    /// 当前会员等级（若接口返回）。
    pub current_level: Option<u32>,
    /// 当前成长值（若接口返回）。
    pub current_value: Option<u64>,
    /// 等级补充提示（若接口返回）。
    pub level_msg: Option<String>,
}

/// 每日签到执行结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckinOutcome {
    /// 当日是否已处于已签到状态。
    pub signed_in: bool,
    /// 是否为重复签到（今日之前已签）。
    pub already_signed_today: bool,
    /// 本次签到获得的成长值/积分（若接口返回）。
    pub gained_points: Option<u64>,
    /// 面向界面的中文提示文案。
    pub message: String,
    /// 附带刷新的会员成长值信息。
    pub growth: Option<GrowthInfo>,
}

/// 每日答题成长任务执行结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyQuestionOutcome {
    /// 任务是否正常完成（含今日已答完）。
    pub succeeded: bool,
    /// 本次答题获得的成长值/积分（若接口返回）。
    pub gained_score: Option<u64>,
    /// 面向界面的中文提示文案。
    pub message: String,
}

/// 每日签到与成长任务汇总结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyTasksSummary {
    /// 签到结果。
    pub checkin: CheckinOutcome,
    /// 可选每日答题任务结果。
    pub question: Option<DailyQuestionOutcome>,
    /// 最新会员成长值信息。
    pub growth: Option<GrowthInfo>,
}
