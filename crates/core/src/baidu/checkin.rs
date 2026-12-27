//! 百度网盘每日签到、成长值查询与每日答题任务接口封装。
//!
//! 严禁在任何日志或错误消息中输出 `Cookie` 或 `BDUSS` 原文。

use reqwest::Client;
use serde_json::Value;

use crate::auth::SessionCredentials;
use crate::baidu::client::build_sensitive_cookie_header;
use crate::baidu::client::sanitize_reqwest_error;
use crate::baidu::endpoints::BaiduEndpoints;
use crate::baidu::endpoints::DEFAULT_APP_ID;
use crate::baidu::profile::WarmedPanSession;
use crate::baidu::profile::build_pan_web_cookie;
use crate::error::CoreError;
use crate::model::CheckinOutcome;
use crate::model::DailyQuestionOutcome;
use crate::model::GrowthInfo;

/// 成长任务页统一 Referer。
const GROWTH_TASK_REFERER: &str = "https://pan.baidu.com/wap/svip/growth/task";

/// 移动端 WebView User-Agent（签到与答题接口要求）。
const MOBILE_CHECKIN_UA: &str = "Mozilla/5.0 (Linux; Android 11; Pixel 5) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/90.0.4430.91 Mobile Safari/537.36";

fn json_u64_opt(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_i64().and_then(|v| u64::try_from(v).ok()))
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
}

fn json_u32_opt(value: &Value) -> Option<u32> {
    json_u64_opt(value).and_then(|v| u32::try_from(v).ok())
}

fn json_string_opt(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| value.as_u64().map(|n| n.to_string()))
        .or_else(|| value.as_i64().map(|n| n.to_string()))
}

fn check_session_expired(json: &Value, context: &str) -> Result<(), CoreError> {
    let code = json["errno"]
        .as_i64()
        .or_else(|| json["error_code"].as_i64())
        .unwrap_or(0);
    if matches!(code, -6 | 110 | 111) {
        return Err(CoreError::SessionExpired(format!(
            "{context}：登录状态已过期（code={code}）"
        )));
    }
    Ok(())
}

/// 查询当前账号会员等级与成长值信息。
///
/// # Errors
/// 会话失效或网络/解析失败时返回对应 `CoreError`。
pub async fn fetch_growth_info(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
) -> Result<GrowthInfo, CoreError> {
    let app_id_str = DEFAULT_APP_ID.to_string();
    let cookie = build_sensitive_cookie_header(&build_pan_web_cookie(credentials, warmed))?;
    let resp = client
        .get(&endpoints.membership_growth)
        .query(&[
            ("app_id", app_id_str.as_str()),
            ("web", "5"),
            ("method", "query"),
        ])
        .header("Cookie", cookie)
        .header("User-Agent", MOBILE_CHECKIN_UA)
        .header("Referer", GROWTH_TASK_REFERER)
        .header("X-Requested-With", "XMLHttpRequest")
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("查询会员成长值失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析会员成长值响应失败", &err))?;

    check_session_expired(&json, "查询会员成长值失败")?;

    let level_info = json
        .get("level_info")
        .or_else(|| json.get("user_info"))
        .unwrap_or(&json);
    let reminder = json.get("reminder").unwrap_or(&json);
    let current_level = json_u32_opt(&json["current_level"])
        .or_else(|| json_u32_opt(&level_info["current_level"]))
        .or_else(|| json_u32_opt(&reminder["current_level"]));
    let current_value = json_u64_opt(&json["current_value"])
        .or_else(|| json_u64_opt(&level_info["current_value"]))
        .or_else(|| json_u64_opt(&reminder["current_value"]));
    let level_msg = json_string_opt(&json["level_msg"])
        .or_else(|| json_string_opt(&level_info["level_msg"]))
        .or_else(|| json_string_opt(&reminder["level_msg"]));

    let top_keys: Vec<&str> = json
        .as_object()
        .map(|obj| obj.keys().map(String::as_str).collect())
        .unwrap_or_default();
    tracing::debug!(
        current_level = ?current_level,
        current_value = ?current_value,
        top_keys = ?top_keys,
        "会员成长值查询完成"
    );

    Ok(GrowthInfo {
        current_level,
        current_value,
        level_msg,
    })
}

/// 执行百度网盘每日签到，并尽力附带刷新会员成长值信息。
///
/// # Errors
/// 会话失效或网络/解析失败时返回对应 `CoreError`。
pub async fn perform_daily_checkin(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
) -> Result<CheckinOutcome, CoreError> {
    let app_id_str = DEFAULT_APP_ID.to_string();
    let cookie = build_sensitive_cookie_header(&build_pan_web_cookie(credentials, warmed))?;
    let resp = client
        .get(&endpoints.membership_level)
        .query(&[
            ("app_id", app_id_str.as_str()),
            ("web", "5"),
            ("method", "signin"),
        ])
        .header("Cookie", cookie)
        .header("User-Agent", MOBILE_CHECKIN_UA)
        .header("Referer", GROWTH_TASK_REFERER)
        .header("X-Requested-With", "XMLHttpRequest")
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("每日签到请求失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析每日签到响应失败", &err))?;

    check_session_expired(&json, "每日签到失败")?;

    let error_code = json["error_code"]
        .as_i64()
        .or_else(|| json["errno"].as_i64())
        .unwrap_or(0);
    let error_msg = json["error_msg"]
        .as_str()
        .or_else(|| json["show_msg"].as_str())
        .unwrap_or_default()
        .trim()
        .to_owned();
    let points = json_u64_opt(&json["points"])
        .or_else(|| json_u64_opt(&json["data"]["points"]))
        .or_else(|| json_u64_opt(&json["result"]["points"]));

    let lower_msg = error_msg.to_ascii_lowercase();
    let already_signed_today = error_code == 421_001
        || lower_msg.contains("repeat")
        || error_msg.contains("已签到")
        || error_msg.contains("重复");

    let (signed_in, message) = if already_signed_today {
        (true, "今日已签到".to_owned())
    } else if error_code == 0 {
        let msg = match points {
            Some(pts) if pts > 0 => format!("今日签到成功，获得 {pts} 成长值"),
            _ => "今日签到成功".to_owned(),
        };
        (true, msg)
    } else {
        let msg = if error_msg.is_empty() {
            format!("签到未完成（code={error_code}）")
        } else {
            format!("{error_msg}（code={error_code}）")
        };
        (false, msg)
    };

    let top_keys: Vec<&str> = json
        .as_object()
        .map(|obj| obj.keys().map(String::as_str).collect())
        .unwrap_or_default();
    tracing::debug!(top_keys = ?top_keys, "每日签到接口响应字段");
    tracing::info!(
        error_code,
        signed_in,
        already_signed_today,
        points = ?points,
        "每日签到接口返回"
    );

    let growth = fetch_growth_info(client, endpoints, credentials, warmed)
        .await
        .ok();

    Ok(CheckinOutcome {
        signed_in,
        already_signed_today,
        gained_points: points,
        message,
        growth,
    })
}

/// 执行百度网盘每日答题成长任务（自动拉取题目并提交答案）。
///
/// # Errors
/// 会话失效或网络/解析失败时返回对应 `CoreError`。
pub async fn run_daily_question_task(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
) -> Result<DailyQuestionOutcome, CoreError> {
    let app_id_str = DEFAULT_APP_ID.to_string();
    let cookie = build_sensitive_cookie_header(&build_pan_web_cookie(credentials, warmed))?;
    let q_resp = client
        .get(&endpoints.daily_question)
        .query(&[("app_id", app_id_str.as_str()), ("web", "5")])
        .header("Cookie", cookie.clone())
        .header("User-Agent", MOBILE_CHECKIN_UA)
        .header("Referer", GROWTH_TASK_REFERER)
        .header("X-Requested-With", "XMLHttpRequest")
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("获取每日答题题目失败", &err))?;

    let q_json: Value = q_resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析每日答题题目失败", &err))?;

    check_session_expired(&q_json, "获取每日答题失败")?;

    let ask_id =
        json_string_opt(&q_json["ask_id"]).or_else(|| json_string_opt(&q_json["data"]["ask_id"]));
    let answer =
        json_string_opt(&q_json["answer"]).or_else(|| json_string_opt(&q_json["data"]["answer"]));

    let (Some(ask_id), Some(answer)) = (ask_id, answer) else {
        let hint = json_string_opt(&q_json["show_msg"])
            .or_else(|| json_string_opt(&q_json["error_msg"]))
            .unwrap_or_else(|| "今日答题已完成或暂无可用题目".to_owned());
        tracing::info!(
            succeeded = true,
            question_available = false,
            gained_score = ?Option::<u64>::None,
            "每日答题任务无可作答题目"
        );
        return Ok(DailyQuestionOutcome {
            succeeded: true,
            gained_score: None,
            message: hint,
        });
    };

    let a_resp = client
        .get(&endpoints.answer_question)
        .query(&[
            ("app_id", app_id_str.as_str()),
            ("web", "5"),
            ("ask_id", ask_id.as_str()),
            ("answer", answer.as_str()),
        ])
        .header("Cookie", cookie)
        .header("User-Agent", MOBILE_CHECKIN_UA)
        .header("Referer", GROWTH_TASK_REFERER)
        .header("X-Requested-With", "XMLHttpRequest")
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("提交每日答题失败", &err))?;

    let a_json: Value = a_resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析每日答题结果失败", &err))?;

    check_session_expired(&a_json, "提交每日答题失败")?;

    let score = json_u64_opt(&a_json["score"]).or_else(|| json_u64_opt(&a_json["data"]["score"]));
    let show_msg =
        json_string_opt(&a_json["show_msg"]).or_else(|| json_string_opt(&a_json["error_msg"]));
    let error_code = a_json["errno"]
        .as_i64()
        .or_else(|| a_json["error_code"].as_i64())
        .unwrap_or(0);

    let lower_show = show_msg
        .as_deref()
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let already_answered = error_code == 9502
        || lower_show.contains("exceeded limit")
        || show_msg.as_deref().is_some_and(|m| m.contains("上限"));

    let succeeded = already_answered || error_code == 0 || score.is_some();
    let message = if already_answered {
        "今日答题已完成".to_owned()
    } else {
        match (score, show_msg) {
            (Some(s), _) if s > 0 => format!("每日答题完成，获得 {s} 成长值"),
            (_, Some(msg)) => msg,
            _ if succeeded => "每日答题已完成".to_owned(),
            _ => format!("每日答题未完成（code={error_code}）"),
        }
    };

    tracing::info!(
        succeeded,
        already_answered,
        question_available = true,
        gained_score = ?score,
        error_code,
        "每日答题任务提交完成"
    );

    Ok(DailyQuestionOutcome {
        succeeded,
        gained_score: score,
        message,
    })
}
