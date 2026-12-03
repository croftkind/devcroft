use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ProviderEvent;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProviderUsage {
    pub plan: Option<String>,
    pub windows: Option<Vec<RateLimitWindow>>,
    pub turn: Option<TurnUsage>,
    pub context: Option<ContextUsage>,
}

impl ProviderUsage {
    pub fn merge(&mut self, update: Self) {
        self.plan = update.plan.or(self.plan.take());
        if let Some(mut windows) = update.windows {
            if !windows.is_empty() {
                for previous in self.windows.take().into_iter().flatten() {
                    if !windows
                        .iter()
                        .any(|window| window.duration_minutes == previous.duration_minutes)
                    {
                        windows.push(previous);
                    }
                }
                windows.sort_by_key(|window| window.duration_minutes);
            }
            self.windows = Some(windows);
        }
        self.turn = update.turn.or(self.turn.take());
        self.context = update.context.or(self.context.take());
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitWindow {
    pub duration_minutes: u64,
    pub used_percent: Option<f64>,
    pub resets_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsage {
    pub used_tokens: Option<u64>,
    pub capacity_tokens: u64,
}

pub(crate) fn report(events: &mpsc::UnboundedSender<ProviderEvent>, usage: ProviderUsage) {
    if usage != ProviderUsage::default() {
        let _ = events.send(ProviderEvent::UsageUpdated(usage));
    }
}

fn plan(value: &Value) -> Option<String> {
    let value = value.as_str()?.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn reset_ms(value: &Value) -> Option<u64> {
    value.as_u64()?.checked_mul(1000)
}

pub(crate) fn codex_plan(params: &Value) -> ProviderUsage {
    ProviderUsage {
        plan: plan(&params["planType"]),
        ..Default::default()
    }
}

pub(crate) fn codex_limits(limits: &Value) -> ProviderUsage {
    // The account also publishes model-specific buckets. The card represents the Codex bucket.
    if !limits.is_object() || limits["limitId"].as_str().is_some_and(|id| id != "codex") {
        return ProviderUsage::default();
    }
    let windows = ["primary", "secondary"]
        .iter()
        .filter_map(|key| {
            let window = &limits[key];
            let duration_minutes = window["windowDurationMins"].as_u64()?;
            matches!(duration_minutes, 300 | 10080).then(|| RateLimitWindow {
                duration_minutes,
                used_percent: window["usedPercent"].as_f64(),
                resets_at_ms: reset_ms(&window["resetsAt"]),
            })
        })
        .collect();
    ProviderUsage {
        windows: Some(windows),
        ..codex_plan(limits)
    }
}

#[derive(Default)]
pub(crate) struct CodexTurnUsage {
    baseline: Option<TurnUsage>,
    latest: ProviderUsage,
}

impl CodexTurnUsage {
    pub(crate) fn observe(&mut self, usage: &Value) {
        fn tokens(value: &Value) -> TurnUsage {
            TurnUsage {
                input_tokens: value["inputTokens"].as_u64(),
                output_tokens: value["outputTokens"].as_u64(),
                total_tokens: value["totalTokens"].as_u64(),
                cost_usd: None,
            }
        }
        fn subtract(total: &TurnUsage, baseline: &TurnUsage) -> TurnUsage {
            let delta = |total: Option<u64>, baseline| total?.checked_sub(baseline?);
            TurnUsage {
                input_tokens: delta(total.input_tokens, baseline.input_tokens),
                output_tokens: delta(total.output_tokens, baseline.output_tokens),
                total_tokens: delta(total.total_tokens, baseline.total_tokens),
                cost_usd: None,
            }
        }

        let last = tokens(&usage["last"]);
        let total = tokens(&usage["total"]);
        if last != TurnUsage::default() || total != TurnUsage::default() {
            // The first event includes the latest request and thread totals, including prior turns.
            // The totals let later events account for multiple requests and repeated notifications.
            let baseline = self.baseline.get_or_insert_with(|| subtract(&total, &last));
            let diff = subtract(&total, baseline);
            self.latest.turn = Some(TurnUsage {
                input_tokens: diff.input_tokens.or(last.input_tokens),
                output_tokens: diff.output_tokens.or(last.output_tokens),
                total_tokens: diff.total_tokens.or(last.total_tokens),
                cost_usd: None,
            });
        }
        if let Some(capacity_tokens) = usage["modelContextWindow"].as_u64() {
            self.latest.context = Some(ContextUsage {
                used_tokens: None,
                capacity_tokens,
            });
        }
    }

    pub(crate) fn finish(self) -> ProviderUsage {
        self.latest
    }
}

pub(crate) fn claude_plan(init: &Value) -> ProviderUsage {
    ProviderUsage {
        plan: plan(&init["account"]["subscriptionType"]),
        ..Default::default()
    }
}

pub(crate) fn claude_limits(info: &Value) -> ProviderUsage {
    let windows: Vec<_> = [("five_hour", 300), ("seven_day", 10080)]
        .into_iter()
        .filter_map(|(key, duration_minutes)| {
            let window = info["unifiedWindows"]
                .get(key)
                .or_else(|| (info["rateLimitType"].as_str() == Some(key)).then_some(info))?;
            Some(RateLimitWindow {
                duration_minutes,
                used_percent: window["utilization"]
                    .as_f64()
                    .map(|fraction| fraction * 100.0),
                resets_at_ms: reset_ms(&window["resetsAt"]),
            })
        })
        .collect();
    ProviderUsage {
        windows: (!windows.is_empty()).then_some(windows),
        ..Default::default()
    }
}

pub(crate) fn claude_turn(result: &Value) -> ProviderUsage {
    let usage = &result["usage"];
    let turn = TurnUsage {
        input_tokens: usage["input_tokens"].as_u64().map(|input| {
            input
                .saturating_add(
                    usage["cache_read_input_tokens"]
                        .as_u64()
                        .unwrap_or_default(),
                )
                .saturating_add(
                    usage["cache_creation_input_tokens"]
                        .as_u64()
                        .unwrap_or_default(),
                )
        }),
        output_tokens: usage["output_tokens"].as_u64(),
        total_tokens: None,
        cost_usd: if let Some(models) = result["model_usage_since_last_result"].as_object() {
            models
                .values()
                .filter_map(|model| model["costUSD"].as_f64())
                .reduce(|a, b| a + b)
        } else {
            result["total_cost_usd"].as_f64()
        },
    };
    ProviderUsage {
        turn: (turn != TurnUsage::default()).then_some(turn),
        ..Default::default()
    }
}

pub(crate) fn antigravity_plan(session: &Value) -> ProviderUsage {
    ProviderUsage {
        plan: plan(&session["_meta"]["antigravity"]["tier"]["name"]),
        ..Default::default()
    }
}

pub(crate) fn antigravity_context(update: &Value) -> ProviderUsage {
    ProviderUsage {
        context: update["size"].as_u64().map(|capacity_tokens| ContextUsage {
            used_tokens: update["used"].as_u64(),
            capacity_tokens,
        }),
        ..Default::default()
    }
}

pub(crate) fn antigravity_turn(usage: &Value) -> ProviderUsage {
    let turn = TurnUsage {
        input_tokens: usage["inputTokens"].as_u64(),
        output_tokens: usage["outputTokens"].as_u64(),
        total_tokens: usage["totalTokens"].as_u64(),
        cost_usd: None,
    };
    ProviderUsage {
        turn: (turn != TurnUsage::default()).then_some(turn),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn messages(fixture: &str) -> impl Iterator<Item = Value> + '_ {
        fixture.lines().filter_map(|line| {
            let mut frame: Value = serde_json::from_str(line).unwrap();
            (frame["direction"] == "provider_to_client").then(|| frame["message"].take())
        })
    }

    #[test]
    fn codex_quota_and_turns_use_account_bucket_and_exclude_prior_turns() {
        let fixture = include_str!("../../host/tests/fixtures/providers/codex.jsonl");
        let limits = messages(fixture)
            .find(|frame| frame["method"] == "account/rateLimits/updated")
            .unwrap();
        let limits = codex_limits(&limits["params"]["rateLimits"]);
        assert_eq!(limits.plan.as_deref(), Some("plus"));
        let windows = limits.windows.unwrap();
        assert_eq!(windows[0].duration_minutes, 300);
        assert_eq!(windows[0].used_percent, Some(45.0));
        assert_eq!(windows[0].resets_at_ms, Some(1795273706000));
        assert_eq!(windows[1].duration_minutes, 10080);
        assert_eq!(windows[1].used_percent, Some(37.0));
        assert_eq!(
            codex_limits(&serde_json::json!({ "limitId": "codex_other", "planType": "pro" })),
            ProviderUsage::default()
        );

        let mut turn = CodexTurnUsage::default();
        for frame in messages(fixture).filter(|frame| {
            frame["method"] == "thread/tokenUsage/updated"
                && frame["params"]["turnId"] == "01a1fdd8-349c-7962-be07-c6b83b95c76b"
        }) {
            turn.observe(&frame["params"]["tokenUsage"]);
        }
        let usage = turn.finish();
        assert_eq!(usage.turn.unwrap().total_tokens, Some(18_537));
        assert_eq!(usage.context.unwrap().capacity_tokens, 475_000);
    }

    #[test]
    fn claude_reads_subscription_utilization_and_reported_turn_cost() {
        let fixture = include_str!("../../host/tests/fixtures/providers/claude.jsonl");
        let control_response = messages(fixture)
            .find(|frame| frame["response"]["response"]["account"].is_object())
            .unwrap();
        let mut usage = claude_plan(&control_response["response"]["response"]);
        let limits = messages(fixture)
            .find(|frame| frame["type"] == "rate_limit_event")
            .unwrap();
        usage.merge(claude_limits(&limits["rate_limit_info"]));
        let result = messages(fixture)
            .find(|frame| frame["type"] == "result")
            .unwrap();
        usage.merge(claude_turn(&result));
        assert_eq!(usage.plan.as_deref(), Some("Claude Team"));
        let windows = usage.windows.unwrap();
        assert_eq!(windows[0].used_percent, Some(53.0));
        assert_eq!(windows[1].used_percent, Some(64.0));
        assert_eq!(windows[1].resets_at_ms, Some(1795532400000));
        let turn = usage.turn.unwrap();
        assert_eq!(turn.input_tokens, Some(56_872));
        assert_eq!(turn.output_tokens, Some(798));
        assert_eq!(turn.cost_usd, Some(0.0328658));
    }

    #[test]
    fn claude_single_window_updates_preserve_other_readings() {
        let mut usage = claude_limits(&serde_json::json!({
            "rateLimitType": "seven_day", "utilization": 0.3, "resetsAt": 1800000000,
        }));
        usage.merge(claude_limits(&serde_json::json!({
            "rateLimitType": "five_hour", "utilization": 0.25, "resetsAt": 1799000000,
        })));
        let windows = usage.windows.unwrap();
        assert_eq!(windows[0].used_percent, Some(25.0));
        assert_eq!(windows[1].used_percent, Some(30.0));
    }

    #[test]
    fn antigravity_reports_tier_and_tokens_without_fabricating_quota() {
        let fixture = include_str!("../../host/tests/fixtures/providers/antigravity.jsonl");
        let session = messages(fixture)
            .find(|frame| frame["result"]["sessionId"].is_string())
            .unwrap();
        let mut usage = antigravity_plan(&session["result"]);
        let update = messages(fixture)
            .find(|frame| frame["params"]["update"]["sessionUpdate"] == "usage_update")
            .unwrap();
        usage.merge(antigravity_context(&update["params"]["update"]));
        let result = messages(fixture)
            .find(|frame| frame["result"]["usage"].is_object())
            .unwrap();
        usage.merge(antigravity_turn(&result["result"]["usage"]));
        assert_eq!(usage.plan.as_deref(), Some("Google AI Pro"));
        assert_eq!(usage.context.unwrap().capacity_tokens, 1_048_576);
        assert_eq!(usage.turn.unwrap().total_tokens, Some(32_033));
        assert_eq!(usage.windows, None);
    }
}
