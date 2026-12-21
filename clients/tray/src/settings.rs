//! The tray's settings: a TOML file in the OS config folder, never a key. Keys
//! live in the OS keyring (`secrets.rs`); this module also decides which of
//! them, and which addresses, the brain the app starts gets in its environment.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use freefall_client_core::owner;
use serde::{Deserialize, Serialize};

use crate::secrets::Secrets;

pub const CLEARTEXT_COPY: &str =
    "Screenshots would cross your network unencrypted. Use https, an SSH tunnel, or allow it below.";
pub const CREDENTIALS_COPY: &str =
    "Remove the user name and password from the address. Put keys in Falling Fast's key settings instead.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Look {
    #[default]
    FollowSystem,
    LiquidGlass,
    SmokedGlass,
}

/// What Auto picked: a Dexter server (maybe the loopback one, which is in no
/// list) or the local vision pointer (its `vlm:<vendor>:<model>` spec).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoPick {
    Dexter(DexterServer),
    Local(String),
}

/// Which Dexter server steers clicks. `Auto` follows `Settings::auto_pointer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PointerMode {
    #[default]
    Auto,
    Off,
    /// Index into `Settings::dexter_servers`.
    Fixed(usize),
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalServer {
    /// `ollama`, `lmstudio`, `vllm` or `openai-compatible`.
    pub vendor: String,
    /// Empty = the brain's default for that vendor.
    pub address: String,
    pub allow_cleartext: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DexterServer {
    pub name: String,
    /// `ws://host:port/ws` or `wss://...`.
    pub url: String,
    pub allow_cleartext: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// A provider name from `PROVIDERS`.
    pub provider: String,
    /// Empty = the provider's default model.
    pub model: String,
    pub confirm_countdown_s: f64,
    /// Ask before sending, deleting, paying and passwords. Off covers only
    /// what the person asks for in the app: other AIs still ask, and so does
    /// quitting an app or closing a window.
    pub confirmations: bool,
    /// Refuse dangerous terminal commands. Off: they ask like any risky step,
    /// and run unasked when `confirmations` is off too. Never off for other AIs.
    pub hard_blocks: bool,
    /// The safety check runs in the brain (words, no screenshot, no tokens)
    /// even with an OpenAI key saved.
    pub offline_check: bool,
    pub ptt_key: String,
    pub start_at_login: bool,
    pub look: Look,
    pub speak_replies: bool,
    pub drive_consent: bool,
    pub local: LocalServer,
    pub pointer: PointerMode,
    pub dexter_servers: Vec<DexterServer>,
    /// Auto's second tier: a local vision model, `vlm:<vendor>:<model>`
    /// (Local engines sets it up); empty when there is none.
    pub local_pointer: String,
    pub mcp_http: bool,
    /// What Auto picked (set by the pointer timing check, never saved).
    #[serde(skip)]
    pub auto_pointer: Option<AutoPick>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            provider: PROVIDERS[0].name.into(),
            model: String::new(),
            confirm_countdown_s: 10.0,
            confirmations: true,
            hard_blocks: true,
            offline_check: false,
            ptt_key: "Ctrl+Space".into(),
            start_at_login: false,
            look: Look::default(),
            speak_replies: true,
            drive_consent: false,
            local: LocalServer {
                vendor: "ollama".into(),
                ..LocalServer::default()
            },
            pointer: PointerMode::default(),
            dexter_servers: Vec::new(),
            local_pointer: String::new(),
            mcp_http: false,
            auto_pointer: None,
        }
    }
}

/// A provider the app offers: same names, vendors, key names and default
/// models as `app/Sources/FreefallCore/BrainLaunch.swift`.
pub struct Provider {
    pub name: &'static str,
    /// The brain's spec prefix.
    pub vendor: &'static str,
    /// Keyring account = environment variable name; `None` needs no key.
    pub key_account: Option<&'static str>,
    pub default_model: &'static str,
    pub key_hint: &'static str,
}

pub const PROVIDERS: [Provider; 8] = [
    Provider {
        name: "OpenRouter",
        vendor: "openrouter",
        key_account: Some("OPENROUTER_API_KEY"),
        default_model: "google/gemini-3.1-flash-lite",
        key_hint: "One key for many models: openrouter.ai/keys",
    },
    Provider {
        name: "OpenAI",
        vendor: "openai",
        key_account: Some("OPENAI_API_KEY"),
        default_model: "gpt-6-luna",
        key_hint: "platform.openai.com/api-keys",
    },
    Provider {
        name: "Anthropic",
        vendor: "anthropic",
        key_account: Some("ANTHROPIC_API_KEY"),
        default_model: "claude-haiku-5-5",
        key_hint: "console.anthropic.com/settings/keys",
    },
    Provider {
        name: "Gemini",
        vendor: "gemini",
        key_account: Some("GEMINI_API_KEY"),
        default_model: "gemini-3.1-flash-lite",
        key_hint: "aistudio.google.com/apikey",
    },
    Provider {
        name: "DeepSeek",
        vendor: "deepseek",
        key_account: Some("DEEPSEEK_API_KEY"),
        default_model: "deepseek-flash",
        key_hint: "platform.deepseek.com/api_keys",
    },
    Provider {
        name: "Local",
        vendor: "ollama",
        key_account: None,
        default_model: "qwen2.5vl:7b",
        key_hint: "Runs on this computer or your network, no key needed",
    },
    Provider {
        name: "ChatGPT plan",
        vendor: "chatgpt",
        key_account: None,
        default_model: "default",
        key_hint: "Uses your own Codex CLI (codex login), no API key",
    },
    Provider {
        name: "Demo",
        vendor: "fake",
        key_account: None,
        default_model: "demo",
        key_hint: "A scripted model for a first look: no key, no network",
    },
];

/// Unknown names fall back to the first provider, like the Mac app.
pub fn provider(name: &str) -> &'static Provider {
    PROVIDERS
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(name))
        .unwrap_or(&PROVIDERS[0])
}

/// The loopback Dexter server Auto always tries first (a PC that runs Dexter
/// itself needs no entry). No owner server may take this name.
pub const THIS_PC: &str = "this PC";
pub const LOOPBACK_DEXTER_URL: &str = "ws://127.0.0.1:8770/ws";
/// Its port (the URL above says the same; a test checks).
pub const LOOPBACK_DEXTER_PORT: u16 = 8770;

/// A Dexter-1 server on this computer at `port`.
pub fn loopback_dexter_url(port: u16) -> String {
    format!("ws://127.0.0.1:{port}/ws")
}

/// Whether the brain the app starts uses a Dexter on this computer: Auto
/// picked the loopback server. Otherwise a server the app started has no use.
pub fn uses_local_dexter(s: &Settings) -> bool {
    pointer_server(s).is_some_and(|d| d.url == LOOPBACK_DEXTER_URL) && s.pointer == PointerMode::Auto
}

/// Keyring account of one Dexter server's key (the brain reads `FREEFALL_DEXTER_KEY`).
pub fn dexter_key_account(server_name: &str) -> String {
    format!("FREEFALL_DEXTER_KEY:{server_name}")
}

pub const LOCAL_VENDORS: [&str; 4] = ["ollama", "lmstudio", "vllm", "openai-compatible"];

/// The brain's `--provider` value, e.g. `openrouter:google/gemini-3.1-flash-lite`.
pub fn spec(s: &Settings) -> String {
    let p = provider(&s.provider);
    let vendor = if p.name == "Local" {
        local_vendor(&s.local)
    } else {
        p.vendor
    };
    let model = s.model.trim();
    format!("{vendor}:{}", if model.is_empty() { p.default_model } else { model })
}

fn local_vendor(local: &LocalServer) -> &'static str {
    LOCAL_VENDORS
        .iter()
        .copied()
        .find(|v| *v == local.vendor)
        .unwrap_or("ollama")
}

/// The Dexter server the brain gets, if any: the fixed one, or Auto's pick.
pub fn pointer_server(s: &Settings) -> Option<&DexterServer> {
    match (s.pointer, &s.auto_pointer) {
        (PointerMode::Auto, Some(AutoPick::Dexter(server))) => Some(server),
        (PointerMode::Fixed(i), _) => s.dexter_servers.get(i),
        _ => None,
    }
}

/// The local vision pointer the brain gets, if Auto picked it.
pub fn pointer_local(s: &Settings) -> Option<&str> {
    match (s.pointer, &s.auto_pointer) {
        (PointerMode::Auto, Some(AutoPick::Local(spec))) => Some(spec),
        _ => None,
    }
}

/// The vendor of a `vlm:<vendor>:<model>` spec, if it is one.
pub fn local_pointer_vendor(spec: &str) -> Option<&str> {
    let (vendor, model) = spec.strip_prefix("vlm:")?.split_once(':')?;
    (!vendor.is_empty() && !model.trim().is_empty()).then_some(vendor)
}

/// The local pointer's server address for the brain: the Local server's,
/// when it is the same kind (Ollama, LM Studio...) and set; else none, and
/// the brain uses that kind's usual address.
pub fn local_pointer_env(s: &Settings, spec: &str) -> Vec<(String, String)> {
    let mut env = Vec::new();
    if let Some(vendor) = local_pointer_vendor(spec)
        && vendor == local_vendor(&s.local)
        && !s.local.address.trim().is_empty()
        && !address_refused(&s.local.address)
    {
        let name = vendor.to_uppercase().replace('-', "_");
        env.push((format!("FREEFALL_{name}_BASE_URL"), s.local.address.trim().to_owned()));
        if s.local.allow_cleartext {
            env.push(("FREEFALL_ALLOW_CLEARTEXT_BASE_URL".into(), "1".into()));
        }
    }
    env
}

/// What the brain the app starts gets in its environment (on top of the app's
/// own): keys (child process only, never arguments or files), their names,
/// the exit-with-app switch, the local address and the pointer lane. An `Err`
/// is the keyring's plain message (locked, or no Secret Service running): it
/// must never be taken for a missing key.
pub fn brain_env(s: &Settings, secrets: &Secrets) -> Result<Vec<(String, String)>, String> {
    let mut env: Vec<(String, String)> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let give = |env: &mut Vec<(String, String)>, names: &mut Vec<String>, name: &str, value: String| {
        if !value.is_empty() {
            names.push(name.to_owned());
            env.push((name.to_owned(), value));
        }
    };
    let p = provider(&s.provider);
    // The OpenAI key also serves push-to-talk speech-to-text and the safety checker.
    for account in [p.key_account, Some("OPENAI_API_KEY")].into_iter().flatten() {
        if names.iter().any(|n| n == account) {
            continue;
        }
        if let Some(v) = secrets.get(account)? {
            give(&mut env, &mut names, account, v);
        }
    }

    if p.name == "Local" && !s.local.address.trim().is_empty() && !address_refused(&s.local.address) {
        let vendor = local_vendor(&s.local).to_uppercase().replace('-', "_");
        env.push((format!("FREEFALL_{vendor}_BASE_URL"), s.local.address.trim().to_owned()));
        if s.local.allow_cleartext {
            env.push(("FREEFALL_ALLOW_CLEARTEXT_BASE_URL".into(), "1".into()));
        }
    }
    let mut dexter_key = None;
    if let Some(server) = pointer_server(s).filter(|d| !d.url.trim().is_empty() && !address_refused(&d.url)) {
        env.push(("FREEFALL_POINTER".into(), "dexter".into()));
        env.push(("FREEFALL_DEXTER_URL".into(), server.url.trim().to_owned()));
        if server.allow_cleartext {
            env.push(("FREEFALL_DEXTER_ALLOW_CLEARTEXT".into(), "1".into()));
        }
        dexter_key = secrets.get(&dexter_key_account(&server.name))?;
    }
    if let Some(k) = dexter_key {
        give(&mut env, &mut names, "FREEFALL_DEXTER_KEY", k);
    }
    if let Some(spec) = pointer_local(s) {
        env.push(("FREEFALL_POINTER".into(), spec.to_owned()));
        for (name, value) in local_pointer_env(s, spec) {
            if !env.iter().any(|(n, _)| *n == name) {
                env.push((name, value));
            }
        }
    }

    // Always said, so a config file or the shell never makes the switch in
    // Settings show something else than what the brain does.
    env.push(("FREEFALL_CONFIRMATIONS".into(), s.confirmations.to_string()));
    env.push(("FREEFALL_HARD_BLOCKS".into(), s.hard_blocks.to_string()));
    if s.offline_check {
        env.push(("FREEFALL_DECIDER".into(), "local".into()));
    }

    names.sort();
    env.push(("FREEFALL_APP_KEYS".into(), names.join(",")));
    env.push(("FREEFALL_EXIT_WITH_APP".into(), "1".into()));
    env.push(("PYTHONUNBUFFERED".into(), "1".into()));
    Ok(env)
}

/// Variables `brain_env` may set for settings the user controls; the brain the
/// app starts must not inherit them from the user's shell (Pointer Off stays off).
pub const MANAGED_ENV: [&str; 11] = [
    "FREEFALL_POINTER",
    "FREEFALL_DEXTER_URL",
    "FREEFALL_DEXTER_ALLOW_CLEARTEXT",
    "FREEFALL_ALLOW_CLEARTEXT_BASE_URL",
    "FREEFALL_OLLAMA_BASE_URL",
    "FREEFALL_LMSTUDIO_BASE_URL",
    "FREEFALL_VLLM_BASE_URL",
    "FREEFALL_OPENAI_COMPATIBLE_BASE_URL",
    "FREEFALL_DEXTER_KEY",
    owner::TOKEN_ENV,
    owner::BRAIN_ENV,
];

/// True for an address with a user name or password: refused, as the brain does.
pub fn address_refused(url: &str) -> bool {
    authority(url).is_some_and(|a| a.contains('@'))
}

/// Copy to show next to an address field, if it needs any: plain `http://` or
/// `ws://` to a host that is not this computer, or credentials in the address.
pub fn address_warning(url: &str) -> Option<&'static str> {
    if address_refused(url) {
        return Some(CREDENTIALS_COPY);
    }
    let scheme = url.trim().split("://").next().unwrap_or("").to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "ws") {
        return None;
    }
    let host = host_of(authority(url)?);
    (!is_loopback(host)).then_some(CLEARTEXT_COPY)
}

fn authority(url: &str) -> Option<&str> {
    let rest = url.trim().split_once("://")?.1;
    Some(rest.split(['/', '?', '#']).next().unwrap_or(""))
}

fn host_of(authority: &str) -> &str {
    if let Some(v6) = authority.strip_prefix('[') {
        return v6.split(']').next().unwrap_or("");
    }
    authority.split(':').next().unwrap_or("")
}

fn is_loopback(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    host == "localhost" || host == "::1" || host.strip_prefix("127.").is_some_and(|r| r.split('.').count() == 3)
}

// ---------------------------------------------------------------- files

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// `portal-tokens.toml` beside the settings: Wayland's restore tokens.
pub fn portal_tokens_path() -> Option<PathBuf> {
    settings_path().map(|p| p.with_file_name("portal-tokens.toml"))
}

/// The screen sharing portal's restore tokens, one per stream kind (the full
/// screen, with or without Drive's remote desktop, and each app by name), so
/// the compositor's dialog shows once per app, across restarts too. They
/// reopen what the user shared, so they live in a file of their own that
/// only the user can read (0600), written whole through a temporary file
/// and a rename, and are never logged.
#[derive(Default)]
pub struct PortalTokens {
    path: Option<PathBuf>,
    tokens: BTreeMap<String, String>,
}

impl PortalTokens {
    /// The tokens kept at `path`; a missing or unreadable file is none.
    pub fn load(path: Option<PathBuf>) -> PortalTokens {
        let tokens = path
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default();
        PortalTokens { path, tokens }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.tokens.get(key).map(String::as_str)
    }

    /// Keep `token` under `key` (None forgets it) and save.
    pub fn set(&mut self, key: &str, token: Option<String>) -> Result<(), String> {
        let changed = match token {
            Some(t) => self.tokens.insert(key.to_string(), t.clone()).as_ref() != Some(&t),
            None => self.tokens.remove(key).is_some(),
        };
        match (&self.path, changed) {
            (Some(path), true) => {
                let text =
                    toml::to_string(&self.tokens).map_err(|e| format!("Could not write the portal's choices: {e}"))?;
                write_private(path, &text)
            }
            _ => Ok(()),
        }
    }
}

/// Write `text` to `path` readable by the user only, whole or not at all.
fn write_private(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let fail = |e: std::io::Error| format!("Could not write {}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(fail)?;
    }
    let temp = path.with_extension("toml.tmp");
    let _ = std::fs::remove_file(&temp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temp).map_err(fail)?;
    file.write_all(text.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(fail)?;
    drop(file);
    std::fs::rename(&temp, path).map_err(fail)
}

/// `~/.config/freefall/tray.toml`, or `%APPDATA%\Freefall\tray.toml`.
pub fn settings_path() -> Option<PathBuf> {
    if cfg!(windows) {
        env_dir("APPDATA").map(|d| d.join("Freefall").join("tray.toml"))
    } else {
        let base = env_dir("XDG_CONFIG_HOME").or_else(|| home().map(|h| h.join(".config")))?;
        Some(base.join("freefall").join("tray.toml"))
    }
}

/// The brain's log (keys scrubbed before they are written).
pub fn brain_log_path() -> Option<PathBuf> {
    if cfg!(windows) {
        env_dir("LOCALAPPDATA").map(|d| d.join("Freefall").join("brain.log"))
    } else {
        let base = env_dir("XDG_STATE_HOME").or_else(|| home().map(|h| h.join(".local").join("state")))?;
        Some(base.join("freefall").join("brain.log"))
    }
}

/// Where local engines are installed: `~/.local/share/freefall/engines`, or
/// `%LOCALAPPDATA%\Freefall\engines`.
pub fn engines_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        env_dir("LOCALAPPDATA").map(|d| d.join("Freefall").join("engines"))
    } else {
        let base = env_dir("XDG_DATA_HOME").or_else(|| home().map(|h| h.join(".local").join("share")))?;
        Some(base.join("freefall").join("engines"))
    }
}

/// The confirm pill's countdown when the setting is unusable.
pub const CONFIRM_COUNTDOWN_DEFAULT_S: f64 = 10.0;
/// The longest the pill waits, whatever the file says.
pub const CONFIRM_COUNTDOWN_MAX_S: f64 = 120.0;

/// The name a Dexter server may be saved under: not empty, not taken (case
/// ignored), not the loopback server's.
fn check_server_name(servers: &[DexterServer], name: &str, except: Option<usize>) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 60 || name.chars().any(char::is_control) {
        return Err("Give the server a short name.".into());
    }
    let taken = name.eq_ignore_ascii_case(THIS_PC)
        || servers
            .iter()
            .enumerate()
            .any(|(i, d)| Some(i) != except && d.name.trim().eq_ignore_ascii_case(name));
    if taken {
        return Err(format!("There is already a server called {name}."));
    }
    Ok(name.to_owned())
}

impl Settings {
    /// Adds a Dexter server and returns its index.
    pub fn add_dexter_server(&mut self, name: &str, url: &str) -> Result<usize, String> {
        let name = check_server_name(&self.dexter_servers, name, None)?;
        self.dexter_servers.push(DexterServer {
            name,
            url: url.trim().to_owned(),
            allow_cleartext: false,
        });
        Ok(self.dexter_servers.len() - 1)
    }

    /// Renames a Dexter server in the list; returns the old and new names.
    /// Its key is another matter (`settings_edit::KeyOp`: the keyring may be
    /// slow, so it is not touched here).
    pub fn rename_dexter_server(&mut self, index: usize, name: &str) -> Result<(String, String), String> {
        let name = check_server_name(&self.dexter_servers, name, Some(index))?;
        let server = self.dexter_servers.get_mut(index).ok_or("That server is gone.")?;
        let old = std::mem::replace(&mut server.name, name.clone());
        Ok((old, name))
    }

    /// Removes a Dexter server from the list and returns its name (its key is
    /// `settings_edit::KeyOp`'s); a fixed choice of a later one follows it.
    pub fn remove_dexter_server(&mut self, index: usize) -> Result<String, String> {
        if index >= self.dexter_servers.len() {
            return Err("That server is gone.".into());
        }
        let name = self.dexter_servers.remove(index).name;
        self.pointer = match self.pointer {
            PointerMode::Fixed(i) if i == index => PointerMode::Auto,
            PointerMode::Fixed(i) if i > index => PointerMode::Fixed(i - 1),
            other => other,
        };
        Ok(name)
    }

    /// The confirm countdown in seconds: a missing, negative or zero value
    /// (or NaN, from a hand-edited file) is the default, and it never waits
    /// longer than two minutes. The pill also caps it at the brain's
    /// `countdown_s`.
    pub fn confirm_countdown(&self) -> f64 {
        let s = self.confirm_countdown_s;
        if s.is_finite() && s > 0.0 {
            s.min(CONFIRM_COUNTDOWN_MAX_S)
        } else {
            CONFIRM_COUNTDOWN_DEFAULT_S
        }
    }

    /// A missing file is the defaults; a broken one is an error to show.
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str::<Self>(&text)
                .map(|mut s| {
                    // A hand-edited NaN or negative countdown is read as the default.
                    s.confirm_countdown_s = s.confirm_countdown();
                    s
                })
                .map_err(|e| format!("Settings file is not valid: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("Could not read settings: {e}")),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string_pretty(self).map_err(|e| format!("Could not write settings: {e}"))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
        }
        std::fs::write(path, text).map_err(|e| format!("Could not write settings: {e}"))
    }

    /// The consent sheet's Allow: Drive's consent goes into the settings file
    /// at `path`, everything else in it as it was. A file that cannot be
    /// read is left alone.
    pub fn consent_to_drive(path: &Path) -> Result<(), String> {
        let mut settings = Self::load(path)?;
        settings.drive_consent = true;
        settings.save(path)
    }
}

// ---------------------------------------------------------------- start at login

/// Linux: `~/.config/autostart/freefall-tray.desktop`; Windows: the per-user Run key.
pub fn apply_start_at_login(on: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows_run_key(on)
    }
    #[cfg(not(windows))]
    {
        let home = home().ok_or("Could not find your home folder.")?;
        let exe = std::env::current_exe().map_err(|e| format!("Could not find the app: {e}"))?;
        write_autostart(&home, on, &exe)
    }
}

#[cfg(not(windows))]
fn write_autostart(home: &Path, on: bool, exe: &Path) -> Result<(), String> {
    let file = home.join(".config").join("autostart").join("freefall-tray.desktop");
    if !on {
        return match std::fs::remove_file(&file) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("Could not turn off start at login: {e}")),
        };
    }
    let exec = exe.display().to_string().replace('\\', "\\\\").replace('"', "\\\"");
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=Falling Fast\nExec=\"{exec}\"\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
    );
    std::fs::create_dir_all(file.parent().unwrap_or(home))
        .and_then(|()| std::fs::write(&file, entry))
        .map_err(|e| format!("Could not turn on start at login: {e}"))
}

#[cfg(windows)]
fn windows_run_key(on: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    let exe = std::env::current_exe().map_err(|e| format!("Could not find the app: {e}"))?;
    let mut cmd = std::process::Command::new("reg");
    if on {
        cmd.args(["add", KEY, "/v", "Falling Fast", "/t", "REG_SZ", "/f", "/d"])
            .arg(format!("\"{}\"", exe.display()));
    } else {
        cmd.args(["delete", KEY, "/v", "Falling Fast", "/f"]);
    }
    let out = cmd
        .creation_flags(0x0800_0000)
        .output()
        .map_err(|e| format!("Could not change start at login: {e}"))?;
    // Deleting a value that is not there is fine.
    if out.status.success() || !on {
        return Ok(());
    }
    Err("Could not change start at login.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "sk-or-v1-0123456789abcdef";

    #[test]
    fn the_confirm_countdown_is_clamped() {
        let with = |s: f64| {
            Settings {
                confirm_countdown_s: s,
                ..Settings::default()
            }
            .confirm_countdown()
        };
        assert_eq!(with(6.5), 6.5);
        assert_eq!(with(f64::NAN), CONFIRM_COUNTDOWN_DEFAULT_S);
        assert_eq!(with(-3.0), CONFIRM_COUNTDOWN_DEFAULT_S);
        assert_eq!(with(0.0), CONFIRM_COUNTDOWN_DEFAULT_S);
        assert_eq!(with(f64::INFINITY), CONFIRM_COUNTDOWN_DEFAULT_S);
        assert_eq!(with(900.0), CONFIRM_COUNTDOWN_MAX_S);
    }

    #[test]
    fn loading_clamps_a_hand_edited_countdown() {
        let dir = temp("clamp");
        let file = dir.join("tray.toml");
        for (text, want) in [
            ("confirm_countdown_s = nan", CONFIRM_COUNTDOWN_DEFAULT_S),
            ("confirm_countdown_s = -4.0", CONFIRM_COUNTDOWN_DEFAULT_S),
            ("confirm_countdown_s = 5000.0", CONFIRM_COUNTDOWN_MAX_S),
            ("confirm_countdown_s = 7.5", 7.5),
        ] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(Settings::load(&file).unwrap().confirm_countdown_s, want, "{text}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn server_names_are_unique() {
        let mut s = Settings::default();
        s.add_dexter_server("home-box", "ws://100.64.0.2:8770/ws").unwrap();
        s.add_dexter_server("work", "wss://dexter.example.com/ws").unwrap();
        for bad in ["", "  ", "HOME-BOX", " home-box ", "This PC"] {
            assert!(s.add_dexter_server(bad, "ws://x/ws").is_err(), "{bad:?}");
        }
        assert_eq!(s.dexter_servers.len(), 2);
        assert!(s.rename_dexter_server(1, "home-box").is_err(), "taken by the other");
        assert_eq!(
            s.rename_dexter_server(0, "ryzen"),
            Ok(("home-box".into(), "ryzen".into()))
        );
        // A server may be renamed to its own name in another case.
        assert_eq!(s.rename_dexter_server(0, "Ryzen"), Ok(("ryzen".into(), "Ryzen".into())));
    }

    #[test]
    fn removing_a_server_keeps_a_fixed_choice_pointing_right() {
        let mut s = Settings::default();
        for name in ["a", "b", "c"] {
            s.add_dexter_server(name, "ws://x/ws").unwrap();
        }
        s.pointer = PointerMode::Fixed(2);
        assert_eq!(s.remove_dexter_server(0), Ok("a".into()));
        assert_eq!(s.pointer, PointerMode::Fixed(1));
        assert_eq!(s.dexter_servers[1].name, "c");
        assert_eq!(s.remove_dexter_server(1), Ok("c".into()));
        assert_eq!(s.pointer, PointerMode::Auto);
        assert!(s.remove_dexter_server(5).is_err());
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("freefall-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn env_of(s: &Settings, secrets: &Secrets) -> Vec<(String, String)> {
        brain_env(s, secrets).unwrap()
    }

    #[test]
    fn a_keyring_error_is_an_error_not_a_missing_key() {
        let failing = Secrets::failing();
        let err = brain_env(&Settings::default(), &failing).unwrap_err();
        assert!(err.contains("keyring"), "{err}");
        let s = Settings {
            provider: "Demo".into(),
            pointer: PointerMode::Fixed(0),
            dexter_servers: vec![DexterServer {
                name: "a".into(),
                url: "ws://127.0.0.1:8770/ws".into(),
                allow_cleartext: false,
            }],
            ..Settings::default()
        };
        assert!(brain_env(&s, &failing).is_err(), "the Dexter key lookup too");
    }

    fn get<'a>(env: &'a [(String, String)], name: &str) -> Option<&'a str> {
        env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    #[test]
    fn the_brain_is_told_about_prompts_and_the_offline_check() {
        let secrets = Secrets::in_memory();
        let env = env_of(&Settings::default(), &secrets);
        assert_eq!(
            get(&env, "FREEFALL_CONFIRMATIONS"),
            Some("true"),
            "on, whatever a config file says"
        );
        assert_eq!(get(&env, "FREEFALL_HARD_BLOCKS"), Some("true"));
        assert_eq!(get(&env, "FREEFALL_DECIDER"), None);
        let s = Settings {
            confirmations: false,
            hard_blocks: false,
            offline_check: true,
            ..Settings::default()
        };
        let env = env_of(&s, &secrets);
        assert_eq!(get(&env, "FREEFALL_CONFIRMATIONS"), Some("false"));
        assert_eq!(get(&env, "FREEFALL_HARD_BLOCKS"), Some("false"));
        assert_eq!(get(&env, "FREEFALL_DECIDER"), Some("local"));
        // A settings file from before the switches keeps asking and blocking.
        let old = toml::from_str::<Settings>("model = \"x\"").unwrap();
        assert!(old.confirmations && old.hard_blocks);
    }

    #[test]
    fn portal_tokens_round_trip_readable_by_the_user_only() {
        let dir = temp("tokens");
        let path = dir.join("portal-tokens.toml");
        let mut tokens = PortalTokens::load(Some(path.clone()));
        assert_eq!(tokens.get("screen"), None, "no file: no tokens");
        tokens.set("screen", Some("t1".into())).unwrap();
        tokens.set("app:gedit", Some("t2".into())).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert!(!dir.join("portal-tokens.toml.tmp").exists(), "written through a rename");
        let again = PortalTokens::load(Some(path.clone()));
        assert_eq!((again.get("screen"), again.get("app:gedit")), (Some("t1"), Some("t2")));
        tokens.set("screen", None).unwrap();
        assert_eq!(PortalTokens::load(Some(path.clone())).get("screen"), None);
        std::fs::write(&path, "[[[").unwrap();
        assert_eq!(
            PortalTokens::load(Some(path)).get("app:gedit"),
            None,
            "a broken file is none"
        );
    }

    #[test]
    fn drive_consent_is_saved_with_the_rest_kept() {
        let dir = temp("consent");
        let path = dir.join("tray.toml");
        Settings::consent_to_drive(&path).expect("a new file");
        assert!(Settings::load(&path).unwrap().drive_consent);

        let mine = Settings {
            confirm_countdown_s: 6.0,
            speak_replies: false,
            ..Settings::default()
        };
        mine.save(&path).unwrap();
        Settings::consent_to_drive(&path).expect("saved");
        assert_eq!(
            Settings::load(&path).unwrap(),
            Settings {
                drive_consent: true,
                ..mine
            }
        );

        std::fs::write(&path, "look = [").unwrap();
        assert!(Settings::consent_to_drive(&path).is_err());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "look = [",
            "a broken file is not overwritten"
        );
    }

    #[test]
    fn settings_round_trip() {
        let dir = temp("round-trip");
        let path = dir.join("nested").join("tray.toml");
        let mut s = Settings {
            provider: "Local".into(),
            model: "qwen2.5vl:7b".into(),
            confirm_countdown_s: 6.5,
            look: Look::SmokedGlass,
            drive_consent: true,
            pointer: PointerMode::Fixed(1),
            mcp_http: true,
            ..Settings::default()
        };
        s.local = LocalServer {
            vendor: "vllm".into(),
            address: "https://box.lan:8000/v1".into(),
            allow_cleartext: false,
        };
        s.dexter_servers = vec![
            DexterServer {
                name: "home".into(),
                url: "ws://192.168.1.5:8770/ws".into(),
                allow_cleartext: true,
            },
            DexterServer {
                name: "here".into(),
                url: "ws://127.0.0.1:8770/ws".into(),
                allow_cleartext: false,
            },
        ];
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), s);
        for mode in [PointerMode::Auto, PointerMode::Off] {
            s.pointer = mode;
            s.save(&path).unwrap();
            assert_eq!(Settings::load(&path).unwrap().pointer, mode);
        }
        assert_eq!(Settings::load(&dir.join("missing.toml")).unwrap(), Settings::default());
        std::fs::write(&path, "look = [").unwrap();
        assert!(Settings::load(&path).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn local_needs_no_key_and_keys_go_only_to_the_environment() {
        let secrets = Secrets::in_memory();
        let local = Settings {
            provider: "Local".into(),
            ..Settings::default()
        };
        let env = env_of(&local, &secrets);
        assert_eq!(get(&env, "FREEFALL_APP_KEYS"), Some(""));
        assert_eq!(get(&env, "FREEFALL_EXIT_WITH_APP"), Some("1"));
        assert_eq!(spec(&local), "ollama:qwen2.5vl:7b");

        secrets.set("OPENROUTER_API_KEY", KEY).unwrap();
        let env = env_of(&Settings::default(), &secrets);
        assert_eq!(get(&env, "OPENROUTER_API_KEY"), Some(KEY));
        assert_eq!(get(&env, "FREEFALL_APP_KEYS"), Some("OPENROUTER_API_KEY"));
        assert_eq!(spec(&Settings::default()), "openrouter:google/gemini-3.1-flash-lite");
    }

    #[test]
    fn remote_http_warns_and_sets_cleartext_only_when_allowed() {
        for url in [
            "http://192.168.1.20:11434/v1",
            "http://box.lan:8000/v1",
            "ws://10.0.0.2:8770/ws",
        ] {
            assert_eq!(address_warning(url), Some(CLEARTEXT_COPY), "{url}");
        }
        for url in [
            "https://box.lan/v1",
            "http://localhost:11434/v1",
            "http://127.0.0.1:1234/v1",
            "http://[::1]:8000/v1",
            "wss://box.lan/ws",
        ] {
            assert_eq!(address_warning(url), None, "{url}");
        }

        let secrets = Secrets::in_memory();
        let mut s = Settings {
            provider: "Local".into(),
            ..Settings::default()
        };
        s.local = LocalServer {
            vendor: "lmstudio".into(),
            address: "http://192.168.1.20:1234/v1".into(),
            allow_cleartext: false,
        };
        let env = env_of(&s, &secrets);
        assert_eq!(
            get(&env, "FREEFALL_LMSTUDIO_BASE_URL"),
            Some("http://192.168.1.20:1234/v1")
        );
        assert_eq!(get(&env, "FREEFALL_ALLOW_CLEARTEXT_BASE_URL"), None);
        s.local.allow_cleartext = true;
        assert_eq!(
            get(&env_of(&s, &secrets), "FREEFALL_ALLOW_CLEARTEXT_BASE_URL"),
            Some("1")
        );
        s.local.vendor = "openai-compatible".into();
        assert!(get(&env_of(&s, &secrets), "FREEFALL_OPENAI_COMPATIBLE_BASE_URL").is_some());
        s.local.address.clear();
        assert!(env_of(&s, &secrets).iter().all(|(k, _)| !k.ends_with("_BASE_URL")));
    }

    #[test]
    fn credentials_in_an_address_are_refused() {
        for url in [
            "https://me:secret@box/v1",
            "http://token@127.0.0.1:8000/v1",
            "ws://u:p@host/ws",
        ] {
            assert!(address_refused(url), "{url}");
            assert_eq!(address_warning(url), Some(CREDENTIALS_COPY), "{url}");
        }
        assert!(!address_refused("https://box.lan/v1?x=a@b"));
        let mut s = Settings {
            provider: "Local".into(),
            ..Settings::default()
        };
        s.local.address = "https://me:secret@box/v1".into();
        let env = env_of(&s, &Secrets::in_memory());
        assert!(env.iter().all(|(_, v)| !v.contains("secret")));
    }

    #[test]
    fn dexter_sets_the_pointer_env_for_the_chosen_server_and_nothing_when_off_or_none_chosen() {
        let secrets = Secrets::in_memory();
        secrets.set(&dexter_key_account("home"), "dexter-secret-1").unwrap();
        let mut s = Settings {
            dexter_servers: vec![
                DexterServer {
                    name: "here".into(),
                    url: "ws://127.0.0.1:8770/ws".into(),
                    allow_cleartext: false,
                },
                DexterServer {
                    name: "home".into(),
                    url: "ws://192.168.1.5:8770/ws".into(),
                    allow_cleartext: true,
                },
            ],
            ..Settings::default()
        };
        let none = |env: &[(String, String)]| {
            env.iter()
                .all(|(k, _)| !k.starts_with("FREEFALL_DEXTER") && k != "FREEFALL_POINTER")
        };

        s.pointer = PointerMode::Auto; // Auto chose none
        assert!(none(&env_of(&s, &secrets)));
        s.pointer = PointerMode::Off;
        s.auto_pointer = s.dexter_servers.get(1).cloned().map(AutoPick::Dexter);
        assert!(none(&env_of(&s, &secrets)));
        s.pointer = PointerMode::Fixed(7); // not in the list
        assert!(none(&env_of(&s, &secrets)));

        s.pointer = PointerMode::Fixed(1);
        let env = env_of(&s, &secrets);
        assert_eq!(get(&env, "FREEFALL_POINTER"), Some("dexter"));
        assert_eq!(get(&env, "FREEFALL_DEXTER_URL"), Some("ws://192.168.1.5:8770/ws"));
        assert_eq!(get(&env, "FREEFALL_DEXTER_KEY"), Some("dexter-secret-1"));
        assert_eq!(get(&env, "FREEFALL_DEXTER_ALLOW_CLEARTEXT"), Some("1"));
        assert_eq!(get(&env, "FREEFALL_APP_KEYS"), Some("FREEFALL_DEXTER_KEY"));

        s.pointer = PointerMode::Auto; // Auto chose the loopback one
        s.auto_pointer = s.dexter_servers.first().cloned().map(AutoPick::Dexter);
        let env = env_of(&s, &secrets);
        assert_eq!(get(&env, "FREEFALL_DEXTER_URL"), Some("ws://127.0.0.1:8770/ws"));
        assert_eq!(get(&env, "FREEFALL_DEXTER_ALLOW_CLEARTEXT"), None);
        assert_eq!(get(&env, "FREEFALL_DEXTER_KEY"), None);
    }

    #[test]
    fn the_local_dexter_is_in_use_only_while_auto_points_at_it() {
        assert_eq!(loopback_dexter_url(LOOPBACK_DEXTER_PORT), LOOPBACK_DEXTER_URL);
        let here = DexterServer {
            name: THIS_PC.into(),
            url: LOOPBACK_DEXTER_URL.into(),
            allow_cleartext: false,
        };
        let mut s = Settings {
            auto_pointer: Some(AutoPick::Dexter(here.clone())),
            ..Settings::default()
        };
        assert!(uses_local_dexter(&s));
        // The mode leaves Auto: the server the app started has no use.
        s.pointer = PointerMode::Off;
        assert!(!uses_local_dexter(&s));
        s.pointer = PointerMode::Auto;
        // Auto points elsewhere now.
        s.auto_pointer = Some(AutoPick::Local("vlm:ollama:qwen3-vl:2b-instruct".into()));
        assert!(!uses_local_dexter(&s));
        s.auto_pointer = Some(AutoPick::Dexter(DexterServer {
            url: "wss://box/ws".into(),
            ..here
        }));
        assert!(!uses_local_dexter(&s));
        s.auto_pointer = None;
        assert!(!uses_local_dexter(&s));
    }

    #[test]
    fn the_local_pointer_reaches_the_brain_only_when_auto_picked_it() {
        let secrets = Secrets::in_memory();
        let spec = "vlm:ollama:qwen3-vl:2b-instruct";
        let mut s = Settings {
            local_pointer: spec.into(),
            ..Settings::default()
        };
        assert_eq!(
            get(&env_of(&s, &secrets), "FREEFALL_POINTER"),
            None,
            "set up is not picked"
        );
        s.auto_pointer = Some(AutoPick::Local(spec.into()));
        let env = env_of(&s, &secrets);
        assert_eq!(get(&env, "FREEFALL_POINTER"), Some(spec));
        assert_eq!(get(&env, "FREEFALL_OLLAMA_BASE_URL"), None, "the usual address");
        // The Local server's address goes with it when it is the same kind.
        s.local.address = "http://192.168.1.20:11434".into();
        s.local.allow_cleartext = true;
        let env = env_of(&s, &secrets);
        assert_eq!(get(&env, "FREEFALL_OLLAMA_BASE_URL"), Some("http://192.168.1.20:11434"));
        assert_eq!(get(&env, "FREEFALL_ALLOW_CLEARTEXT_BASE_URL"), Some("1"));
        s.local.vendor = "lmstudio".into();
        assert_eq!(get(&env_of(&s, &secrets), "FREEFALL_OLLAMA_BASE_URL"), None);
        // Off means off, whatever Auto picked before.
        s.pointer = PointerMode::Off;
        assert_eq!(get(&env_of(&s, &secrets), "FREEFALL_POINTER"), None);
        assert_eq!(local_pointer_vendor("vlm:ollama"), None);
        assert_eq!(local_pointer_vendor("dexter"), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn start_at_login_writes_and_removes_the_entry() {
        let home = temp("autostart");
        let file = home.join(".config/autostart/freefall-tray.desktop");
        let exe = Path::new("/opt/freefall/freefall-tray");
        write_autostart(&home, true, exe).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("Exec=\"/opt/freefall/freefall-tray\"") && text.contains("[Desktop Entry]"));
        write_autostart(&home, true, exe).unwrap();
        write_autostart(&home, false, exe).unwrap();
        assert!(!file.exists());
        write_autostart(&home, false, exe).unwrap();
        let _ = std::fs::remove_dir_all(home);
    }
}
