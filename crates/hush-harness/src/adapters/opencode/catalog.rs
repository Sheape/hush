//! What a running server knows: agents, models, logins and plugins. None of it holds
//! credentials.

use super::{
    decode::model_name,
    http::{CallError, Client, encode},
    rules::{Risk, risk},
};
use crate::{HarnessError, PlanLimits};
use hush_core::{
    harness::{AuthState, Effort, ModelInfo},
    limits::LimitWindow,
    time::Timestamp,
};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path, time::Duration};
use tokio::time::{Instant, sleep};

const POLL: Duration = Duration::from_millis(100);
/// Agents load first. Without them no permission rules can be made.
const AGENTS: Duration = Duration::from_secs(60);
/// Models come from the network when no copy is stored.
const MODELS: Duration = Duration::from_secs(20);

pub struct Catalog {
    agents: Vec<Value>,
    models: Vec<Value>,
    default: Option<String>,
    integrations: Value,
    plugins: Value,
}

fn list(value: &Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}

/// The query that says which folder a request is about.
pub fn location(folder: &Path) -> String {
    let folder = encode(&folder.display().to_string(), "");
    format!("location%5Bdirectory%5D={folder}")
}

/// Refuse versions with another interface.
pub async fn check_version(client: &Client) -> Result<(), HarnessError> {
    const OLD: &str = "OpenCode 2 or newer is needed; update it with `opencode upgrade`.";
    let info = match client.call("GET", "/api/info", None).await {
        Err(CallError {
            status: Some(404), ..
        }) => return Err(HarnessError::Protocol(OLD.into())),
        answer => answer?,
    };
    match info["version"].as_str().and_then(major) {
        Some(major) if major < 2 => Err(HarnessError::Protocol(OLD.into())),
        _ => Ok(()),
    }
}

/// `opencode v2.6.7` and `2.6.7` are both 2.
pub fn major(version: &str) -> Option<u32> {
    let number = version.rsplit(' ').next()?.trim_start_matches('v');
    number.split('.').next()?.parse().ok()
}

impl Catalog {
    /// Wait for the server to load. `wanted` is the model that should be there.
    pub async fn load(
        client: &Client,
        folder: &Path,
        wanted: Option<&str>,
    ) -> Result<Self, HarnessError> {
        let query = location(folder);
        let get = async |what: &str| {
            let path = format!("/api/{what}?{query}");
            let answer = client.call("GET", &path, None).await?;
            Ok::<Value, CallError>(answer["data"].clone())
        };
        let started = Instant::now();
        let agents = loop {
            let agents = list(&get("agent").await?);
            if !agents.is_empty() {
                break agents;
            }
            if started.elapsed() > AGENTS {
                return Err(HarnessError::Timeout(AGENTS));
            }
            sleep(POLL).await;
        };
        let started = Instant::now();
        let models = loop {
            let models = list(&get("model").await?);
            let found = match wanted {
                Some(wanted) => models
                    .iter()
                    .any(|m| model_name(m).as_deref() == Some(wanted)),
                None => !models.is_empty(),
            };
            // The model may not exist at all; OpenCode then says so when it is used.
            if found || started.elapsed() > MODELS {
                break models;
            }
            sleep(POLL).await;
        };
        Ok(Self {
            default: model_name(&get("model/default").await?),
            integrations: get("integration").await?,
            plugins: get("plugin").await?,
            agents,
            models,
        })
    }

    /// The agent sessions use unless told otherwise. OpenCode lists it first.
    pub fn default_agent(&self) -> Option<&str> {
        self.agents.first()?["id"].as_str()
    }

    /// The rules an agent has, its configured ones included.
    pub fn rules(&self, agent: &str) -> Vec<Value> {
        let agent = self.agents.iter().find(|a| a["id"] == agent);
        agent.map(|a| list(&a["permissions"])).unwrap_or_default()
    }

    pub fn default_model(&self) -> Option<&str> {
        self.default.as_deref()
    }

    pub fn windows(&self) -> HashMap<String, u64> {
        let window = |m: &Value| Some((model_name(m)?, m["limit"]["context"].as_u64()?));
        self.models.iter().filter_map(window).collect()
    }

    pub fn risk(&self, model: &str) -> Option<Risk> {
        let provider = model.split('/').next().unwrap_or_default();
        risk(provider, &self.integrations, &self.plugins)
    }

    /// How requests name a model, and whether it offers the effort asked for.
    pub fn reference(&self, name: &str, effort: Option<Effort>) -> Option<(Value, bool)> {
        // Model ids may contain slashes themselves.
        let (provider, id) = name.split_once('/')?;
        let mut reference = json!({"providerID": provider, "id": id});
        let Some(effort) = effort else {
            return Some((reference, true));
        };
        let model = self
            .models
            .iter()
            .find(|m| model_name(m).as_deref() == Some(name));
        let offered = model.is_some_and(|m| efforts(m).contains(&effort));
        if offered {
            reference["variant"] = json!(variant(effort));
        }
        Some((reference, offered))
    }

    pub fn models(&self) -> Vec<ModelInfo> {
        let usable = |m: &&Value| {
            m["enabled"] != false
                && m["status"] != "deprecated"
                && m["capabilities"]["tools"] != false
        };
        let name = |m: &Value| m["name"].as_str().unwrap_or_default().to_string();
        let info = |m: &Value| {
            let id = model_name(m)?;
            let twins = self.models.iter().filter(|o| name(o) == name(m)).count();
            let provider = m["providerID"].as_str().unwrap_or_default();
            Some(ModelInfo {
                is_default: self.default.as_ref() == Some(&id),
                label: match name(m) {
                    label if label.is_empty() => id.clone(),
                    label if twins > 1 => format!("{label} ({provider})"),
                    label => label,
                },
                id,
                efforts: efforts(m),
                default_effort: m["experimental"]["defaultVariant"]
                    .as_str()
                    .and_then(effort),
                context_window: m["limit"]["context"].as_u64(),
            })
        };
        self.models.iter().filter(usable).filter_map(info).collect()
    }

    pub fn auth(&self) -> AuthState {
        let integrations = list(&self.integrations);
        let connected = integrations
            .iter()
            .filter(|i| i["connections"].as_array().is_some_and(|c| !c.is_empty()));
        // Not the connections' labels: those can be email addresses.
        let names: Vec<&str> = connected
            .filter_map(|i| i["name"].as_str().or(i["id"].as_str()))
            .collect();
        match names.is_empty() {
            false => AuthState::SignedIn {
                method: Some(names.join(", ")),
            },
            // OpenCode offers some models to everyone.
            true if !self.models.is_empty() => AuthState::SignedIn {
                method: Some("Free models, no login".into()),
            },
            true => AuthState::SignedOut,
        }
    }
}

fn variant(effort: Effort) -> &'static str {
    match effort {
        Effort::None => "none",
        Effort::Minimal => "minimal",
        Effort::Low => "low",
        Effort::Medium => "medium",
        Effort::High => "high",
        Effort::XHigh => "xhigh",
        Effort::Max => "max",
    }
}

fn effort(variant: &str) -> Option<Effort> {
    serde_json::from_value(json!(variant.replace("xhigh", "x_high"))).ok()
}

fn efforts(model: &Value) -> Vec<Effort> {
    let variants = list(&model["variants"]);
    let ids = variants.iter().filter_map(|v| v["id"].as_str());
    ids.filter_map(effort).collect()
}

/// The allowance of an OpenCode Go plan, or `None` without one.
pub fn limits(answer: &Value) -> Option<PlanLimits> {
    let go = &answer["data"]["go"];
    let hour = 3600;
    let meters = [
        ("Session", "rolling", Some(5 * hour)),
        ("Weekly", "weekly", Some(7 * 24 * hour)),
        ("Monthly", "monthly", None),
    ];
    let windows: Vec<LimitWindow> = meters
        .into_iter()
        .filter_map(|(label, key, length_secs)| {
            let meter = &go[key];
            let percent = meter["percent"].as_f64()?;
            Some(LimitWindow {
                label: label.into(),
                used_percent: match meter["limited"] == true {
                    true => 100.0,
                    false => percent as f32,
                },
                resets_at: meter["resetsAt"].as_f64().map(|ms| Timestamp(ms as i64)),
                length_secs,
            })
        })
        .collect();
    let workspace = answer["data"]["workspace"]["id"].as_str();
    (!windows.is_empty()).then(|| PlanLimits {
        account: workspace.map(account_key),
        plan: Some("OpenCode Go".into()),
        windows,
        credits: vec![],
    })
}

/// FNV-1a, which gives the same key on every machine and in every hush version.
fn account_key(id: &str) -> String {
    let hash = format!("opencode\n{id}")
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Catalog {
        let model = |id: &str, provider: &str, variants: Value| {
            json!({
                "id": id, "providerID": provider, "name": "Same", "enabled": true,
                "variants": variants, "limit": {"context": 1000},
            })
        };
        let variants = json!([{"id": "low"}, {"id": "xhigh"}, {"id": "fast"}]);
        Catalog {
            agents: vec![json!({"id": "build", "permissions": [{"action": "*"}]})],
            models: vec![
                model("m", "acme", variants),
                model("a/m", "router", json!([])),
            ],
            default: Some("router/a/m".into()),
            integrations: json!([]),
            plugins: json!([]),
        }
    }

    #[test]
    fn models_list_their_efforts_and_tell_twins_apart() {
        let models = catalog().models();
        assert_eq!(models[0].id, "acme/m");
        assert_eq!(models[0].label, "Same (acme)");
        assert_eq!(models[0].efforts, [Effort::Low, Effort::XHigh]);
        assert_eq!(models[0].context_window, Some(1000));
        assert!(!models[0].is_default && models[1].is_default);
    }

    #[test]
    fn a_reference_splits_at_the_first_slash_and_checks_the_effort() {
        let catalog = catalog();
        let split = json!({"providerID": "router", "id": "a/m"});
        assert_eq!(
            catalog.reference("router/a/m", None),
            Some((split.clone(), true))
        );
        assert_eq!(
            catalog.reference("router/a/m", Some(Effort::Low)),
            Some((split, false))
        );
        let (reference, offered) = catalog.reference("acme/m", Some(Effort::XHigh)).unwrap();
        assert!(offered);
        assert_eq!(reference["variant"], "xhigh");
    }

    #[test]
    fn logins_are_named_without_their_labels() {
        let mut catalog = catalog();
        let free = AuthState::SignedIn {
            method: Some("Free models, no login".into()),
        };
        assert_eq!(catalog.auth(), free);
        catalog.integrations = json!([
            {"id": "openai", "name": "OpenAI", "connections": [{"label": "me@example.com"}]},
            {"id": "x", "name": "X", "connections": []},
        ]);
        let openai = AuthState::SignedIn {
            method: Some("OpenAI".into()),
        };
        assert_eq!(catalog.auth(), openai);
        catalog.integrations = json!([]);
        catalog.models.clear();
        assert_eq!(catalog.auth(), AuthState::SignedOut);
    }

    #[test]
    fn go_limits() {
        assert_eq!(limits(&json!({"data": null})), None);
        let meter =
            |percent, limited| json!({"percent": percent, "limited": limited, "resetsAt": 5000});
        let answer = json!({"data": {
            "workspace": {"id": "wrk_1", "name": "private"},
            "go": {"rolling": meter(99, true), "weekly": meter(40, false), "monthly": meter(20, false)},
        }});
        let limits = limits(&answer).unwrap();
        let used: Vec<f32> = limits.windows.iter().map(|w| w.used_percent).collect();
        assert_eq!(used, [100.0, 40.0, 20.0]);
        assert_eq!(limits.windows[1].resets_at, Some(Timestamp(5000)));
        assert!(!limits.account.unwrap().contains("wrk"));
    }

    #[test]
    fn versions() {
        assert_eq!(major("opencode v2.6.7"), Some(2));
        assert_eq!(major("1.4.0"), Some(1));
        assert_eq!(major("local"), None);
    }
}
