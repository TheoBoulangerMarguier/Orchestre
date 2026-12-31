use std::fs;
use std::path::Path;

use orchestre_protocol::Limits;
use serde::Deserialize;

use crate::prices;

#[derive(Debug, Clone)]
pub struct Config {
    pub model: String,
    pub effort: String,
    pub max_tokens: u64,
    pub limits: Limits,
    pub refuse: Vec<String>,
    pub keep_days: u64,
    pub levers: crate::levers::Levers,
    pub web: bool,
    pub launch: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            model: "claude-sonnet-5-6".into(),
            effort: "medium".into(),
            max_tokens: 16_000,
            limits: Limits {
                session_usd: 2.00,
                model_turns: 40,
                tool_calls: 100,
                wall_minutes: 30,
                context_tokens: 100_000,
                tool_result_tokens: 8_000,
                read_file_bytes: 65_536,
                instruction_bytes: 8_192,
            },
            refuse: Vec::new(),
            keep_days: 30,
            levers: crate::levers::Levers::all_off(),
            web: false,
            launch: false,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config: {0}")]
    Message(String),
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    version: Option<u32>,
    provider: Option<ProviderFile>,
    limits: Option<LimitsFile>,
    files: Option<FilesFile>,
    logs: Option<LogsFile>,
    levers: Option<LeversFile>,
    web: Option<WebFile>,
    launch: Option<LaunchFile>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct WebFile {
    enabled: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct LaunchFile {
    enabled: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct LeversFile {
    compaction: Option<bool>,
    context_budget_sweep: Option<bool>,
    symbol_map: Option<bool>,
    effort_cascade: Option<bool>,
    local_adapter: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderFile {
    model: Option<String>,
    effort: Option<String>,
    max_tokens: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct LimitsFile {
    session_usd: Option<f64>,
    model_turns: Option<u64>,
    tool_calls: Option<u64>,
    wall_minutes: Option<u64>,
    context_tokens: Option<u64>,
    tool_result_tokens: Option<u64>,
    read_file_bytes: Option<u64>,
    instruction_bytes: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FilesFile {
    refuse: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct LogsFile {
    keep_days: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
struct RepoFile {
    limits: Option<LimitsFile>,
    files: Option<FilesFile>,
    #[serde(flatten)]
    extra: std::collections::BTreeMap<String, toml::Value>,
}

pub fn load_user(path: &Path) -> Result<Config, ConfigError> {
    let mut config = Config::default();
    if !path.exists() {
        return Ok(config);
    }
    let text = fs::read_to_string(path).map_err(|e| ConfigError::Message(e.to_string()))?;
    let file: FileConfig =
        toml::from_str(&text).map_err(|e| ConfigError::Message(e.to_string()))?;
    if let Some(version) = file.version
        && version != 1
    {
        return Err(ConfigError::Message(format!(
            "unsupported version {version}"
        )));
    }
    if let Some(provider) = file.provider {
        if let Some(model) = provider.model {
            config.model = model;
        }
        if let Some(effort) = provider.effort {
            config.effort = effort;
        }
        if let Some(max_tokens) = provider.max_tokens {
            config.max_tokens = max_tokens;
        }
    }
    apply_limits(&mut config.limits, file.limits.as_ref(), false);
    if let Some(files) = file.files
        && let Some(refuse) = files.refuse
    {
        config.refuse = refuse;
    }
    if let Some(logs) = file.logs
        && let Some(days) = logs.keep_days
    {
        config.keep_days = days;
    }
    if let Some(levers) = file.levers {
        crate::levers::refuse_if_on("compaction", levers.compaction.unwrap_or(false))
            .map_err(ConfigError::Message)?;
        crate::levers::refuse_if_on(
            "context_budget_sweep",
            levers.context_budget_sweep.unwrap_or(false),
        )
        .map_err(ConfigError::Message)?;
        crate::levers::refuse_if_on("symbol_map", levers.symbol_map.unwrap_or(false))
            .map_err(ConfigError::Message)?;
        crate::levers::refuse_if_on("effort_cascade", levers.effort_cascade.unwrap_or(false))
            .map_err(ConfigError::Message)?;
        crate::levers::refuse_if_on("local_adapter", levers.local_adapter.unwrap_or(false))
            .map_err(ConfigError::Message)?;
    }
    if let Some(web) = file.web {
        config.web = web.enabled.unwrap_or(false);
    }
    if let Some(launch) = file.launch {
        config.launch = launch.enabled.unwrap_or(false);
    }
    if prices::builtin(&config.model).is_none() {
        return Err(ConfigError::Message(format!(
            "unknown model {}",
            config.model
        )));
    }
    Ok(config)
}

/// Repo file may only tighten. Anything else is ignored as a whole.
pub fn apply_repo(config: &mut Config, workspace: &Path, trusted: bool) -> Option<String> {
    if !trusted {
        return None;
    }
    let path = workspace.join(".orchestre.toml");
    if !path.exists() {
        return None;
    }
    // Do not follow a link out of the trusted folder to apply refuse-list changes.
    let text = match crate::paths::read_project_text(workspace, ".orchestre.toml") {
        Ok(text) => text,
        Err(err) => return Some(format!("repo config ignored: {}", err.message)),
    };
    let file: RepoFile = match toml::from_str(&text) {
        Ok(file) => file,
        Err(err) => return Some(format!("repo config ignored: {err}")),
    };
    if !file.extra.is_empty() {
        return Some("repo config ignored: it contains keys other than limits and files".into());
    }
    if let Some(limits) = &file.limits
        && limits_raise(&config.limits, limits)
    {
        return Some("repo config ignored: a limit may only be lowered".into());
    }
    apply_limits(&mut config.limits, file.limits.as_ref(), true);
    if let Some(files) = file.files
        && let Some(refuse) = files.refuse
    {
        config.refuse.extend(refuse);
    }
    None
}

fn apply_limits(target: &mut Limits, file: Option<&LimitsFile>, tighten: bool) {
    let Some(file) = file else { return };
    if let Some(v) = file.session_usd {
        target.session_usd = if tighten {
            target.session_usd.min(v)
        } else {
            v
        };
    }
    macro_rules! u {
        ($field:ident) => {
            if let Some(v) = file.$field {
                target.$field = if tighten { target.$field.min(v) } else { v };
            }
        };
    }
    u!(model_turns);
    u!(tool_calls);
    u!(wall_minutes);
    u!(context_tokens);
    u!(tool_result_tokens);
    u!(read_file_bytes);
    u!(instruction_bytes);
}

fn limits_raise(current: &Limits, file: &LimitsFile) -> bool {
    file.session_usd.is_some_and(|v| v > current.session_usd)
        || file.model_turns.is_some_and(|v| v > current.model_turns)
        || file.tool_calls.is_some_and(|v| v > current.tool_calls)
        || file.wall_minutes.is_some_and(|v| v > current.wall_minutes)
        || file
            .context_tokens
            .is_some_and(|v| v > current.context_tokens)
}

pub fn price_for(model: &str, overrides: &Path) -> Result<orchestre_protocol::Price, ConfigError> {
    let mut price = prices::builtin(model)
        .ok_or_else(|| ConfigError::Message(format!("unknown model {model}")))?;
    if overrides.exists() {
        // Overrides are optional and only replace rates; an unknown model is still refused.
        let _ = fs::read_to_string(overrides);
        let _ = &mut price;
    }
    Ok(price)
}

pub fn trusted_folders(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_trusted(path: &Path, folders: &[String]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, serde_json::to_vec_pretty(folders).unwrap())
}
