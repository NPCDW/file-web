use std::collections::HashSet;
use std::env;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use axum::http::StatusCode;
use rustix::fs::OFlags;
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};

use crate::auth::validate_token;
use crate::error::{Error, Result};
use crate::files::validate_path;
use crate::{Settings, canonical_paths, random_id};

#[cfg(test)]
mod tests;

const CONFIG_NAME: &str = "config.yml";
const CONFIG_LIMIT: u64 = 256 * 1024;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const DEFAULT_ROOT: &str = "data";

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    bind: String,
    root: PathBuf,
    web_root: PathBuf,
    token: Option<String>,
    secure_cookies: bool,
    upload_limit: u64,
    preferences: Preferences,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:8080".into(),
            root: DEFAULT_ROOT.into(),
            web_root: "dist".into(),
            token: None,
            secure_cookies: false,
            upload_limit: 1024 * 1024 * 1024,
            preferences: Preferences::default(),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Layout {
    List,
    #[default]
    #[serde(alias = "compact")]
    Grid,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Preferences {
    max_bytes: Option<u64>,
    auto_bytes: u64,
    shortcuts: Vec<String>,
    layout: Layout,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            max_bytes: None,
            auto_bytes: 1024 * 1024,
            shortcuts: Vec::new(),
            layout: Layout::default(),
        }
    }
}

impl Preferences {
    fn validate(&self) -> io::Result<()> {
        let mut paths = HashSet::new();
        if self.max_bytes.is_some_and(|bytes| bytes > MAX_SAFE_INTEGER)
            || self.auto_bytes > MAX_SAFE_INTEGER
        {
            return Err(invalid("预览和编辑大小限制超出范围"));
        }
        if self
            .shortcuts
            .iter()
            .any(|path| validate_path(path, false).is_err() || !paths.insert(path))
        {
            return Err(invalid("快捷目录必须是不重复的有效相对路径"));
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Overrides {
    bind: Option<String>,
    root: Option<PathBuf>,
    web_root: Option<PathBuf>,
    token: Option<String>,
    secure_cookies: Option<bool>,
    upload_limit: Option<u64>,
}

impl Overrides {
    pub fn from_env() -> io::Result<Self> {
        let root = env::var_os("FILE_WEB_ROOT").map(PathBuf::from);
        if root.as_ref().is_some_and(|path| !path.is_absolute()) {
            return Err(invalid("FILE_WEB_ROOT 必须是绝对路径"));
        }
        let web_root = env::var_os("FILE_WEB_UI")
            .map(|path| {
                if path.is_empty() {
                    return Err(invalid("FILE_WEB_UI 不能为空"));
                }
                env::current_dir().map(|cwd| cwd.join(path))
            })
            .transpose()?;
        let secure_cookies = optional_env("FILE_WEB_SECURE_COOKIE")?
            .map(|value| {
                value
                    .parse()
                    .map_err(|_| invalid("FILE_WEB_SECURE_COOKIE 必须是 true 或 false"))
            })
            .transpose()?;
        let upload_limit = optional_env("FILE_WEB_UPLOAD_LIMIT")?
            .map(|value| {
                value
                    .parse()
                    .map_err(|_| invalid("FILE_WEB_UPLOAD_LIMIT 必须是正整数"))
            })
            .transpose()?;
        Ok(Self {
            bind: optional_env("FILE_WEB_BIND")?,
            root,
            web_root,
            token: optional_env("FILE_WEB_TOKEN")?,
            secure_cookies,
            upload_limit,
        })
    }

    fn fields(&self) -> Vec<&'static str> {
        [
            (self.bind.is_some(), "bind"),
            (self.root.is_some(), "root"),
            (self.web_root.is_some(), "webRoot"),
            (self.token.is_some(), "token"),
            (self.secure_cookies.is_some(), "secureCookies"),
            (self.upload_limit.is_some(), "uploadLimit"),
        ]
        .into_iter()
        .filter_map(|(set, name)| set.then_some(name))
        .collect()
    }
}

#[derive(PartialEq)]
struct Runtime {
    bind: SocketAddr,
    root: PathBuf,
    web_root: PathBuf,
    secure_cookies: bool,
    upload_limit: u64,
    token_hash: [u8; 32],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SettingsView {
    bind: SocketAddr,
    root: PathBuf,
    web_root: PathBuf,
    secure_cookies: bool,
    upload_limit: u64,
    preferences: Preferences,
    overridden: Vec<&'static str>,
    pending_restart: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    config_error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SettingsPatch {
    #[serde(default, deserialize_with = "field_present")]
    bind: bool,
    #[serde(default, deserialize_with = "field_present")]
    root: bool,
    #[serde(default, deserialize_with = "field_present")]
    web_root: bool,
    token: Option<String>,
    secure_cookies: Option<bool>,
    upload_limit: Option<u64>,
    preferences: Option<PreferencesPatch>,
}

fn field_present<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<bool, D::Error> {
    serde::de::IgnoredAny::deserialize(d).map(|_| true)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PreferencesPatch {
    // An omitted limit is unchanged; explicit null removes it.
    #[serde(default, deserialize_with = "nullable_limit")]
    max_bytes: Option<Option<u64>>,
    auto_bytes: Option<u64>,
    shortcuts: Option<Vec<String>>,
    add_shortcut: Option<String>,
    remove_shortcut: Option<String>,
    layout: Option<Layout>,
}

fn nullable_limit<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Option<u64>>, D::Error> {
    Option::deserialize(d).map(Some)
}

impl SettingsPatch {
    pub fn validate_writable(&self) -> Result<()> {
        if self.bind || self.root || self.web_root {
            return Err(Error::new(
                StatusCode::BAD_REQUEST,
                "文件根目录、网页资源目录和监听地址只读，请通过 YAML 或环境变量配置",
            )
            .code("readOnlySettings"));
        }
        Ok(())
    }

    fn apply(self, saved: &mut Config, env: &Overrides) -> Result<()> {
        self.validate_writable()?;
        if (self.token.is_some() && env.token.is_some())
            || (self.secure_cookies.is_some() && env.secure_cookies.is_some())
            || (self.upload_limit.is_some() && env.upload_limit.is_some())
        {
            return Err(Error::conflict("环境变量覆盖的设置不能在网页上修改"));
        }
        if let Some(value) = self.token {
            saved.token = Some(value);
        }
        if let Some(value) = self.secure_cookies {
            saved.secure_cookies = value;
        }
        if let Some(value) = self.upload_limit {
            saved.upload_limit = value;
        }
        if let Some(patch) = self.preferences {
            let preferences = &mut saved.preferences;
            if let Some(value) = patch.max_bytes {
                preferences.max_bytes = value;
            }
            if let Some(value) = patch.auto_bytes {
                preferences.auto_bytes = value;
            }
            if let Some(value) = patch.shortcuts {
                preferences.shortcuts = value;
            }
            if let Some(value) = patch.add_shortcut {
                if validate_path(&value, false).is_err() || preferences.shortcuts.contains(&value) {
                    return Err(Error::new(StatusCode::BAD_REQUEST, "快捷目录无效或已存在"));
                }
                preferences.shortcuts.push(value);
            }
            if let Some(value) = patch.remove_shortcut {
                preferences.shortcuts.retain(|path| path != &value);
            }
            if let Some(value) = patch.layout {
                preferences.layout = value;
            }
        }
        Ok(())
    }
}

pub(crate) struct ConfigStore {
    base: PathBuf,
    path: PathBuf,
    env: Overrides,
    cookie_name: String,
    running: Runtime,
    // Serializes the complete read/modify/write transaction and stores the last valid YAML.
    saved: Mutex<Config>,
}

impl ConfigStore {
    pub fn open(base: &Path, env: Overrides) -> io::Result<(Self, Settings, SocketAddr)> {
        let base = base.canonicalize()?;
        let dir = base.join("config");
        match DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => (),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => (),
            Err(err) => return Err(err),
        }
        if !fs::symlink_metadata(&dir)?.is_dir() {
            return Err(invalid("config 必须是实际目录，不能是符号链接"));
        }
        let session_cookie_name = cookie_name(&load_instance_id(&dir)?);
        let path = dir.join(CONFIG_NAME);
        let saved = match read_config(&path) {
            Ok(saved) => saved,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let saved = Config {
                    token: Some(random_id().map_err(|_| io::Error::other("无法生成访问令牌"))?),
                    ..Config::default()
                };
                match write_config(&path, &saved, true) {
                    Ok(()) => saved,
                    Err(err) if err.kind() == io::ErrorKind::AlreadyExists => read_config(&path)?,
                    Err(err) => return Err(err),
                }
            }
            Err(err) => return Err(err),
        };
        if env.root.is_none() && saved.root == Path::new(DEFAULT_ROOT) {
            fs::create_dir_all(base.join(DEFAULT_ROOT))?;
        }
        let (running, settings) = resolve(&base, &dir, &env, &saved).map_err(invalid)?;
        let bind = running.bind;
        Ok((
            Self {
                base,
                path,
                env,
                cookie_name: session_cookie_name,
                running,
                saved: Mutex::new(saved),
            },
            settings,
            bind,
        ))
    }

    pub fn cookie_name(&self) -> &str {
        &self.cookie_name
    }

    pub fn view(&self) -> Result<SettingsView> {
        let mut cached = self.saved.lock().map_err(|_| Error::internal())?;
        if let Ok(saved) = read_config(&self.path) {
            let view = self.describe(saved.clone())?;
            if view.config_error.is_none() {
                *cached = saved;
            }
            Ok(view)
        } else {
            let mut view = self.describe(cached.clone())?;
            view.config_error = Some("配置文件无法读取或解析，正在使用上次有效配置".into());
            view.pending_restart = true;
            Ok(view)
        }
    }

    pub fn update(&self, patch: SettingsPatch) -> Result<SettingsView> {
        let mut cached = self.saved.lock().map_err(|_| Error::internal())?;
        let bytes = read_config_bytes(&self.path)
            .map_err(|_| Error::conflict("无法读取当前配置文件，请检查后重试"))?;
        let (mut saved, repair) = match parse_config(&bytes) {
            Ok(saved) => (saved, false),
            Err(_) => (cached.clone(), true),
        };
        let previous = saved.clone();
        let startup_changed =
            patch.token.is_some() || patch.secure_cookies.is_some() || patch.upload_limit.is_some();
        patch.apply(&mut saved, &self.env)?;
        saved
            .preferences
            .validate()
            .map_err(|_| Error::new(StatusCode::BAD_REQUEST, "预览和编辑大小限制或快捷目录无效"))?;
        let view = match resolve(&self.base, &self.base.join("config"), &self.env, &saved) {
            Ok((runtime, _)) => self.describe_resolved(saved.clone(), runtime),
            Err(_) if !startup_changed => self.describe(saved.clone())?,
            Err(message) => return Err(Error::new(StatusCode::BAD_REQUEST, message)),
        };
        if repair {
            let backup = self
                .path
                .with_file_name(format!("config.invalid-{}.yml", random_id()?));
            write_config_bytes(&backup, &bytes, true)
                .map_err(|_| Error::conflict("无法备份损坏的配置文件"))?;
        }
        if repair || saved != previous {
            write_config(&self.path, &saved, false).map_err(|err| {
                if err.kind() == io::ErrorKind::InvalidInput {
                    Error::new(StatusCode::BAD_REQUEST, "配置文件超过大小限制")
                } else {
                    Error::new(StatusCode::INTERNAL_SERVER_ERROR, "无法写入配置文件")
                }
            })?;
        }
        if view.config_error.is_none() {
            *cached = saved;
        }
        Ok(view)
    }

    fn describe(&self, saved: Config) -> Result<SettingsView> {
        let dir = self.base.join("config");
        match resolve(&self.base, &dir, &self.env, &saved) {
            Ok((runtime, _)) => Ok(self.describe_resolved(saved, runtime)),
            Err(message) => Ok(SettingsView {
                bind: self.running.bind,
                root: self.running.root.clone(),
                web_root: self.running.web_root.clone(),
                secure_cookies: self.running.secure_cookies,
                upload_limit: self.running.upload_limit,
                preferences: saved.preferences,
                overridden: self.env.fields(),
                pending_restart: true,
                config_error: Some(message.to_owned()),
            }),
        }
    }

    fn describe_resolved(&self, saved: Config, runtime: Runtime) -> SettingsView {
        SettingsView {
            pending_restart: runtime != self.running,
            bind: runtime.bind,
            root: runtime.root,
            web_root: runtime.web_root,
            secure_cookies: runtime.secure_cookies,
            upload_limit: runtime.upload_limit,
            preferences: saved.preferences,
            overridden: self.env.fields(),
            config_error: None,
        }
    }
}

fn resolve(
    base: &Path,
    config_dir: &Path,
    env: &Overrides,
    saved: &Config,
) -> std::result::Result<(Runtime, Settings), &'static str> {
    let bind = env
        .bind
        .as_ref()
        .unwrap_or(&saved.bind)
        .parse()
        .map_err(|_| "监听地址无效（需要 IP 地址和端口）")?;
    let token = env
        .token
        .as_ref()
        .or(saved.token.as_ref())
        .ok_or("请在配置文件或环境变量中设置访问令牌")?;
    validate_token(token).map_err(|_| "访问令牌必须是 32–512 个可打印的非空格 ASCII 字符")?;
    let secure_cookies = env.secure_cookies.unwrap_or(saved.secure_cookies);
    let upload_limit = env.upload_limit.unwrap_or(saved.upload_limit);
    if upload_limit == 0 || upload_limit > MAX_SAFE_INTEGER {
        return Err("上传上限必须是有效的正整数字节数");
    }
    saved
        .preferences
        .validate()
        .map_err(|_| "预览和编辑限制或快捷目录无效")?;
    if (env.root.is_none() && saved.root.as_os_str().is_empty())
        || (env.web_root.is_none() && saved.web_root.as_os_str().is_empty())
    {
        return Err("目录不能为空");
    }
    let root = env.root.clone().unwrap_or_else(|| base.join(&saved.root));
    let web_root = env
        .web_root
        .clone()
        .unwrap_or_else(|| base.join(&saved.web_root));
    let (root, assets) = canonical_paths(&root, &web_root)
        .map_err(|_| "管理目录必须存在，不能是文件系统根目录，且须与前端资源目录相互独立")?;
    let web_root = assets.unwrap_or(web_root);
    if [&root, &web_root]
        .into_iter()
        .any(|dir| dir.starts_with(config_dir) || config_dir.starts_with(dir))
    {
        return Err("管理目录和前端资源目录均不能与配置目录重叠");
    }
    if root.to_str().is_none() || web_root.to_str().is_none() {
        return Err("目录路径必须为 UTF-8");
    }
    let settings = Settings {
        root: root.clone(),
        web_root: web_root.clone(),
        token: token.clone(),
        secure_cookies,
        upload_limit,
    };
    let runtime = Runtime {
        bind,
        root,
        web_root,
        secure_cookies,
        upload_limit,
        token_hash: Sha256::digest(token).into(),
    };
    Ok((runtime, settings))
}

pub(crate) fn cookie_name(instance_id: &str) -> String {
    let digest = Sha256::digest(instance_id.as_bytes());
    let suffix = digest[..12]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    format!("file_web_session_{suffix}")
}

fn load_instance_id(directory: &Path) -> io::Result<String> {
    let path = directory.join("instance-id");
    match read_instance_id(&path) {
        Ok(id) => return Ok(id),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    let id = random_id().map_err(|_| io::Error::other("无法生成实例编号"))?;
    let mut staged = tempfile::NamedTempFile::new_in(directory)?;
    staged.write_all(id.as_bytes())?;
    staged.as_file().sync_all()?;
    match staged.persist_noclobber(&path) {
        Ok(_) => Ok(id),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => read_instance_id(&path),
        Err(error) => Err(error.error),
    }
}

fn read_instance_id(path: &Path) -> io::Result<String> {
    let flags = (OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid("实例编号必须是常规文件"));
    }
    let mut bytes = Vec::new();
    file.take(257).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() > 256 || !bytes.iter().all(u8::is_ascii_graphic) {
        return Err(invalid("实例编号文件无效"));
    }
    String::from_utf8(bytes).map_err(invalid)
}

fn optional_env(name: &str) -> io::Result<Option<String>> {
    match env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{name} 必须为 UTF-8"),
        )),
    }
}

fn read_config(path: &Path) -> io::Result<Config> {
    parse_config(&read_config_bytes(path)?)
}

fn read_config_bytes(path: &Path) -> io::Result<Vec<u8>> {
    let flags = (OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid("配置必须是常规文件"));
    }
    let mut bytes = Vec::new();
    file.take(CONFIG_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > CONFIG_LIMIT {
        return Err(invalid("配置文件超过大小限制"));
    }
    Ok(bytes)
}

fn parse_config(bytes: &[u8]) -> io::Result<Config> {
    serde_yaml_ng::from_slice(bytes).map_err(|err| {
        let location = err.location().map_or_else(String::new, |loc| {
            format!("（第 {} 行，第 {} 列）", loc.line(), loc.column())
        });
        invalid(format!("配置 YAML 格式无效{location}"))
    })
}

fn write_config(path: &Path, saved: &Config, new: bool) -> io::Result<()> {
    let yaml = serde_yaml_ng::to_string(saved).map_err(|_| io::Error::other("无法序列化配置"))?;
    if yaml.len() as u64 > CONFIG_LIMIT {
        return Err(invalid("配置文件超过大小限制"));
    }
    write_config_bytes(path, yaml.as_bytes(), new)
}

fn write_config_bytes(path: &Path, bytes: &[u8], new: bool) -> io::Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().expect("config directory"))?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    if new {
        file.persist_noclobber(path)?;
    } else {
        file.persist(path)?;
    }
    Ok(())
}

fn invalid(message: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
