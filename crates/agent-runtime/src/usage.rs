use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ProviderEvent;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProviderUsage {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub windows: Option<Vec<RateLimitWindow>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub banked_resets: Option<BankedResets>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_ttl_ms: Option<u64>,
}

impl ProviderUsage {
    pub fn attempt_details(&self) -> Option<Self> {
        (self.turn.is_some() || self.context.is_some() || self.cache_ttl_ms.is_some()).then(|| {
            Self {
                turn: self.turn.clone(),
                context: self.context.clone(),
                cache_ttl_ms: self.cache_ttl_ms,
                ..Self::default()
            }
        })
    }

    pub fn merge(&mut self, update: Self) {
        self.plan = update.plan.or(self.plan.take());
        if let Some(resets) = update.banked_resets {
            self.banked_resets = (resets.available_count > 0).then_some(resets);
        }
        if let Some(mut windows) = update.windows {
            if !windows.is_empty() {
                for previous in self.windows.take().into_iter().flatten() {
                    if !windows.iter().any(|window| {
                        window.group == previous.group
                            && window.duration_minutes == previous.duration_minutes
                    }) {
                        windows.push(previous);
                    }
                }
                windows.sort_by_key(|window| window.duration_minutes);
            }
            self.windows = Some(windows);
        }
        self.turn = update.turn.or(self.turn.take());
        self.context = update.context.or(self.context.take());
        self.cache_ttl_ms = update.cache_ttl_ms.or(self.cache_ttl_ms);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitWindow {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub duration_minutes: u64,
    pub used_percent: Option<f64>,
    pub resets_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TurnUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cached_read_tokens: Option<u64>,
    pub cached_write_tokens: Option<u64>,
    pub thinking_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsage {
    pub used_tokens: Option<u64>,
    pub capacity_tokens: u64,
    #[serde(default)]
    pub estimated: bool,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BankedResets {
    pub available_count: u64,
    // The server may return fewer details than the count. Null means no expiration.
    pub expirations_ms: Vec<Option<u64>>,
}

pub(crate) fn codex_account_limits(result: &Value) -> ProviderUsage {
    let limits = result["rateLimitsByLimitId"]
        .get("codex")
        .unwrap_or(&result["rateLimits"]);
    let mut usage = codex_limits(limits);
    if result["rateLimits"].is_object() {
        let summary = &result["rateLimitResetCredits"];
        let available_count = summary["availableCount"].as_u64().unwrap_or_default();
        let expirations_ms = summary["credits"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|credit| credit["status"] == "available")
            .filter_map(|credit| match &credit["expiresAt"] {
                Value::Null => Some(None),
                time => reset_ms(time).map(Some),
            })
            .take(available_count as usize)
            .collect();
        usage.banked_resets = Some(BankedResets {
            available_count,
            expirations_ms,
        });
    }
    usage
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
                group: None,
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
    pub(crate) fn observe(&mut self, usage: &Value) -> Option<ContextUsage> {
        fn tokens(value: &Value) -> TurnUsage {
            TurnUsage {
                input_tokens: value["inputTokens"].as_u64(),
                output_tokens: value["outputTokens"].as_u64(),
                cached_read_tokens: value["cachedInputTokens"].as_u64(),
                cached_write_tokens: value["cacheWriteInputTokens"].as_u64(),
                thinking_tokens: value["reasoningOutputTokens"].as_u64(),
                total_tokens: value["totalTokens"].as_u64(),
                cost_usd: None,
            }
        }
        fn subtract(total: &TurnUsage, baseline: &TurnUsage, fallback: &TurnUsage) -> TurnUsage {
            let delta = |total: Option<u64>, baseline: Option<u64>, fallback| {
                total
                    .and_then(|total| total.checked_sub(baseline?))
                    .or(fallback)
            };
            TurnUsage {
                input_tokens: delta(
                    total.input_tokens,
                    baseline.input_tokens,
                    fallback.input_tokens,
                ),
                output_tokens: delta(
                    total.output_tokens,
                    baseline.output_tokens,
                    fallback.output_tokens,
                ),
                cached_read_tokens: delta(
                    total.cached_read_tokens,
                    baseline.cached_read_tokens,
                    fallback.cached_read_tokens,
                ),
                cached_write_tokens: delta(
                    total.cached_write_tokens,
                    baseline.cached_write_tokens,
                    fallback.cached_write_tokens,
                ),
                thinking_tokens: delta(
                    total.thinking_tokens,
                    baseline.thinking_tokens,
                    fallback.thinking_tokens,
                ),
                total_tokens: delta(
                    total.total_tokens,
                    baseline.total_tokens,
                    fallback.total_tokens,
                ),
                cost_usd: None,
            }
        }

        let last = tokens(&usage["last"]);
        let total = tokens(&usage["total"]);
        if last != TurnUsage::default() || total != TurnUsage::default() {
            // The first event includes the latest request and thread totals, including prior turns.
            // The totals let later events account for multiple requests and repeated notifications.
            let baseline = self
                .baseline
                .get_or_insert_with(|| subtract(&total, &last, &TurnUsage::default()));
            self.latest.turn = Some(subtract(&total, baseline, &last));
        }
        if let Some(capacity_tokens) = usage["modelContextWindow"].as_u64() {
            let context = ContextUsage {
                used_tokens: last.total_tokens,
                capacity_tokens,
                estimated: true,
            };
            if self.latest.context.as_ref() != Some(&context) {
                self.latest.context = Some(context.clone());
                return Some(context);
            }
        }
        None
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
                group: None,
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

pub(crate) fn claude_input_tokens(usage: &Value) -> Option<u64> {
    Some(
        usage["input_tokens"]
            .as_u64()?
            .saturating_add(
                usage["cache_read_input_tokens"]
                    .as_u64()
                    .unwrap_or_default(),
            )
            .saturating_add(
                usage["cache_creation_input_tokens"]
                    .as_u64()
                    .unwrap_or_default(),
            ),
    )
}

fn claude_cache_ttl_ms(usage: &Value, model: Option<&Value>) -> Option<u64> {
    let creation = &usage["cache_creation"];
    let mut short = creation["ephemeral_5m_input_tokens"].as_u64();
    let mut long = creation["ephemeral_1h_input_tokens"].as_u64();
    // modelUsage can be cumulative. Explicit zero writes on this turn take precedence.
    if short.is_none() && long.is_none() && usage["cache_creation_input_tokens"].as_u64() != Some(0)
    {
        let model = model?;
        short = model["cacheCreationEphemeral5mInputTokens"].as_u64();
        long = model["cacheCreationEphemeral1hInputTokens"].as_u64();
    }
    // With mixed lifetimes, the full context is only warm until the first expiry.
    if short.unwrap_or_default() > 0 {
        Some(5 * 60_000)
    } else if long.unwrap_or_default() > 0 {
        Some(60 * 60_000)
    } else {
        None
    }
}

pub(crate) fn claude_turn(result: &Value, last_input: Option<(&str, u64)>) -> ProviderUsage {
    let usage = &result["usage"];
    let input_tokens = claude_input_tokens(usage);
    let output_tokens = usage["output_tokens"].as_u64();
    let turn = TurnUsage {
        input_tokens,
        output_tokens,
        cached_read_tokens: usage["cache_read_input_tokens"].as_u64(),
        cached_write_tokens: usage["cache_creation_input_tokens"].as_u64(),
        thinking_tokens: usage["output_tokens_details"]["thinking_tokens"].as_u64(),
        total_tokens: input_tokens
            .zip(output_tokens)
            .map(|(input, output)| input.saturating_add(output)),
        cost_usd: if let Some(models) = result["model_usage_since_last_result"].as_object() {
            models
                .values()
                .filter_map(|model| model["costUSD"].as_f64())
                .reduce(|a, b| a + b)
        } else {
            result["total_cost_usd"].as_f64()
        },
    };
    let model = result["modelUsage"].as_object().and_then(|models| {
        let matched_model = last_input.and_then(|(model, _)| {
            models.get(model).or_else(|| {
                models.iter().find_map(|(name, usage)| {
                    let canonical = usage["canonicalModel"].as_str().unwrap_or(name);
                    (model == canonical
                        || model.strip_prefix(canonical).is_some_and(|suffix| {
                            suffix.len() == 9
                                && suffix.starts_with('-')
                                && suffix[1..].bytes().all(|byte| byte.is_ascii_digit())
                        }))
                    .then_some(usage)
                })
            })
        });
        let model = matched_model.or_else(|| {
            (models.len() == 1)
                .then(|| models.values().next())
                .flatten()
        })?;
        Some((
            model,
            matched_model.and(last_input).map(|(_, tokens)| tokens),
        ))
    });
    let context = model.and_then(|(model, used_tokens)| {
        Some(ContextUsage {
            capacity_tokens: model["contextWindow"].as_u64()?,
            used_tokens,
            estimated: true,
        })
    });
    ProviderUsage {
        turn: (turn != TurnUsage::default()).then_some(turn),
        context,
        cache_ttl_ms: claude_cache_ttl_ms(usage, model.map(|(model, _)| model)),
        ..Default::default()
    }
}

pub(crate) fn antigravity_limits(result: &Value) -> Option<Vec<RateLimitWindow>> {
    if result["status"] != "SUCCESS" || result["command"]["name"] != "usage" {
        return None;
    }
    let mut windows = Vec::new();
    for group in result["command"]["data"]["groups"].as_array()? {
        let name = plan(&group["name"])?;
        let mut limits = Vec::new();
        for bucket in group["buckets"].as_array()? {
            if bucket["disabled"] == true {
                continue;
            }
            let duration_minutes = match bucket["window"].as_str() {
                Some("5h") => 300,
                Some("weekly") => 10080,
                _ => continue,
            };
            let Some(remaining) = bucket["remaining_fraction"]
                .as_f64()
                .filter(|v| (0.0..=1.0).contains(v))
            else {
                continue;
            };
            let resets_at_ms = match bucket["reset_time"].as_str() {
                Some(time) => {
                    let timestamp = time.parse::<prost_types::Timestamp>().ok()?;
                    Some(
                        u64::try_from(timestamp.seconds).ok()? * 1000
                            + timestamp.nanos as u64 / 1_000_000,
                    )
                }
                None => None,
            };
            limits.push(RateLimitWindow {
                group: Some(name.clone()),
                duration_minutes,
                used_percent: Some(100.0 - remaining * 100.0),
                resets_at_ms,
            });
        }
        limits.sort_by_key(|w| w.duration_minutes);
        windows.extend(limits);
    }
    (!windows.is_empty()).then_some(windows)
}

pub(crate) fn antigravity_plan(session: &Value) -> ProviderUsage {
    ProviderUsage {
        plan: plan(&session["_meta"]["antigravity"]["tier"]["name"]),
        ..Default::default()
    }
}

pub(crate) fn acp_context(update: &Value) -> ProviderUsage {
    ProviderUsage {
        context: update["size"].as_u64().map(|capacity_tokens| ContextUsage {
            used_tokens: update["used"].as_u64(),
            capacity_tokens,
            estimated: false,
        }),
        ..Default::default()
    }
}

pub(crate) fn acp_turn(usage: &Value) -> ProviderUsage {
    let turn = TurnUsage {
        input_tokens: usage["inputTokens"].as_u64().map(|tokens| {
            tokens.saturating_add(usage["cachedReadTokens"].as_u64().unwrap_or_default())
        }),
        output_tokens: usage["outputTokens"].as_u64(),
        cached_read_tokens: usage["cachedReadTokens"].as_u64(),
        cached_write_tokens: usage["cachedWriteTokens"].as_u64(),
        thinking_tokens: usage["thoughtTokens"].as_u64(),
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
    fn partial_quota_updates_only_replace_the_matching_group_and_duration() {
        let window = |group: &str, duration_minutes, percent| RateLimitWindow {
            group: Some(group.into()),
            duration_minutes,
            used_percent: Some(percent),
            resets_at_ms: None,
        };
        let mut usage = ProviderUsage {
            windows: Some(vec![
                window("A", 300, 10.),
                window("B", 300, 20.),
                window("A", 10080, 30.),
            ]),
            ..Default::default()
        };
        usage.merge(ProviderUsage {
            windows: Some(vec![window("A", 300, 40.)]),
            ..Default::default()
        });
        assert_eq!(
            usage.windows.unwrap(),
            [
                window("A", 300, 40.),
                window("B", 300, 20.),
                window("A", 10080, 30.),
            ]
        );
    }

    #[test]
    fn codex_banked_resets_survive_window_updates_until_next_account_read() {
        use serde_json::json;
        let mut usage = codex_account_limits(&json!({
            "rateLimits": {"planType":"plus"},
            "rateLimitResetCredits": {"availableCount":3,"credits":[
                {"status":"redeemed","expiresAt":100},
                {"status":"available","expiresAt":1800000000},
                {"status":"available","expiresAt":null}
            ]}
        }));
        usage.merge(codex_limits(&json!({"limitId":"codex"})));
        let resets = usage.banked_resets.as_ref().unwrap();
        assert_eq!(resets.available_count, 3);
        assert_eq!(resets.expirations_ms, vec![Some(1800000000000), None]);
        usage.merge(codex_account_limits(&json!({
            "rateLimits":{}, "rateLimitResetCredits":{"availableCount":1,"credits":null}
        })));
        assert!(
            usage
                .banked_resets
                .as_ref()
                .unwrap()
                .expirations_ms
                .is_empty()
        );
        usage.merge(codex_account_limits(&json!({
            "rateLimits":{}, "rateLimitResetCredits":{"availableCount":0,"credits":[]}
        })));
        assert!(usage.banked_resets.is_none());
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
        usage.merge(claude_turn(
            &result,
            Some(("claude-haiku-4-5-20251001", 28_816)),
        ));
        assert_eq!(usage.plan.as_deref(), Some("Claude Team"));
        assert_eq!(
            usage.attempt_details().unwrap().cache_ttl_ms,
            Some(3_600_000)
        );
        let windows = usage.windows.unwrap();
        assert_eq!(windows[0].used_percent, Some(53.0));
        assert_eq!(windows[1].used_percent, Some(64.0));
        assert_eq!(windows[1].resets_at_ms, Some(1795532400000));
        let turn = usage.turn.unwrap();
        assert_eq!(turn.input_tokens, Some(56_872));
        assert_eq!(turn.output_tokens, Some(798));
        assert_eq!(turn.total_tokens, Some(57_670));
        assert_eq!(turn.cached_read_tokens, Some(44_658));
        assert_eq!(turn.cached_write_tokens, Some(12_196));
        assert_eq!(turn.thinking_tokens, Some(401));
        let context = usage.context.unwrap();
        assert_eq!(context.used_tokens, Some(28_816));
        assert_eq!(context.capacity_tokens, 200_000);
        assert!(context.estimated);
        assert_eq!(turn.cost_usd, Some(0.0328658));
    }

    #[test]
    fn claude_observes_cache_writes_and_retains_the_last_ttl_on_reads() {
        use serde_json::json;
        let mut result = json!({"modelUsage": {
            "other": {"cacheCreationEphemeral5mInputTokens": 10},
            "active": {"cacheCreationEphemeral1hInputTokens": 20}
        }});
        let turn = |result: &Value| claude_turn(result, Some(("active", 123)));
        let mut usage = turn(&result);
        assert_eq!(usage.cache_ttl_ms, Some(3_600_000));
        assert_eq!(claude_turn(&result, None).cache_ttl_ms, None);
        assert_eq!(
            claude_turn(&result, Some(("other", 123))).cache_ttl_ms,
            Some(300_000)
        );

        for long in [0, 100] {
            result["usage"] = json!({"cache_creation": {
                "ephemeral_5m_input_tokens": 1, "ephemeral_1h_input_tokens": long
            }});
            usage.merge(turn(&result));
            assert_eq!(usage.cache_ttl_ms, Some(300_000));
        }
        result["usage"] = json!({"cache_read_input_tokens": 123, "cache_creation": {
            "ephemeral_5m_input_tokens": 0, "ephemeral_1h_input_tokens": 0
        }});
        let read = turn(&result);
        assert_eq!(read.cache_ttl_ms, None);
        usage.merge(read);
        assert_eq!(
            serde_json::to_value(usage.attempt_details()).unwrap()["cacheTtlMs"],
            300_000
        );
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
    fn antigravity_quota_preserves_groups_and_skips_disabled_limits() {
        use serde_json::json;
        let result = json!({"status":"SUCCESS","command":{"name":"usage","data":{"groups":[
            {"name":"Gemini Models","buckets":[
                {"window":"weekly","remaining_fraction":0.25},
                {"window":"5h","remaining_fraction":0.5,"reset_time":"2026-01-01T00:00:00Z"}
            ]},
            {"name":"Claude and GPT models","buckets":[
                {"window":"weekly","remaining_fraction":0},
                {"window":"5h","disabled":true,"remaining_fraction":1}
            ]}
        ]}}});
        let windows = antigravity_limits(&result).unwrap();
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[0].resets_at_ms, Some(1767225600000));
        assert_eq!(windows[0].duration_minutes, 300);
        assert_eq!(windows[1].used_percent, Some(75.0));
        assert_eq!(windows[2].group.as_deref(), Some("Claude and GPT models"));
        assert_eq!(windows[2].used_percent, Some(100.0));
        assert!(antigravity_limits(&json!({"status":"ERROR"})).is_none());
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
        usage.merge(acp_context(&update["params"]["update"]));
        let result = messages(fixture)
            .find(|frame| frame["result"]["usage"].is_object())
            .unwrap();
        usage.merge(acp_turn(&result["result"]["usage"]));
        assert_eq!(usage.plan.as_deref(), Some("Google AI Pro"));
        let context = usage.context.unwrap();
        assert_eq!(context.capacity_tokens, 1_048_576);
        assert!(!context.estimated);
        let turn = usage.turn.unwrap();
        assert_eq!(turn.total_tokens, Some(32_033));
        assert_eq!(turn.cached_read_tokens, Some(23_965));
        assert_eq!(turn.thinking_tokens, Some(1_031));
        assert_eq!(usage.windows, None);
    }
}
