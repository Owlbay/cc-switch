//! 额度的展示模型：仓库里的一条快照 → 「要画什么」，不带任何文案。
//!
//! 原始结果有五种形状（[`QuotaRaw`]），每种怎么读出档位、百分比、重置时间、余额、套餐名、
//! 失败原因，只在这里解释一遍。展示面（托盘菜单、托盘面板，以及以后的小组件、状态栏、命令行、
//! 本地 HTTP）拿到的是 [`QuotaPresentation`]：每一行是什么（[`QuotaLineSubject`]）、数值
//! （[`QuotaLineValue`]）、什么时候重置、是不是快用完，外加套餐名、失败类别、查询时间、
//! 给的是不是上一次的结果。各展示面只把它换成自己语言的文字，不再看原始结果。
//!
//! 入口：[`view_for_key`]（按来源键）和 [`view_for_card`]（按供应商卡片），都只读仓库。

use serde::Serialize;

use super::copilot::{CopilotQuota, COPILOT_UNIT_PREMIUM};
use super::failure::QuotaFailureKind;
use super::key::QuotaSourceKey;
use super::source::{resolve, QuotaRuntime};
use super::store::{QuotaEntry, QuotaRaw, QuotaShape, QuotaStore};
use crate::app_config::AppType;
use crate::provider::{Provider, UsageData, UsageResult};
use crate::proxy::providers::copilot_auth::QuotaDetail;
use crate::services::subscription::SubscriptionQuota;
use crate::services::workbuddy_account::quota::WorkBuddyCreditExpiry;

/// 额度剩余不到这个百分比算「快用完」（和前端 `quotaRules.WARN_BELOW_PERCENT` 一致）。
pub const WARN_BELOW_PERCENT: f64 = 20.0;

/// 合并显示的档：周限额的几个别名是一组，Fable 单列；月窗口里 Codex 免费版的 30 天窗口也算
/// （#3651）。只画一行的展示面每组只画用得最多的那一档（[`QuotaViewLine::group_worst`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TierGroup {
    FiveHour,
    Weekly,
    Fable,
    Monthly,
    KimiMonthlyTotal,
    KimiMonthlyCode,
    Credits,
    GeminiPro,
    GeminiFlash,
    GeminiFlashLite,
    Premium,
    /// Antigravity：Gemini、Claude/GPT（共用额度）各有 5 小时和每周两档，Pro 档另有 Argon 每周。
    /// 每档自成一组、各画一行，同主界面卡片（曾按模型合成一组、只画用得多的那档，周限就看不到了）。
    AgyGeminiFiveHour,
    AgyGeminiWeekly,
    AgyThirdPartyFiveHour,
    AgyThirdPartyWeekly,
    AgyArgon,
}

/// 每组认哪些档名；额度行按这里的顺序排。
const TIER_GROUPS: &[(TierGroup, &[&str])] = {
    use crate::services::subscription as s;
    &[
        (TierGroup::FiveHour, &[s::TIER_FIVE_HOUR]),
        (
            TierGroup::Weekly,
            &[
                s::TIER_WEEKLY_LIMIT,
                s::TIER_SEVEN_DAY,
                s::TIER_SEVEN_DAY_OPUS,
                s::TIER_SEVEN_DAY_SONNET,
            ],
        ),
        (TierGroup::Fable, &[s::TIER_SEVEN_DAY_FABLE]),
        (TierGroup::Monthly, &[s::TIER_MONTHLY, s::TIER_THIRTY_DAY]),
        (TierGroup::KimiMonthlyTotal, &[s::TIER_KIMI_MONTHLY_TOTAL]),
        (TierGroup::KimiMonthlyCode, &[s::TIER_KIMI_MONTHLY_CODE]),
        (TierGroup::Credits, &[s::TIER_CREDITS]),
        (TierGroup::GeminiPro, &[s::TIER_GEMINI_PRO]),
        (TierGroup::GeminiFlash, &[s::TIER_GEMINI_FLASH]),
        (TierGroup::GeminiFlashLite, &[s::TIER_GEMINI_FLASH_LITE]),
        (TierGroup::Premium, &["premium"]),
        (
            TierGroup::AgyGeminiFiveHour,
            &[crate::services::subscription_agy::TIER_AGY_GEMINI_FIVE_HOUR],
        ),
        (
            TierGroup::AgyGeminiWeekly,
            &[crate::services::subscription_agy::TIER_AGY_GEMINI_WEEKLY],
        ),
        (
            TierGroup::AgyThirdPartyFiveHour,
            &[crate::services::subscription_agy::TIER_AGY_THIRD_PARTY_FIVE_HOUR],
        ),
        (
            TierGroup::AgyThirdPartyWeekly,
            &[crate::services::subscription_agy::TIER_AGY_THIRD_PARTY_WEEKLY],
        ),
        (
            TierGroup::AgyArgon,
            &[crate::services::subscription_agy::TIER_AGY_GEMINI_ARGON_WEEKLY],
        ),
    ]
};

fn is_known_tier(name: &str) -> bool {
    TIER_GROUPS.iter().any(|(_, names)| names.contains(&name))
}

/// GitHub Copilot 的三项额度。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CopilotItem {
    /// Credits（高级请求，接口里叫 premium_interactions）
    Premium,
    Completions,
    Chat,
}

/// 这一行是什么。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum QuotaLineSubject {
    /// 一个周期窗口：属于哪一组、原始档名（`five_hour`、`30_day`…）
    Tier { group: TierGroup, tier: String },
    /// GitHub Copilot 的一项额度
    Copilot { item: CopilotItem },
    /// 脚本结果里的一条（余额、已用、套餐过期）；`plan_name` 是这一条自己带的套餐名
    Plan { plan_name: Option<String> },
    /// CodeBuddy / WorkBuddy 本周期的套餐积分
    Credits,
    /// CodeBuddy / WorkBuddy 的一笔会到期的积分
    CreditExpiry,
    /// ChatGPT 订阅买的 Codex Credits 余额（额度用完后才扣）
    CreditsBalance,
    /// 订阅的额外用量
    ExtraUsage,
}

/// 这一行的数值。没有比例、不限量、过期这些情况各是一种，不用特殊的浮点数表示。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum QuotaLineValue {
    /// 按比例的额度：已用百分比（原值）、剩余百分比（取整，最小 0）；知道数量时带上
    Percent {
        used_percent: f64,
        left_percent: f64,
        used: Option<f64>,
        remaining: Option<f64>,
        total: Option<f64>,
        unit: Option<String>,
    },
    /// 余额：只知道还剩多少，没有总额可比（欠费时是负数）
    Balance {
        remaining: f64,
        unit: Option<String>,
    },
    /// 只知道用了多少；有上限时带上
    Used {
        used: f64,
        limit: Option<f64>,
        unit: Option<String>,
    },
    /// 不限量；知道用了多少时带上
    Unlimited { used: Option<f64> },
    /// 当前套餐不含这一项
    NotIncluded,
    /// 套餐已过期
    Expired,
    /// 一笔积分：数量和到期时刻（毫秒时间戳；不会过期为 `None`）
    Expiring {
        amount: f64,
        expires_at: Option<i64>,
    },
}

/// 一行额度。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaViewLine {
    pub subject: QuotaLineSubject,
    pub value: QuotaLineValue,
    /// 这一行下次重置的时间（ISO 8601）
    pub resets_at: Option<String>,
    /// 快用完：还有剩余，但不到 [`WARN_BELOW_PERCENT`]。余额没有比例，不算
    pub almost_out: bool,
    /// 已用完（余额为零或欠费也算）
    pub used_up: bool,
    /// 档位行：这一档是不是它那一组里用得最多的。位置紧的展示面（托盘）每组只画这一档；
    /// 逐档列出的展示面不用看它。不是档位的行恒为 `true`
    pub group_worst: bool,
}

/// 百分比怎么取整成「剩余」：四舍五入，最小 0。各展示面写的「剩余 x%」都是这个值。
fn left_percent(used_percent: f64) -> f64 {
    (100.0 - used_percent).round().max(0.0)
}

/// 「快用完」的判断：还有剩余、但不到 [`WARN_BELOW_PERCENT`]。用完时额度本身写「已用完」，
/// 不算快用完。
pub fn is_almost_out(left: f64) -> bool {
    left > 0.0 && left < WARN_BELOW_PERCENT
}

/// 几行里剩得最少的那个（见 [`QuotaViewLine::left_rank`]）；一行都没有时是无穷大。
pub fn worst_left(lefts: impl IntoIterator<Item = f64>) -> f64 {
    lefts.into_iter().fold(f64::INFINITY, f64::min)
}

impl QuotaViewLine {
    fn new(subject: QuotaLineSubject, value: QuotaLineValue) -> Self {
        let mut line = Self {
            subject,
            value,
            resets_at: None,
            almost_out: false,
            used_up: false,
            group_worst: true,
        };
        let left = line.left_rank();
        line.almost_out = is_almost_out(left);
        line.used_up = left <= 0.0 && line.value != QuotaLineValue::Expired;
        line
    }

    /// 按比例的一行，只知道百分比。
    fn percent(subject: QuotaLineSubject, used_percent: f64) -> Self {
        Self::new(
            subject,
            QuotaLineValue::Percent {
                used_percent,
                left_percent: left_percent(used_percent),
                used: None,
                remaining: None,
                total: None,
                unit: None,
            },
        )
    }

    /// 按比例的一行，知道数量：百分比由数量算出。
    fn counted(
        subject: QuotaLineSubject,
        remaining: f64,
        total: f64,
        unit: Option<String>,
    ) -> Self {
        let used_percent = (total - remaining) / total * 100.0;
        Self::new(
            subject,
            QuotaLineValue::Percent {
                used_percent,
                left_percent: left_percent(used_percent),
                used: Some(total - remaining),
                remaining: Some(remaining),
                total: Some(total),
                unit,
            },
        )
    }

    fn resets_at(mut self, resets_at: Option<String>) -> Self {
        self.resets_at = resets_at;
        self
    }

    /// 比较谁剩得少用的剩余量：按比例的行是剩余百分比；余额没有比例，没用完时排最后
    /// （无穷大），用完是 0；只知道已用、不限量、不含的同样排最后；套餐过期排最前（负数）。
    /// 只用来排序和判断快用完 / 已用完，不下发给界面。
    pub fn left_rank(&self) -> f64 {
        match &self.value {
            QuotaLineValue::Percent { left_percent, .. } => *left_percent,
            QuotaLineValue::Balance { remaining, .. } if *remaining <= 0.0 => 0.0,
            QuotaLineValue::Expired => -1.0,
            QuotaLineValue::Balance { .. }
            | QuotaLineValue::Used { .. }
            | QuotaLineValue::Unlimited { .. }
            | QuotaLineValue::NotIncluded
            | QuotaLineValue::Expiring { .. } => f64::INFINITY,
        }
    }
}

/// 这份额度现在画成什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum QuotaViewStatus {
    /// 有额度行可画（[`QuotaPresentation::lines`]）
    Lines,
    /// 没查到：写「额度查询失败」加原因（[`QuotaPresentation::failure`]）
    Failed,
    /// 不显示：没登录、读不到凭据，或查成功但没有认识的额度
    Hidden,
}

/// 最近一次查询为什么没拿到新结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaViewFailure {
    pub kind: QuotaFailureKind,
    /// 取数处给的报错原文（不翻译）；没有时为 `None`
    pub message: Option<String>,
}

/// 一份额度快照的展示模型（与语言无关）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaPresentation {
    pub status: QuotaViewStatus,
    /// 原始结果的形状（诊断用；画的时候不用看它）
    pub shape: QuotaShape,
    /// 要画的行；`status` 不是 `lines` 时为空
    pub lines: Vec<QuotaViewLine>,
    /// 最近一次查询的失败；`None` 表示最近一次是成功的。`status` 为 `lines` 时它也可能有值：
    /// 这次没查成，画的是上一次的结果（见 `stale`）
    pub failure: Option<QuotaViewFailure>,
    /// 套餐名（服务方给的原文）
    pub plan_name: Option<String>,
    /// ChatGPT 订阅存下的额度重置次数；没有这项数据时为 `None`
    pub reset_credits: Option<usize>,
    /// 画的这份额度是什么时候查到的（毫秒时间戳）；没有额度可画时为 `None`
    pub queried_at: Option<i64>,
    /// 这个来源最近一次查成功的时间
    pub last_success_at: Option<i64>,
    /// 这个来源最近一次查询的时间，不论成败
    pub last_attempt_at: i64,
    /// 画的是上一次查到的结果：最近一次没查成（瞬时失败后还在展示窗口内），或这个号现在
    /// 查不了
    pub stale: bool,
}

impl QuotaPresentation {
    /// 仓库里的一条快照现在画成什么。和卡片、托盘原来各自的规则一致：
    /// - 瞬时失败后上一次成功的结果还在展示窗口内：照常画，标 `stale`；过了窗口、或从没
    ///   成功过：按失败；
    /// - 没登录 / 读不到凭据：不显示；其余失败带着类别；
    /// - 查成功但一行都画不出来（档名都不认识、计划不含）：不显示。
    pub fn of_entry(entry: &QuotaEntry, now: i64) -> Self {
        let failure_kind = entry.failure();
        let shown = entry.shown_at(now);
        let raw = shown.unwrap_or(entry.raw());
        // 画的是上一次成功的结果时，结果里没有这次失败的文案
        let message = failure_message(entry.raw());
        let failed = |kind: QuotaFailureKind| Self {
            status: if shown.is_some() && kind == QuotaFailureKind::NoCredentials {
                QuotaViewStatus::Hidden
            } else {
                QuotaViewStatus::Failed
            },
            shape: raw.shape(),
            lines: Vec::new(),
            failure: Some(QuotaViewFailure {
                kind,
                message: message.clone(),
            }),
            plan_name: None,
            reset_credits: None,
            queried_at: None,
            last_success_at: entry.last_success_at(),
            last_attempt_at: entry.last_attempt_at(),
            stale: false,
        };
        if shown.is_none() {
            return failed(failure_kind.unwrap_or(QuotaFailureKind::Transient));
        }
        if !raw.success() {
            return failed(failure_kind.unwrap_or(QuotaFailureKind::ConfigError));
        }
        let lines = lines_of(raw, now);
        let drawn = !lines.is_empty();
        Self {
            status: if drawn {
                QuotaViewStatus::Lines
            } else {
                QuotaViewStatus::Hidden
            },
            shape: raw.shape(),
            failure: failure_kind.map(|kind| QuotaViewFailure { kind, message }),
            plan_name: plan_name(raw),
            reset_credits: reset_credits(raw).filter(|_| drawn),
            queried_at: queried_at(raw).or(entry.last_success_at()),
            last_success_at: entry.last_success_at(),
            last_attempt_at: entry.last_attempt_at(),
            stale: drawn && failure_kind.is_some(),
            lines,
        }
    }
}

/// 一份成功的原始结果要画的行。
fn lines_of(raw: &QuotaRaw, now: i64) -> Vec<QuotaViewLine> {
    match raw {
        QuotaRaw::Subscription(quota) => subscription_lines(quota),
        // coding_plan / balance / 自定义脚本
        QuotaRaw::Script(result) => script_lines(result),
        QuotaRaw::Copilot(quota) => copilot_lines(quota),
        QuotaRaw::Codebuddy(quota) => {
            let credits = Credits {
                total: quota.total,
                remaining: quota.remaining,
                used: quota.used,
                unlimited: quota.unlimited,
                expiries: quota.expiries.as_deref(),
            };
            credits.lines(now)
        }
        QuotaRaw::Workbuddy(quota) => match &quota.snapshot {
            Some(snapshot) => {
                let credits = Credits {
                    total: snapshot.total,
                    remaining: snapshot.remaining,
                    used: snapshot.used,
                    unlimited: snapshot.unlimited,
                    expiries: snapshot.expiries.as_deref(),
                };
                credits.lines(now)
            }
            None => Vec::new(),
        },
    }
}

struct TierEntry<'a> {
    name: &'a str,
    utilization: f64,
    resets_at: Option<String>,
}

/// 已知档位 → 额度行：按组的顺序排，同组的按原来的先后；每组里用得最多的那一档标
/// `group_worst`（并列时取后一个）。不认识的档名、算不出比例的不画。
fn tier_lines(entries: &[TierEntry<'_>]) -> Vec<QuotaViewLine> {
    let mut lines = Vec::new();
    for &(group, names) in TIER_GROUPS {
        let members: Vec<&TierEntry<'_>> = entries
            .iter()
            .filter(|entry| names.contains(&entry.name) && entry.utilization.is_finite())
            .collect();
        let worst = members
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| {
                a.utilization
                    .partial_cmp(&b.utilization)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(index, _)| index);
        for (index, entry) in members.iter().enumerate() {
            let subject = QuotaLineSubject::Tier {
                group,
                tier: entry.name.to_string(),
            };
            let mut line = QuotaViewLine::percent(subject, entry.utilization)
                .resets_at(entry.resets_at.clone());
            line.group_worst = worst == Some(index);
            lines.push(line);
        }
    }
    lines
}

/// 订阅额度：各档，再加 Credits 余额和额外用量（一档都没有时整块不画，这两项也不单独出来）。
fn subscription_lines(quota: &SubscriptionQuota) -> Vec<QuotaViewLine> {
    let entries: Vec<TierEntry<'_>> = quota
        .tiers
        .iter()
        .map(|tier| TierEntry {
            name: tier.name.as_str(),
            utilization: tier.utilization,
            resets_at: tier.resets_at.clone(),
        })
        .collect();
    let mut lines = tier_lines(&entries);
    if lines.is_empty() {
        return lines;
    }
    if let Some(balance) = quota.credits_balance {
        lines.push(QuotaViewLine::new(
            QuotaLineSubject::CreditsBalance,
            QuotaLineValue::Balance {
                remaining: balance,
                unit: None,
            },
        ));
    }
    if let Some(extra) = quota.extra_usage.as_ref().filter(|extra| extra.is_enabled) {
        lines.push(QuotaViewLine::new(
            QuotaLineSubject::ExtraUsage,
            QuotaLineValue::Used {
                used: extra.used_credits.unwrap_or(0.0),
                limit: extra.monthly_limit,
                unit: extra.currency.clone(),
            },
        ));
    }
    lines
}

fn tier_pct(data: &UsageData) -> Option<f64> {
    match (data.used, data.total) {
        (Some(used), Some(total)) if total > 0.0 => Some(used / total * 100.0),
        _ => None,
    }
}

/// 脚本结果里 `extra` 带的重置时间：Token Plan 是 JSON 的 `resetsAt`，官方订阅是原样的时间串。
fn resets_at_from_extra(extra: Option<&str>) -> Option<String> {
    let extra = extra?.trim();
    if extra.starts_with('{') {
        return serde_json::from_str::<serde_json::Value>(extra)
            .ok()?
            .get("resetsAt")?
            .as_str()
            .map(str::to_string);
    }
    chrono::DateTime::parse_from_rfc3339(extra)
        .ok()
        .map(|_| extra.to_string())
}

fn trimmed_unit(unit: Option<&str>) -> Option<String> {
    unit.map(str::trim)
        .filter(|unit| !unit.is_empty())
        .map(str::to_string)
}

/// 不认识档名的一条脚本结果（余额、Copilot 用量模板、自定义脚本），照卡片 `UsageFooter.planLine`。
fn plan_line(data: &UsageData) -> Option<QuotaViewLine> {
    let plan = || QuotaLineSubject::Plan {
        plan_name: data.plan_name.clone(),
    };
    if data.is_valid == Some(false) {
        return Some(QuotaViewLine::new(plan(), QuotaLineValue::Expired));
    }
    let unit = data.unit.as_deref();
    let total = data.total.filter(|total| *total != -1.0);
    if unit == Some(COPILOT_UNIT_PREMIUM) {
        // Free 计划不含 Credits（总额 0）：不显示，别落到下面的余额分支写成「余额 0」
        let (Some(remaining), Some(total)) = (data.remaining, total) else {
            return None;
        };
        if total <= 0.0 {
            return None;
        }
        return Some(QuotaViewLine::counted(
            QuotaLineSubject::Copilot {
                item: CopilotItem::Premium,
            },
            remaining,
            total,
            None,
        ));
    }
    if let Some(remaining) = data.remaining {
        // 余额不提示「快用完」，只有用完才算（和卡片 `quotaRules.balanceLine` 一致）；
        // 用完也照给金额（欠费就是负数，#8812）
        return Some(QuotaViewLine::new(
            plan(),
            QuotaLineValue::Balance {
                remaining,
                unit: trimmed_unit(unit),
            },
        ));
    }
    data.used.map(|used| {
        QuotaViewLine::new(
            plan(),
            QuotaLineValue::Used {
                used,
                limit: total,
                unit: trimmed_unit(unit),
            },
        )
    })
}

/// 脚本结果要画的行。
fn script_lines(result: &UsageResult) -> Vec<QuotaViewLine> {
    let Some(data) = result.data.as_ref() else {
        return Vec::new();
    };
    // commands::provider 的 token_plan / official_subscription 分支把每档扁平化成一条
    // UsageData（plan_name 是档名），按档名恢复成档位；其余（余额、Copilot、自定义脚本）一条一行。
    let entries: Vec<TierEntry<'_>> = data
        .iter()
        .filter_map(|d| {
            let name = d.plan_name.as_deref()?;
            if !is_known_tier(name) {
                return None;
            }
            Some(TierEntry {
                name,
                utilization: tier_pct(d)?,
                resets_at: resets_at_from_extra(d.extra.as_deref()),
            })
        })
        .collect();
    let mut lines = tier_lines(&entries);
    lines.extend(
        data.iter()
            .filter(|d| !d.plan_name.as_deref().is_some_and(is_known_tier))
            .filter_map(plan_line),
    );
    lines
}

/// GitHub 的套餐名：先看订阅 SKU（Free 也报 `individual`），再看计划类型；认不出为 `None`。
fn copilot_plan_label(sku: Option<&str>, plan: &str) -> Option<&'static str> {
    match sku {
        Some("free_limited_copilot") => return Some("Free"),
        Some("free_educational_quota") => return Some("Student"),
        _ => {}
    }
    match plan {
        "individual" => sku.map(|_| "Pro"),
        "individual_pro" => Some("Pro+"),
        "individual_max" => Some("Max"),
        "individual_edu" => Some("Student"),
        "business" => Some("Business"),
        "enterprise" => Some("Enterprise"),
        _ => None,
    }
}

/// Copilot 账号的原始用量：Credits、补全、聊天三项，共用一个重置日期。付费计划的补全、
/// 聊天不限量，不出行；Free 没有 Credits，留一行写「不含」。
fn copilot_lines(quota: &CopilotQuota) -> Vec<QuotaViewLine> {
    let Some(usage) = quota.usage.as_ref() else {
        return Vec::new();
    };
    let snapshots = &usage.quota_snapshots;
    let resets_at = Some(usage.quota_reset_date.clone());
    let subject = |item| QuotaLineSubject::Copilot { item };
    let counted = |item, detail: &QuotaDetail| {
        QuotaViewLine::counted(
            subject(item),
            detail.remaining as f64,
            detail.entitlement as f64,
            None,
        )
        .resets_at(resets_at.clone())
    };
    let not_included = |item| {
        QuotaViewLine::new(subject(item), QuotaLineValue::NotIncluded).resets_at(resets_at.clone())
    };
    let mut lines = Vec::new();
    // Credits：有总额就画（和托盘、卡片第一行同一个百分比）
    let premium = &snapshots.premium_interactions;
    if quota.premium_utilization().is_some() {
        lines.push(counted(CopilotItem::Premium, premium));
    } else if premium.has_quota == Some(false) {
        lines.push(not_included(CopilotItem::Premium));
    }
    for (item, detail) in [
        (CopilotItem::Completions, &snapshots.completions),
        (CopilotItem::Chat, &snapshots.chat),
    ] {
        if detail.unlimited {
            continue;
        }
        if detail.has_quota == Some(false) {
            lines.push(not_included(item));
        } else if detail.entitlement > 0 {
            lines.push(counted(item, detail));
        }
    }
    lines
}

/// CodeBuddy / WorkBuddy 的套餐积分（同一套计费后端，形状一样）。
struct Credits<'a> {
    total: f64,
    remaining: f64,
    used: f64,
    unlimited: bool,
    expiries: Option<&'a [WorkBuddyCreditExpiry]>,
}

impl Credits<'_> {
    /// 积分一行，加上还没到期的各笔积分（已经过了到期时间的不再算；不会过期的也列）。
    fn lines(&self, now: i64) -> Vec<QuotaViewLine> {
        let credits = if self.unlimited {
            // 不限量的企业号：没有比例，只知道用了多少
            QuotaViewLine::new(
                QuotaLineSubject::Credits,
                QuotaLineValue::Unlimited {
                    used: Some(self.used),
                },
            )
        } else {
            let left = if self.total > 0.0 {
                (self.remaining / self.total * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            };
            let used_percent = 100.0 - left;
            // 快用完 / 已用完和别的按比例的行同一条规则：看取整后的剩余百分比
            QuotaViewLine::new(
                QuotaLineSubject::Credits,
                QuotaLineValue::Percent {
                    used_percent,
                    left_percent: left_percent(used_percent),
                    used: Some(self.used),
                    remaining: Some(self.remaining),
                    total: Some(self.total),
                    unit: None,
                },
            )
        };
        let expiries = self
            .expiries
            .unwrap_or_default()
            .iter()
            .filter(|expiry| expiry.expires_at.is_none_or(|at| at > now))
            .map(|expiry| {
                QuotaViewLine::new(
                    QuotaLineSubject::CreditExpiry,
                    QuotaLineValue::Expiring {
                        amount: expiry.credits,
                        expires_at: expiry.expires_at,
                    },
                )
            });
        std::iter::once(credits).chain(expiries).collect()
    }
}

fn plan_name(raw: &QuotaRaw) -> Option<String> {
    let name = match raw {
        QuotaRaw::Subscription(quota) => quota.plan_name.clone(),
        QuotaRaw::Script(_) => None,
        QuotaRaw::Copilot(quota) => quota.usage.as_ref().and_then(|usage| {
            copilot_plan_label(usage.access_type_sku.as_deref(), &usage.copilot_plan)
                .map(str::to_string)
        }),
        QuotaRaw::Codebuddy(quota) => quota.plan_name.clone(),
        QuotaRaw::Workbuddy(quota) => quota
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.plan_name.clone()),
    };
    name.map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
}

fn reset_credits(raw: &QuotaRaw) -> Option<usize> {
    let credits = raw.as_subscription()?.reset_credits.as_ref()?;
    Some(credits.expires_at.len())
}

/// 这份结果自己记的查询时间；脚本结果不记。
fn queried_at(raw: &QuotaRaw) -> Option<i64> {
    match raw {
        QuotaRaw::Subscription(quota) => quota.queried_at,
        QuotaRaw::Script(_) => None,
        QuotaRaw::Copilot(quota) => quota.queried_at,
        QuotaRaw::Codebuddy(quota) => quota.queried_at,
        QuotaRaw::Workbuddy(quota) => quota.snapshot.as_ref().map(|snapshot| snapshot.queried_at),
    }
}

/// 没查到的结果里带的报错文案。成功的结果没有失败文案（它的凭据说明、提示不算）；
/// WorkBuddy 的结果把上一次的数据和这一次没查成的报错放在一起，报错照给。
fn failure_message(raw: &QuotaRaw) -> Option<String> {
    let message = match raw {
        QuotaRaw::Workbuddy(quota) => quota.error.clone(),
        _ if raw.success() => None,
        QuotaRaw::Subscription(quota) => quota
            .error
            .clone()
            .or_else(|| quota.credential_message.clone()),
        QuotaRaw::Script(result) => result.error.clone(),
        QuotaRaw::Copilot(quota) => quota.error.clone(),
        QuotaRaw::Codebuddy(quota) => quota.error.clone(),
    };
    message.filter(|message| !message.trim().is_empty())
}

fn now_millis() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 这个来源键下的额度现在画成什么；仓库里没有它的快照时为 `None`。只读仓库，不取数。
pub fn view_for_key(store: &QuotaStore, key: &QuotaSourceKey) -> Option<QuotaPresentation> {
    store.with_entry(key, |entry| {
        QuotaPresentation::of_entry(entry, now_millis())
    })
}

/// 这张卡的额度现在画成什么。只读仓库，不取数、不清快照。
///
/// 键由 [`resolve`] 给出，和托盘、供应商卡片是同一条规则：只按这个来源自己的键读，绑了
/// 账号的卡读不到自己的键时不拿别的号、客户端登录或供应商脚本留下的快照顶替（#7267）。
/// 这张卡不查额度、定不出账号、或仓库里还没有它的快照时为 `None`。
// 进程内的展示面按卡片读的入口；`get_quota_view` 命令刷新后按已经解析好的键读
// （`refresh_view`），不再解析一遍，所以眼下没有调用方
#[allow(dead_code)]
pub fn view_for_card(
    app: &AppType,
    provider: &Provider,
    runtime: &QuotaRuntime,
    store: &QuotaStore,
) -> Option<QuotaPresentation> {
    let key = resolve(app, provider, runtime)?.key?;
    view_for_key(store, &key)
}

#[cfg(test)]
mod tests;
