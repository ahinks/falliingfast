//! What the Settings window shows and does, without Qt: the view it renders
//! (JSON, never a secret), each edit as a field and a value, the keys and the
//! MCP token (kept in the keyring, copied only when asked), the HTTP server
//! for other apps and the pointer timing check.
//!
//! The window is the QML in `SettingsWindow.qml`; `ui.rs` forwards its
//! requests here, saves the file and applies the result to the running app.

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::{Value, json};

use crate::mcp_server::{self, McpClient, McpError, McpServer};
use crate::pointer_auto::{self, Choice, Timings};
use crate::secrets::Secrets;
use crate::settings::{
    self, CLEARTEXT_COPY, LOCAL_VENDORS, Look, PROVIDERS, PointerMode, Settings, dexter_key_account,
};

/// Copy under the pointer model switch.
pub const POINTER_NOTE: &str = "Works in Private mode. Frames of the chosen app go to this server.";
const OPENAI_ACCOUNT: &str = "OPENAI_API_KEY";

/// What an edit asks the app to do besides saving the file.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Effects {
    /// Time the Dexter servers again (the list or the mode changed).
    pub time_servers: bool,
    /// Turn the HTTP server for other apps on or off.
    pub mcp: Option<bool>,
    /// Add or remove the start at login entry.
    pub login: Option<bool>,
    /// The edit is not made yet: its key moves in the keyring first, on a
    /// thread, and when that worked `apply_after_keys` makes the edit.
    pub key_op: Option<KeyOp>,
}

/// A change in the keyring that goes with an edit (renaming or removing a
/// Dexter server moves or deletes its key).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyOp {
    Move { from: String, to: String },
    Delete { account: String },
}

impl KeyOp {
    /// Runs on a thread (the keyring may wait for the person). A failure
    /// leaves nothing behind: a key copied to its new name is deleted again
    /// when the old one cannot be.
    pub fn run(&self, secrets: &Secrets) -> Result<(), String> {
        match self {
            KeyOp::Delete { account } => secrets.delete(account),
            KeyOp::Move { from, to } => {
                let Some(key) = secrets.get(from)? else {
                    return Ok(());
                };
                secrets.set(to, &key)?;
                if let Err(e) = secrets.delete(from) {
                    let _ = secrets.delete(to);
                    return Err(e);
                }
                Ok(())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum McpState {
    Off,
    Starting,
    On,
}

/// What the window knows between edits.
pub struct SettingsController {
    secrets: Secrets,
    /// The command line that `mcp` follows.
    freefall: Vec<String>,
    mcp_port: u16,
    mcp: Option<McpServer>,
    mcp_state: McpState,
    mcp_error: String,
    /// Which keyring accounts hold something (read when the window opens
    /// and kept up to date by the edits, so showing a view never reads the keyring).
    saved: HashMap<String, bool>,
    keyring_error: String,
    /// The last edit that was refused, in plain words.
    message: String,
    /// The assistants could not start for want of a key.
    key_wanted: bool,
    /// The keyring has been read (a key's absence is known).
    keys_known: bool,
    testing: bool,
    timings: Timings,
    choice: Option<Choice>,
}

impl SettingsController {
    pub fn new(secrets: Secrets) -> Self {
        Self {
            secrets,
            freefall: mcp_server::installed_freefall(),
            mcp_port: mcp_server::PORT,
            mcp: None,
            mcp_state: McpState::Off,
            mcp_error: String::new(),
            saved: HashMap::new(),
            keyring_error: String::new(),
            message: String::new(),
            key_wanted: false,
            keys_known: false,
            testing: false,
            timings: Timings::default(),
            choice: None,
        }
    }

    /// Another `freefall` command and port (tests).
    pub fn with_mcp(mut self, freefall: PathBuf, port: u16) -> Self {
        self.freefall = vec![freefall.display().to_string()];
        self.mcp_port = port;
        self
    }

    pub fn secrets(&self) -> &Secrets {
        &self.secrets
    }

    // ------------------------------------------------------------ the view

    /// What the window renders. Holds no key and no token, only whether one is saved.
    pub fn view(&self, s: &Settings, drive_platform: bool) -> Value {
        let p = settings::provider(&s.provider);
        let saved = |account: &str| self.saved.get(account).copied().unwrap_or(false);
        let (mode, fixed) = match s.pointer {
            PointerMode::Auto => ("auto", -1),
            PointerMode::Off => ("off", -1),
            PointerMode::Fixed(i) => ("fixed", i as i64),
        };
        let servers: Vec<Value> = s
            .dexter_servers
            .iter()
            .map(|d| {
                json!({
                    "name": d.name,
                    "url": d.url,
                    "allow_cleartext": d.allow_cleartext,
                    "key_saved": saved(&dexter_key_account(&d.name)),
                    "warning": settings::address_warning(&d.url).unwrap_or(""),
                    "cleartext": settings::address_warning(&d.url) == Some(CLEARTEXT_COPY),
                })
            })
            .collect();
        let local_warning = settings::address_warning(&s.local.address);
        json!({
            "providers": PROVIDERS.iter().map(|p| json!({
                "name": p.name,
                "needs_key": p.key_account.is_some(),
            })).collect::<Vec<_>>(),
            "provider": p.name,
            "model": s.model,
            "default_model": p.default_model,
            "key_hint": p.key_hint,
            "needs_key": p.key_account.is_some(),
            "key_saved": p.key_account.is_some_and(saved),
            "openai_key_saved": saved(OPENAI_ACCOUNT),
            // The OpenAI key also serves speech and the safety checks.
            "openai_key_extra": p.key_account != Some(OPENAI_ACCOUNT),
            "local": {
                "vendors": LOCAL_VENDORS,
                "vendor": s.local.vendor,
                "address": s.local.address,
                "allow_cleartext": s.local.allow_cleartext,
                "warning": local_warning.unwrap_or(""),
                "cleartext": local_warning == Some(CLEARTEXT_COPY),
            },
            "pointer": {
                "mode": mode,
                "fixed": fixed,
                "servers": servers,
                "status": self.pointer_status(s),
                "testing": self.testing,
                "results": self.results(),
                "local": s.local_pointer,
                "note": POINTER_NOTE,
            },
            "mcp": {
                "on": s.mcp_http,
                "starting": self.mcp_state == McpState::Starting,
                "running": self.mcp_state == McpState::On,
                "url": format!("http://127.0.0.1:{}/mcp", self.mcp_port),
                "error": self.mcp_error,
                "token_saved": saved(mcp_server::TOKEN_ACCOUNT),
            },
            "speak_replies": s.speak_replies,
            "confirmations": s.confirmations,
            "hard_blocks": s.hard_blocks,
            "offline_check": s.offline_check,
            "ptt_key": s.ptt_key,
            "look": serde_json::to_value(s.look).unwrap_or(Value::Null),
            "confirm_countdown_s": s.confirm_countdown(),
            "start_at_login": s.start_at_login,
            "drive_consent": s.drive_consent,
            "drive_platform": drive_platform,
            "banner": self.banner(s),
            "message": self.message,
            "keyring_error": self.keyring_error,
        })
    }

    /// Each timing of the last run: the Dexter servers, then the local pointer.
    fn results(&self) -> Vec<Value> {
        let local = self
            .timings
            .local
            .iter()
            .map(|(spec, r)| (format!("local pointer {}", pointer_auto::local_model(spec)), r));
        self.timings
            .dexter
            .iter()
            .map(|(c, r)| (c.name.clone(), r))
            .chain(local)
            .map(|(name, r)| {
                json!({
                    "name": name,
                    "text": match r {
                        Ok(ms) => pointer_auto::duration_text(*ms),
                        Err(why) => why.clone(),
                    },
                    "ok": r.is_ok(),
                })
            })
            .collect()
    }

    fn pointer_status(&self, s: &Settings) -> String {
        match s.pointer {
            PointerMode::Off => "Off. Normal clicking is used.".into(),
            PointerMode::Fixed(i) => match s.dexter_servers.get(i) {
                Some(d) => format!("Using {}.", d.name),
                None => "Off: that server is gone. Normal clicking is used.".into(),
            },
            PointerMode::Auto if self.testing => "Testing the servers.".into(),
            PointerMode::Auto => self
                .choice
                .as_ref()
                .map_or_else(|| "Not tested yet.".into(), pointer_auto::status_line),
        }
    }

    // ------------------------------------------------------------ edits

    /// One edit from the window: `field` and `value` as the QML sends them.
    /// On `Err` nothing changed and the words are shown in the window.
    ///
    /// An edit that moves a key in the keyring comes back with `key_op` and
    /// changes nothing yet; run the op, then `apply_after_keys`.
    pub fn apply(&mut self, s: &mut Settings, field: &str, value: &str) -> Result<Effects, String> {
        let result = match key_op_for(s, field, value) {
            Ok(Some(op)) => Ok(Effects {
                key_op: Some(op),
                ..Effects::default()
            }),
            Ok(None) => self.edit(s, field, value),
            Err(e) => Err(e),
        };
        self.message = result.as_ref().err().cloned().unwrap_or_default();
        result
    }

    /// The edit of `apply`, after its key op worked.
    pub fn apply_after_keys(&mut self, s: &mut Settings, field: &str, value: &str) -> Result<Effects, String> {
        let result = self.edit(s, field, value);
        self.message = result.as_ref().err().cloned().unwrap_or_default();
        result
    }

    fn edit(&mut self, s: &mut Settings, field: &str, value: &str) -> Result<Effects, String> {
        let on = || value == "true";
        let mut effects = Effects::default();
        match field {
            "provider" => {
                let p = PROVIDERS
                    .iter()
                    .find(|p| p.name == value)
                    .ok_or("That provider is not on the list.")?;
                if p.name != s.provider {
                    s.provider = p.name.into();
                    // A model name belongs to its provider.
                    s.model.clear();
                    if p.name == "Local" && s.local.vendor.is_empty() {
                        s.local.vendor = "ollama".into();
                    }
                }
            }
            "model" => s.model = value.trim().to_owned(),
            "local.vendor" => {
                if !LOCAL_VENDORS.contains(&value) {
                    return Err("That server kind is not on the list.".into());
                }
                s.local.vendor = value.into();
            }
            "local.address" => {
                s.local.address = value.trim().to_owned();
                if settings::address_warning(&s.local.address) != Some(CLEARTEXT_COPY) {
                    s.local.allow_cleartext = false;
                }
            }
            "local.allow_cleartext" => s.local.allow_cleartext = on(),
            "pointer" => {
                s.pointer = match value {
                    "auto" => PointerMode::Auto,
                    "off" => PointerMode::Off,
                    _ => {
                        let i: usize = value
                            .strip_prefix("server:")
                            .and_then(|n| n.parse().ok())
                            .ok_or("Choose Auto, Off or one of your servers.")?;
                        if i >= s.dexter_servers.len() {
                            return Err("That server is gone.".into());
                        }
                        PointerMode::Fixed(i)
                    }
                };
                effects.time_servers = s.pointer == PointerMode::Auto;
            }
            "local_pointer" => {
                let spec = value.trim();
                if !spec.is_empty() && settings::local_pointer_vendor(spec).is_none() {
                    return Err("A local pointer is named vlm:<kind>:<model>.".into());
                }
                s.local_pointer = spec.to_owned();
                effects.time_servers = s.pointer == PointerMode::Auto;
            }
            "server.add" => {
                let (name, url) = value.split_once('\t').ok_or("Give the server a name and an address.")?;
                check_server_url(url)?;
                s.add_dexter_server(name, url)?;
                effects.time_servers = true;
            }
            "server.remove" => {
                let name = s.remove_dexter_server(index(value)?)?;
                self.saved.remove(&dexter_key_account(&name));
                effects.time_servers = true;
            }
            "speak_replies" => s.speak_replies = on(),
            "confirmations" => s.confirmations = on(),
            "hard_blocks" => s.hard_blocks = on(),
            "offline_check" => s.offline_check = on(),
            "start_at_login" => {
                s.start_at_login = on();
                effects.login = Some(on());
            }
            "look" => {
                s.look = match value {
                    "FollowSystem" => Look::FollowSystem,
                    "LiquidGlass" => Look::LiquidGlass,
                    "SmokedGlass" => Look::SmokedGlass,
                    _ => return Err("That look is not on the list.".into()),
                }
            }
            "confirm_countdown_s" => {
                let seconds: f64 = value.trim().parse().map_err(|_| "Enter a number of seconds.")?;
                if !seconds.is_finite() {
                    return Err("Enter a number of seconds.".into());
                }
                s.confirm_countdown_s = seconds.clamp(1.0, settings::CONFIRM_COUNTDOWN_MAX_S);
            }
            "drive_consent" => {
                // Taking it back is the only edit here; Allow Drive is the sheet's.
                if on() {
                    return Err("Allow Drive from the popover, where it explains what Drive does.".into());
                }
                s.drive_consent = false;
            }
            "mcp_http" => {
                s.mcp_http = on();
                effects.mcp = Some(on());
            }
            _ => return self.edit_server(s, field, value),
        }
        Ok(effects)
    }

    /// `server.N.name`, `server.N.url`, `server.N.allow_cleartext`.
    fn edit_server(&mut self, s: &mut Settings, field: &str, value: &str) -> Result<Effects, String> {
        let rest = field.strip_prefix("server.").ok_or("That setting does not exist.")?;
        let (n, what) = rest.split_once('.').ok_or("That setting does not exist.")?;
        let i = index(n)?;
        if i >= s.dexter_servers.len() {
            return Err("That server is gone.".into());
        }
        let mut effects = Effects::default();
        match what {
            "name" => {
                let (old, new) = s.rename_dexter_server(i, value)?;
                // The server's key moved with it: the flag follows.
                let had = self.saved.remove(&dexter_key_account(&old)).unwrap_or(false);
                self.saved.insert(dexter_key_account(&new), had);
            }
            "url" => {
                check_server_url(value)?;
                s.dexter_servers[i].url = value.trim().to_owned();
                if settings::address_warning(value) != Some(CLEARTEXT_COPY) {
                    s.dexter_servers[i].allow_cleartext = false;
                }
                effects.time_servers = true;
            }
            "allow_cleartext" => {
                s.dexter_servers[i].allow_cleartext = value == "true";
                effects.time_servers = true;
            }
            _ => return Err("That setting does not exist.".into()),
        }
        Ok(effects)
    }

    // ------------------------------------------------------------ keys

    /// The keyring accounts the window shows the state of.
    pub fn key_accounts(s: &Settings) -> Vec<String> {
        let mut accounts: Vec<String> = PROVIDERS
            .iter()
            .filter_map(|p| p.key_account.map(str::to_owned))
            .collect();
        accounts.push(mcp_server::TOKEN_ACCOUNT.into());
        accounts.extend(s.dexter_servers.iter().map(|d| dexter_key_account(&d.name)));
        accounts
    }

    /// What reading the keyring found (it runs off the GUI thread).
    pub fn keys_read(&mut self, flags: Vec<(String, bool)>, error: Option<String>) {
        self.keys_known = error.is_none();
        self.saved = flags.into_iter().collect();
        self.keyring_error = error.unwrap_or_default();
    }

    fn account(s: &Settings, kind: &str) -> Result<String, String> {
        match kind {
            "provider" => settings::provider(&s.provider)
                .key_account
                .map(str::to_owned)
                .ok_or_else(|| "This provider needs no key.".into()),
            "openai" => Ok(OPENAI_ACCOUNT.into()),
            _ => {
                let i = kind
                    .strip_prefix("dexter:")
                    .and_then(|n| n.parse::<usize>().ok())
                    .ok_or("That key does not exist.")?;
                let server = s.dexter_servers.get(i).ok_or("That server is gone.")?;
                Ok(dexter_key_account(&server.name))
            }
        }
    }

    /// A key to save (`value` set) or remove (`None`) in the keyring, as a job
    /// for a thread: the keyring may be locked and ask the person, and the
    /// GUI thread must not wait for that. Kinds: `provider`, `openai`, `dexter:N`.
    /// The key goes to the keyring and nowhere else.
    pub fn key_job(&mut self, s: &Settings, kind: &str, value: Option<&str>) -> Result<KeyJob, String> {
        let job = Self::account(s, kind).and_then(|account| {
            let value = match value {
                Some(v) if v.trim().is_empty() || v.chars().any(char::is_control) => {
                    return Err("Paste the key on one line.".to_owned());
                }
                Some(v) => Some(v.trim().to_owned()),
                None => None,
            };
            Ok(KeyJob {
                secrets: self.secrets.clone(),
                account,
                value,
            })
        });
        self.message = job.as_ref().err().cloned().unwrap_or_default();
        job
    }

    /// A key job finished.
    pub fn key_done(&mut self, result: Result<(String, bool), String>) {
        self.message = match result {
            Ok((account, saved)) => {
                self.saved.insert(account, saved);
                String::new()
            }
            Err(why) => why,
        };
    }

    /// The app could not start without a key: the window says so for the
    /// provider that is chosen, until that one has its key.
    pub fn expect_a_key(&mut self) {
        self.key_wanted = true;
    }

    /// The assistants started: no key is wanted any more.
    pub fn started(&mut self) {
        self.key_wanted = false;
    }

    /// "Add your X key in Settings to start Freefall." for the chosen
    /// provider while the app waits for a key and it has none (never for a
    /// provider that needs no key).
    fn banner(&self, s: &Settings) -> String {
        let p = settings::provider(&s.provider);
        match p.key_account {
            Some(account)
                if self.key_wanted && self.keys_known && !self.saved.get(account).copied().unwrap_or(false) =>
            {
                format!("Add your {} key in Settings to start Falling Fast.", p.name)
            }
            _ => String::new(),
        }
    }

    /// Words to show at the top of the window (why it opened, or what failed).
    pub fn say(&mut self, text: &str) {
        self.message = text.to_owned();
    }

    // ------------------------------------------------------------ copy

    /// The text a Copy button puts on the clipboard (`claude-code`, `codex`,
    /// `cursor`, `mcp-url`, `mcp-header`). The token is read from the keyring
    /// here, for this one copy, and goes to the clipboard and nowhere else.
    pub fn copy_text(&self, kind: &str) -> Result<String, String> {
        match kind {
            "claude-code" => Ok(mcp_server::snippet(McpClient::ClaudeCode, &self.freefall)),
            "codex" => Ok(mcp_server::snippet(McpClient::Codex, &self.freefall)),
            "cursor" => Ok(mcp_server::snippet(McpClient::Cursor, &self.freefall)),
            "mcp-url" => Ok(format!("http://127.0.0.1:{}/mcp", self.mcp_port)),
            "mcp-header" => match self.secrets.get(mcp_server::TOKEN_ACCOUNT)? {
                Some(token) if !token.is_empty() => Ok(format!("Authorization: Bearer {token}")),
                _ => Err("Turn the HTTP server on first.".into()),
            },
            _ => Err("There is nothing to copy there.".into()),
        }
    }

    // ------------------------------------------------------------ HTTP server for other apps

    /// The server for the thread that starts it (it blocks).
    pub fn mcp_job(&mut self, fresh_token: bool) -> McpJob {
        self.mcp = None; // stops a running one
        self.mcp_state = McpState::Starting;
        self.mcp_error.clear();
        McpJob {
            secrets: self.secrets.clone(),
            freefall: self.freefall.clone(),
            port: self.mcp_port,
            fresh_token,
        }
    }

    /// The start finished. On failure the switch goes back off, with the reason.
    pub fn mcp_started(&mut self, s: &mut Settings, result: Result<McpServer, McpError>) {
        match result {
            Ok(server) => {
                self.mcp = Some(server);
                self.mcp_state = McpState::On;
                self.saved.insert(mcp_server::TOKEN_ACCOUNT.into(), true);
            }
            Err(e) => {
                self.mcp = None;
                self.mcp_state = McpState::Off;
                self.mcp_error = e.to_string();
                s.mcp_http = false;
            }
        }
    }

    pub fn mcp_stop(&mut self) {
        self.mcp = None;
        self.mcp_state = McpState::Off;
        self.mcp_error.clear();
    }

    /// Whether the child is up (it may have quit on its own).
    pub fn mcp_running(&mut self) -> bool {
        let up = self.mcp.as_mut().is_some_and(McpServer::running);
        if !up && self.mcp.take().is_some() {
            self.mcp_state = McpState::Off;
        }
        up
    }

    pub fn mcp_starting(&self) -> bool {
        self.mcp_state == McpState::Starting
    }

    // ------------------------------------------------------------ pointer timing

    /// A timing run is under way.
    pub fn testing(&self) -> bool {
        self.testing
    }

    /// Starts a timing run; false when one is under way.
    pub fn timing_begin(&mut self) -> bool {
        !std::mem::replace(&mut self.testing, true)
    }

    /// A timing run finished: what Auto picks.
    pub fn timing_done(&mut self, timings: Timings) -> Choice {
        self.testing = false;
        let choice = pointer_auto::choose(&timings, pointer_auto::LIMIT_MS);
        self.timings = timings;
        self.choice = Some(choice.clone());
        choice
    }
}

/// What the thread that starts the HTTP server needs.
pub struct McpJob {
    secrets: Secrets,
    freefall: Vec<String>,
    port: u16,
    fresh_token: bool,
}

impl McpJob {
    /// Reads or makes the token (in the keyring only) and starts the server.
    pub fn run(self) -> Result<McpServer, McpError> {
        let account = mcp_server::TOKEN_ACCOUNT;
        let saved = if self.fresh_token {
            None
        } else {
            self.secrets
                .get(account)
                .map_err(McpError::Failed)?
                .filter(|t| t.len() == 64)
        };
        let token = match saved {
            Some(token) => token,
            None => {
                let token = mcp_server::try_new_token()?;
                self.secrets.set(account, &token).map_err(McpError::Failed)?;
                token
            }
        };
        McpServer::start_on(&self.freefall, &token, self.port)
    }
}

/// A key saved or removed, for a thread.
pub struct KeyJob {
    secrets: Secrets,
    account: String,
    value: Option<String>,
}

impl KeyJob {
    /// The account and whether it holds a key now.
    pub fn run(self) -> Result<(String, bool), String> {
        match &self.value {
            Some(key) => self.secrets.set(&self.account, key)?,
            None => self.secrets.delete(&self.account)?,
        }
        Ok((self.account, self.value.is_some()))
    }
}

/// Which accounts hold something, and the keyring's message if it could not
/// be read (a locked or missing secret store). For a thread.
pub fn read_keys(secrets: &Secrets, accounts: &[String]) -> (Vec<(String, bool)>, Option<String>) {
    let mut error = None;
    let flags = accounts
        .iter()
        .map(|account| {
            let saved = match secrets.get(account) {
                Ok(value) => value.is_some_and(|v| !v.is_empty()),
                Err(e) => {
                    error.get_or_insert(e);
                    false
                }
            };
            (account.clone(), saved)
        })
        .collect();
    (flags, error)
}

/// How long a copied secret may stay on the clipboard (0: as long as it is
/// there; only the token's header is a secret).
pub fn clipboard_clear_ms(kind: &str) -> i32 {
    if kind == "mcp-header" { 60_000 } else { 0 }
}

/// The keyring change an edit needs, if any, found by trying the edit on a
/// copy (so a refused name is refused before anything moves).
fn key_op_for(s: &Settings, field: &str, value: &str) -> Result<Option<KeyOp>, String> {
    let mut trial = s.clone();
    if field == "server.remove" {
        let name = trial.remove_dexter_server(index(value)?)?;
        return Ok(Some(KeyOp::Delete {
            account: dexter_key_account(&name),
        }));
    }
    if let Some(n) = field.strip_prefix("server.").and_then(|r| r.strip_suffix(".name")) {
        let (old, new) = trial.rename_dexter_server(index(n)?, value)?;
        if old != new {
            return Ok(Some(KeyOp::Move {
                from: dexter_key_account(&old),
                to: dexter_key_account(&new),
            }));
        }
    }
    Ok(None)
}

/// Whether a change touches what the brain the app starts is given (its
/// model, its local server, its pointer or its safety switches; keys are
/// checked on their own).
pub fn brain_differs(a: &Settings, b: &Settings) -> bool {
    a.provider != b.provider
        || a.model != b.model
        || a.local != b.local
        || a.pointer != b.pointer
        || a.dexter_servers != b.dexter_servers
        || a.local_pointer != b.local_pointer
        || a.auto_pointer != b.auto_pointer
        || a.confirmations != b.confirmations
        || a.hard_blocks != b.hard_blocks
        || a.offline_check != b.offline_check
}

/// Brain changes wait for the assistants: restarting under a running task
/// would cut it off. The newest settings offered are the ones restarted with.
#[derive(Default)]
pub struct RestartGate {
    pending: Option<Settings>,
}

impl RestartGate {
    /// Settings that need the brain restarted (or checked): `Some` when it can be now.
    pub fn offer(&mut self, s: Settings, busy: bool) -> Option<Settings> {
        self.pending = Some(s);
        self.idle(busy)
    }

    /// Call whenever the assistants may have gone idle.
    pub fn idle(&mut self, busy: bool) -> Option<Settings> {
        if busy { None } else { self.pending.take() }
    }

    pub fn waiting(&self) -> bool {
        self.pending.is_some()
    }
}

fn index(text: &str) -> Result<usize, String> {
    text.parse().map_err(|_| "That server is gone.".to_owned())
}

/// A Dexter server's address as the brain accepts it: `ws://` or `wss://`, no
/// user name or password.
fn check_server_url(url: &str) -> Result<(), String> {
    let url = url.trim();
    if settings::address_refused(url) {
        return Err(settings::CREDENTIALS_COPY.into());
    }
    if !(url.starts_with("ws://") || url.starts_with("wss://")) || url.len() < 8 {
        return Err("A Dexter address looks like ws://host:8770/ws or wss://host/ws.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn controller() -> (SettingsController, Settings) {
        (SettingsController::new(Secrets::in_memory()), Settings::default())
    }

    /// A key saved the way the app does it: the job runs on a thread, then reports.
    fn save_key(c: &mut SettingsController, s: &Settings, kind: &str, value: &str) -> Result<(), String> {
        let result = c.key_job(s, kind, Some(value))?.run();
        c.key_done(result.clone());
        result.map(|_| ())
    }

    #[test]
    fn the_view_never_holds_a_key_or_the_token() {
        let (mut c, mut s) = controller();
        save_key(&mut c, &s, "provider", "sk-or-v1-0123456789abcdef").unwrap();
        save_key(&mut c, &s, "openai", "sk-openai-0123456789").unwrap();
        s.add_dexter_server("home", "wss://home.example/ws").unwrap();
        save_key(&mut c, &s, "dexter:0", "dexter-secret-0123").unwrap();
        c.secrets()
            .set(mcp_server::TOKEN_ACCOUNT, &mcp_server::new_token())
            .unwrap();
        let token = c.secrets().get(mcp_server::TOKEN_ACCOUNT).unwrap().unwrap();
        let text = c.view(&s, true).to_string();
        for secret in [
            "sk-or-v1-0123456789abcdef",
            "sk-openai-0123456789",
            "dexter-secret-0123",
            token.as_str(),
        ] {
            assert!(!text.contains(secret), "{secret}");
        }
        assert_eq!(c.view(&s, true)["key_saved"], true);
        assert_eq!(c.view(&s, true)["pointer"]["servers"][0]["key_saved"], true);
        // Copying is the one way the token leaves, and only when asked.
        assert_eq!(
            c.copy_text("mcp-header").unwrap(),
            format!("Authorization: Bearer {token}")
        );
    }

    #[test]
    fn a_local_provider_needs_no_key_and_a_remote_http_address_warns() {
        let (mut c, mut s) = controller();
        c.apply(&mut s, "provider", "Local").unwrap();
        assert_eq!(c.view(&s, true)["needs_key"], false);
        assert!(save_key(&mut c, &s, "provider", "x-0123456789").is_err());
        c.apply(&mut s, "local.address", "http://192.168.1.20:11434").unwrap();
        let v = c.view(&s, true);
        assert_eq!(v["local"]["warning"], CLEARTEXT_COPY);
        assert_eq!(v["local"]["cleartext"], true);
        // The switch is the owner's and is cleared again when the address stops needing it.
        c.apply(&mut s, "local.allow_cleartext", "true").unwrap();
        c.apply(&mut s, "local.address", "https://box.example").unwrap();
        assert!(!s.local.allow_cleartext);
        c.apply(&mut s, "local.address", "http://user:pw@box").unwrap();
        assert_eq!(c.view(&s, true)["local"]["warning"], settings::CREDENTIALS_COPY);
    }

    #[test]
    fn edits_change_settings_and_say_what_else_to_do() {
        let (mut c, mut s) = controller();
        assert_eq!(c.apply(&mut s, "look", "SmokedGlass"), Ok(Effects::default()));
        assert_eq!(s.look, Look::SmokedGlass);
        assert_eq!(c.apply(&mut s, "start_at_login", "true").unwrap().login, Some(true));
        assert_eq!(c.apply(&mut s, "mcp_http", "true").unwrap().mcp, Some(true));
        c.apply(&mut s, "provider", "OpenAI").unwrap();
        c.apply(&mut s, "model", " gpt-6-luna ").unwrap();
        c.apply(&mut s, "provider", "Anthropic").unwrap();
        assert_eq!(s.model, "", "a model name stays with its provider");
        c.apply(&mut s, "confirm_countdown_s", "9999").unwrap();
        assert_eq!(s.confirm_countdown_s, settings::CONFIRM_COUNTDOWN_MAX_S);
        assert!(c.apply(&mut s, "confirm_countdown_s", "nan").is_err());
        assert!(c.apply(&mut s, "confirm_countdown_s", "soon").is_err());
        assert!(c.apply(&mut s, "nothing", "x").is_err());
        assert!(c.apply(&mut s, "look", "Neon").is_err());
        assert_eq!(c.view(&s, true)["message"], "That look is not on the list.");
    }

    #[test]
    fn drive_consent_can_be_taken_back_here_and_only_taken_back() {
        let (mut c, mut s) = controller();
        s.drive_consent = true;
        assert!(c.apply(&mut s, "drive_consent", "true").is_err());
        assert!(s.drive_consent);
        c.apply(&mut s, "drive_consent", "false").unwrap();
        assert!(!s.drive_consent);
        assert!(
            c.apply(&mut s, "drive_consent", "true").is_err(),
            "granting is the sheet's"
        );
        assert!(!s.drive_consent);
    }

    #[test]
    fn dexter_servers_are_unique_validated_and_move_their_keys() {
        let (mut c, mut s) = controller();
        let add = |c: &mut SettingsController, s: &mut Settings, name: &str, url: &str| {
            c.apply(s, "server.add", &format!("{name}\t{url}"))
        };
        assert!(
            add(&mut c, &mut s, "home", "wss://home.example/ws")
                .unwrap()
                .time_servers
        );
        assert!(
            add(&mut c, &mut s, "Home", "wss://other/ws").is_err(),
            "names are unique"
        );
        assert!(add(&mut c, &mut s, "x", "http://nope").is_err());
        assert!(add(&mut c, &mut s, "x", "wss://u:p@nope/ws").is_err());
        save_key(&mut c, &s, "dexter:0", "dexter-secret-0123").unwrap();
        // A rename waits for its key to move: nothing changes before that.
        let planned = c.apply(&mut s, "server.0.name", "ryzen").unwrap();
        assert_eq!(s.dexter_servers[0].name, "home");
        let op = planned.key_op.expect("the key moves first");
        assert!(c.apply(&mut s, "server.0.name", "HOME").unwrap().key_op.is_some());
        assert!(c.apply(&mut s, "server.0.name", "").is_err());
        op.run(c.secrets()).unwrap();
        c.apply_after_keys(&mut s, "server.0.name", "ryzen").unwrap();
        assert_eq!(s.dexter_servers[0].name, "ryzen");
        assert!(c.secrets().has(&dexter_key_account("ryzen")));
        assert!(!c.secrets().has(&dexter_key_account("home")), "the old entry is gone");
        assert_eq!(
            c.view(&s, true)["pointer"]["servers"][0]["key_saved"],
            true,
            "the flag follows"
        );
        c.apply(&mut s, "server.0.url", "ws://100.64.0.2:8770/ws").unwrap();
        let v = c.view(&s, true);
        assert_eq!(v["pointer"]["servers"][0]["warning"], CLEARTEXT_COPY);
        c.apply(&mut s, "server.0.allow_cleartext", "true").unwrap();
        c.apply(&mut s, "pointer", "server:0").unwrap();
        assert_eq!(s.pointer, PointerMode::Fixed(0));
        assert!(c.apply(&mut s, "pointer", "server:4").is_err());
        let planned = c.apply(&mut s, "server.remove", "0").unwrap();
        assert_eq!(s.dexter_servers.len(), 1, "removed once its key is");
        planned.key_op.unwrap().run(c.secrets()).unwrap();
        c.apply_after_keys(&mut s, "server.remove", "0").unwrap();
        assert!(s.dexter_servers.is_empty());
        assert_eq!(s.pointer, PointerMode::Auto);
        assert!(!c.secrets().has(&dexter_key_account("ryzen")));
    }

    /// A keyring whose delete fails once a key is there to delete under one name.
    #[test]
    fn a_failed_move_leaves_no_copy_behind() {
        let secrets = Secrets::in_memory();
        secrets.set("old", "dexter-secret-0123").unwrap();
        let op = KeyOp::Move {
            from: "old".into(),
            to: "new".into(),
        };
        op.run(&secrets).unwrap();
        assert_eq!(secrets.get("old").unwrap(), None);
        assert_eq!(secrets.get("new").unwrap().as_deref(), Some("dexter-secret-0123"));
        // Nothing saved under the old name: nothing to move, nothing created.
        let other = KeyOp::Move {
            from: "none".into(),
            to: "there".into(),
        };
        other.run(&secrets).unwrap();
        assert!(!secrets.has("there"));
        assert!(op.run(&Secrets::failing()).is_err());
        // The old entry cannot be deleted: the move fails and the copy is deleted again.
        let stuck = Secrets::stubborn("old");
        stuck.set("old", "dexter-secret-0123").unwrap();
        let move_stuck = KeyOp::Move {
            from: "old".into(),
            to: "new".into(),
        };
        assert!(move_stuck.run(&stuck).is_err());
        assert!(stuck.has("old") && !stuck.has("new"), "no orphan under the new name");
    }

    #[test]
    fn the_pointer_status_follows_the_timing_run() {
        let (mut c, s) = controller();
        assert_eq!(c.view(&s, true)["pointer"]["status"], "Not tested yet.");
        assert!(c.timing_begin());
        assert!(!c.timing_begin(), "one run at a time");
        assert_eq!(c.view(&s, true)["pointer"]["status"], "Testing the servers.");
        let home = pointer_auto::Candidate {
            name: "home-box".into(),
            url: "wss://h/ws".into(),
            allow_cleartext: false,
        };
        let pc = pointer_auto::Candidate {
            name: "this PC".into(),
            url: "ws://127.0.0.1:8770/ws".into(),
            allow_cleartext: false,
        };
        let choice = c.timing_done(Timings {
            dexter: vec![(pc.clone(), Ok(9800.0)), (home, Ok(180.0))],
            local: None,
        });
        assert!(matches!(choice, Choice::Server { .. }));
        let v = c.view(&s, true);
        assert_eq!(v["pointer"]["status"], "Using home-box, 180 ms per step");
        assert_eq!(v["pointer"]["results"][0]["text"], "9.8 s");
        assert_eq!(v["pointer"]["results"][1]["text"], "180 ms");
        assert!(c.timing_begin(), "free again");
        // The local pointer's time shows after the servers'.
        c.timing_done(Timings {
            dexter: vec![(pc, Ok(9800.0))],
            local: Some(("vlm:ollama:qwen3-vl:2b-instruct".into(), Ok(1100.0))),
        });
        let v = c.view(&s, true);
        assert_eq!(
            v["pointer"]["status"],
            "Using the local pointer qwen3-vl:2b-instruct, 1.1 s per click"
        );
        assert_eq!(v["pointer"]["results"][1]["name"], "local pointer qwen3-vl:2b-instruct");
        assert_eq!(v["pointer"]["results"][1]["text"], "1.1 s");
    }

    #[test]
    fn the_local_pointer_is_set_with_its_spec_and_times_auto_again() {
        let (mut c, mut s) = controller();
        let effects = c
            .apply(&mut s, "local_pointer", "vlm:ollama:qwen3-vl:2b-instruct")
            .unwrap();
        assert!(effects.time_servers);
        assert_eq!(c.view(&s, true)["pointer"]["local"], "vlm:ollama:qwen3-vl:2b-instruct");
        assert!(c.apply(&mut s, "local_pointer", "qwen3-vl").is_err());
        assert_eq!(
            s.local_pointer, "vlm:ollama:qwen3-vl:2b-instruct",
            "a refused edit changes nothing"
        );
        c.apply(&mut s, "local_pointer", "").unwrap();
        assert!(s.local_pointer.is_empty());
    }

    #[test]
    fn prompts_and_the_offline_check_switch_and_show() {
        let (mut c, mut s) = controller();
        let v = c.view(&s, true);
        assert_eq!(
            (&v["confirmations"], &v["offline_check"]),
            (&json!(true), &json!(false))
        );
        c.apply(&mut s, "confirmations", "false").unwrap();
        assert_eq!(
            c.view(&s, true)["hard_blocks"],
            json!(true),
            "one switch leaves the other alone"
        );
        c.apply(&mut s, "hard_blocks", "false").unwrap();
        assert_eq!(c.view(&s, true)["hard_blocks"], json!(false));
        c.apply(&mut s, "offline_check", "true").unwrap();
        let v = c.view(&s, true);
        assert_eq!(
            (&v["confirmations"], &v["offline_check"]),
            (&json!(false), &json!(true))
        );
    }

    #[test]
    fn only_the_brains_own_settings_ask_for_a_restart() {
        let base = Settings::default();
        let with = |f: &dyn Fn(&mut Settings)| {
            let mut s = base.clone();
            f(&mut s);
            brain_differs(&base, &s)
        };
        assert!(!with(&|s| s.look = Look::SmokedGlass));
        assert!(!with(&|s| s.drive_consent = true));
        assert!(!with(&|s| s.speak_replies = false));
        assert!(with(&|s| s.confirmations = false));
        assert!(with(&|s| s.hard_blocks = false));
        assert!(with(&|s| s.offline_check = true));
        assert!(with(&|s| s.provider = "OpenAI".into()));
        assert!(with(&|s| s.model = "gpt-6-luna".into()));
        assert!(with(&|s| s.pointer = PointerMode::Off));
        assert!(with(&|s| s.local.address = "http://127.0.0.1:1234".into()));
        assert!(with(
            &|s| s.auto_pointer = Some(settings::AutoPick::Dexter(Default::default()))
        ));
        assert!(with(&|s| s.local_pointer = "vlm:ollama:qwen3-vl:2b-instruct".into()));
    }

    #[test]
    fn pointer_restart_waits_for_idle_assistants() {
        let mut gate = RestartGate::default();
        let with = |look| Settings {
            look,
            ..Settings::default()
        };
        assert!(gate.offer(with(Look::LiquidGlass), true).is_none(), "a task is running");
        assert!(gate.idle(true).is_none());
        assert!(gate.waiting());
        // The newest settings are the ones restarted with.
        assert!(gate.offer(with(Look::SmokedGlass), true).is_none());
        let now = gate.idle(false).expect("idle now");
        assert_eq!(now.look, Look::SmokedGlass);
        assert!(!gate.waiting() && gate.idle(false).is_none(), "once");
        assert!(
            gate.offer(with(Look::FollowSystem), false).is_some(),
            "at once when idle"
        );
    }

    fn fake_freefall(name: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("freefall-edit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("freefall");
        std::fs::write(&script, "#!/bin/sh\nexec sleep 30\n").unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        (dir, script)
    }

    #[test]
    #[cfg(unix)]
    fn a_busy_port_turns_the_switch_off_with_the_copy() {
        let (dir, script) = fake_freefall("busy");
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        let mut c = SettingsController::new(Secrets::in_memory()).with_mcp(script, port);
        let mut s = Settings::default();
        c.apply(&mut s, "mcp_http", "true").unwrap();
        assert!(s.mcp_http);
        let result = c.mcp_job(false).run();
        c.mcp_started(&mut s, result);
        assert!(!s.mcp_http, "the switch is off again");
        assert_eq!(
            c.view(&s, true)["mcp"]["error"],
            format!("Port {port} is in use by another program.")
        );
        assert_eq!(c.view(&s, true)["mcp"]["running"], false);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_start_makes_a_token_in_the_keyring_and_a_new_one_replaces_it() {
        let secrets = Secrets::in_memory();
        let mut c = SettingsController::new(secrets.clone()).with_mcp("/nonexistent/freefall".into(), 1);
        assert!(c.copy_text("mcp-header").is_err(), "no token yet");
        let _ = c.mcp_job(false).run(); // fails to start, after making the token
        let first = secrets.get(mcp_server::TOKEN_ACCOUNT).unwrap().unwrap();
        assert_eq!(first.len(), 64);
        let _ = c.mcp_job(false).run();
        assert_eq!(secrets.get(mcp_server::TOKEN_ACCOUNT).unwrap().unwrap(), first, "kept");
        let _ = c.mcp_job(true).run();
        assert_ne!(
            secrets.get(mcp_server::TOKEN_ACCOUNT).unwrap().unwrap(),
            first,
            "new token"
        );
    }

    #[test]
    fn copy_texts_name_the_installed_command() {
        let c = SettingsController::new(Secrets::in_memory()).with_mcp("/usr/bin/freefall".into(), 8766);
        assert_eq!(
            c.copy_text("claude-code").unwrap(),
            "claude mcp add freefall -- /usr/bin/freefall mcp"
        );
        assert!(
            c.copy_text("codex")
                .unwrap()
                .contains("command = \"/usr/bin/freefall\"")
        );
        assert!(
            c.copy_text("cursor")
                .unwrap()
                .contains("\"command\": \"/usr/bin/freefall\"")
        );
        assert_eq!(c.copy_text("mcp-url").unwrap(), "http://127.0.0.1:8766/mcp");
        assert!(c.copy_text("else").is_err());
    }

    #[test]
    fn the_missing_key_banner_follows_the_chosen_provider() {
        let (mut c, mut s) = controller();
        let banner = |c: &SettingsController, s: &Settings| c.view(s, true)["banner"].as_str().unwrap().to_owned();
        c.expect_a_key();
        assert_eq!(banner(&c, &s), "", "not before the keyring is read");
        c.keys_read(
            vec![("OPENROUTER_API_KEY".into(), false), ("OPENAI_API_KEY".into(), false)],
            None,
        );
        assert_eq!(
            banner(&c, &s),
            "Add your OpenRouter key in Settings to start Falling Fast."
        );
        c.apply(&mut s, "provider", "OpenAI").unwrap();
        assert_eq!(banner(&c, &s), "Add your OpenAI key in Settings to start Falling Fast.");
        for none in ["Local", "ChatGPT plan", "Demo"] {
            c.apply(&mut s, "provider", none).unwrap();
            assert_eq!(banner(&c, &s), "", "{none} needs no key");
        }
        c.apply(&mut s, "provider", "OpenAI").unwrap();
        save_key(&mut c, &s, "provider", "sk-openai-0123456789").unwrap();
        assert_eq!(banner(&c, &s), "", "gone once the key is saved");
        c.apply(&mut s, "provider", "Gemini").unwrap();
        assert!(!banner(&c, &s).is_empty());
        c.started();
        assert_eq!(banner(&c, &s), "");
    }

    #[test]
    fn only_the_tokens_header_is_cleared_from_the_clipboard() {
        assert_eq!(clipboard_clear_ms("mcp-header"), 60_000);
        for kind in ["claude-code", "codex", "cursor", "mcp-url"] {
            assert_eq!(clipboard_clear_ms(kind), 0);
        }
    }

    #[test]
    fn a_broken_keyring_is_said_plainly_and_saves_nothing() {
        let mut c = SettingsController::new(Secrets::failing());
        let s = Settings::default();
        assert!(save_key(&mut c, &s, "provider", "sk-or-v1-0123456789abcdef").is_err());
        assert!(!c.view(&s, true)["message"].as_str().unwrap().is_empty());
        assert_eq!(c.view(&s, true)["key_saved"], false);
    }
}
