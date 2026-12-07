use image::ImageFormat;
use poem::{error::InternalServerError, http::StatusCode, web::Data, Error, Result};
use poem_openapi::{
    payload::{Binary, Json, PlainText},
    types::{Email, MaybeUndefined},
    ApiRequest, Object, OpenApi,
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::{
    api::{tags::ApiTags, token::Token, SmtpConfig, UserInfo},
    config::Config,
    create_user::{CreateUser, CreateUserBy},
    server::create_random_str,
    state::{send_mail, DynamicConfig, DynamicConfigEntry},
    State,
};

/// Server metrics
#[derive(Debug, Object)]
pub struct Metrics {
    user_count: usize,
    group_count: usize,
    online_user_count: usize,
    version: String,
}

/// Frontend url
#[derive(Debug, Object, Serialize, Deserialize, Default)]
pub struct FrontendUrlConfig {
    #[serde(default)]
    pub url: Option<String>,
}

impl DynamicConfig for FrontendUrlConfig {
    type Instance = Self;

    fn name() -> &'static str {
        "frontend-url"
    }

    fn create_instance(self, _config: &Config) -> Self::Instance {
        self
    }
}

/// Organization info
#[derive(Debug, Object, Serialize, Deserialize)]
pub struct OrganizationConfig {
    #[serde(
        default = "default_organization_name",
        deserialize_with = "deserialize_organization_name"
    )]
    name: String,
    #[serde(default)]
    description: Option<String>,
}

fn default_organization_name() -> String {
    "unknown".to_string()
}

fn deserialize_organization_name<'de, D>(deserializer: D) -> std::result::Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_else(default_organization_name))
}

impl DynamicConfig for OrganizationConfig {
    type Instance = Self;

    fn name() -> &'static str {
        "organization"
    }

    fn create_instance(self, _config: &Config) -> Self::Instance {
        self
    }
}

impl Default for OrganizationConfig {
    fn default() -> Self {
        Self {
            name: "unknown".to_string(),
            description: None,
        }
    }
}

/// System common configuration
#[derive(Debug, Object, Serialize, Deserialize, Clone)]
pub struct CommonConfig {
    #[serde(
        default = "default_true",
        deserialize_with = "deserialize_bool_or_true"
    )]
    pub show_user_online_status: bool,
    #[serde(
        default = "default_true",
        deserialize_with = "deserialize_bool_or_true"
    )]
    pub webclient_auto_update: bool,
    #[serde(default, deserialize_with = "deserialize_bool_or_false")]
    pub contact_verification_enable: bool,
    #[serde(
        default = "default_chat_layout_mode",
        deserialize_with = "deserialize_chat_layout_mode"
    )]
    pub chat_layout_mode: String,
    #[serde(
        default = "default_max_file_expiry_mode",
        deserialize_with = "deserialize_max_file_expiry_mode"
    )]
    pub max_file_expiry_mode: String,
    #[serde(default, deserialize_with = "deserialize_bool_or_false")]
    pub only_admin_can_create_group: bool,
    #[serde(default, deserialize_with = "deserialize_bool_or_false")]
    pub who_can_invite_users: bool,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    pub ext_setting: Option<String>,
    #[serde(default, deserialize_with = "deserialize_bool_or_false")]
    pub msg_smtp_notify_enable: bool,
    #[serde(default, deserialize_with = "deserialize_i64_or_zero")]
    pub msg_smtp_notify_delay_seconds: i64,
    #[serde(
        default = "default_true",
        deserialize_with = "deserialize_bool_or_true"
    )]
    pub dm_enable: bool,
    #[serde(
        default = "default_true",
        deserialize_with = "deserialize_bool_or_true"
    )]
    pub add_friend_enable: bool,
    #[serde(
        default = "default_true",
        deserialize_with = "deserialize_bool_or_true"
    )]
    pub search_user_enable: bool,
    #[oai(skip_serializing_if_is_none)]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_opt_bool"
    )]
    pub hide_user_email: Option<bool>,
}

fn default_true() -> bool {
    true
}

fn default_chat_layout_mode() -> String {
    "Left".to_string()
}

fn default_max_file_expiry_mode() -> String {
    "Off".to_string()
}

fn deserialize_bool_or_true<'de, D>(deserializer: D) -> std::result::Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(match Option::<Value>::deserialize(deserializer)? {
        Some(Value::Bool(v)) => v,
        _ => true,
    })
}

fn deserialize_bool_or_false<'de, D>(deserializer: D) -> std::result::Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(match Option::<Value>::deserialize(deserializer)? {
        Some(Value::Bool(v)) => v,
        _ => false,
    })
}

fn deserialize_opt_bool<'de, D>(deserializer: D) -> std::result::Result<Option<bool>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(match Option::<Value>::deserialize(deserializer)? {
        Some(Value::Bool(v)) => Some(v),
        _ => None,
    })
}

fn deserialize_chat_layout_mode<'de, D>(deserializer: D) -> std::result::Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(match Option::<Value>::deserialize(deserializer)? {
        Some(Value::String(v)) if !v.is_empty() => v,
        _ => default_chat_layout_mode(),
    })
}

fn deserialize_max_file_expiry_mode<'de, D>(
    deserializer: D,
) -> std::result::Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(match Option::<Value>::deserialize(deserializer)? {
        Some(Value::String(v)) if !v.is_empty() => v,
        _ => default_max_file_expiry_mode(),
    })
}

fn deserialize_i64_or_zero<'de, D>(deserializer: D) -> std::result::Result<i64, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(match Option::<Value>::deserialize(deserializer)? {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        _ => 0,
    })
}

fn deserialize_opt_string<'de, D>(deserializer: D) -> std::result::Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(match Option::<Value>::deserialize(deserializer)? {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s),
        Some(other) => Some(other.to_string()),
    })
}

impl Default for CommonConfig {
    fn default() -> Self {
        Self {
            show_user_online_status: true,
            webclient_auto_update: true,
            contact_verification_enable: false,
            chat_layout_mode: default_chat_layout_mode(),
            max_file_expiry_mode: default_max_file_expiry_mode(),
            only_admin_can_create_group: false,
            who_can_invite_users: false,
            ext_setting: None,
            msg_smtp_notify_enable: false,
            msg_smtp_notify_delay_seconds: 0,
            dm_enable: true,
            add_friend_enable: true,
            search_user_enable: true,
            hide_user_email: None,
        }
    }
}

impl DynamicConfig for CommonConfig {
    type Instance = Self;

    fn name() -> &'static str {
        "common"
    }

    fn create_instance(self, _config: &Config) -> Self::Instance {
        self
    }
}

#[derive(Debug, Object)]
struct UpdateCommonConfigRequest {
    show_user_online_status: Option<bool>,
    webclient_auto_update: Option<bool>,
    contact_verification_enable: Option<bool>,
    chat_layout_mode: Option<String>,
    max_file_expiry_mode: Option<String>,
    only_admin_can_create_group: Option<bool>,
    who_can_invite_users: Option<bool>,
    ext_setting: MaybeUndefined<String>,
    msg_smtp_notify_enable: Option<bool>,
    msg_smtp_notify_delay_seconds: Option<i64>,
    dm_enable: Option<bool>,
    add_friend_enable: Option<bool>,
    search_user_enable: Option<bool>,
    hide_user_email: Option<bool>,
}

#[derive(ApiRequest)]
enum UploadLogoRequest {
    #[oai(content_type = "image/png")]
    Image(Binary<Vec<u8>>),
}

#[derive(Object)]
struct SendMailRequest {
    to: String,
    subject: String,
    content: String,
}

#[derive(Object)]
struct CreateAdminRequest {
    email: Email,
    name: String,
    password: String,
    gender: i32,
}

pub struct ApiAdminSystem;

#[OpenApi(prefix_path = "/admin/system", tag = "ApiTags::AdminSystem")]
impl ApiAdminSystem {
    /// Get the server version
    #[oai(path = "/version", method = "get")]
    async fn version(&self) -> PlainText<&'static str> {
        PlainText(env!("CARGO_PKG_VERSION"))
    }

    /// Create administrator user
    #[oai(path = "/create_admin", method = "post")]
    async fn create_admin_user(
        &self,
        state: Data<&State>,
        mut req: Json<CreateAdminRequest>,
    ) -> Result<Json<UserInfo>> {
        if !state.cache.read().await.users.is_empty() {
            return Err(poem::Error::from_status(StatusCode::FORBIDDEN));
        }

        req.email.0 = req.email.0.to_lowercase();
        let (uid, user) = match state
            .create_user(
                CreateUser::new(
                    &req.name,
                    CreateUserBy::Password {
                        email: &req.email,
                        password: &req.password,
                    },
                    true,
                )
                .gender(req.gender),
            )
            .await
        {
            Ok(res) => res,
            Err(_) => return Err(poem::Error::from_status(StatusCode::FORBIDDEN)),
        };

        // update user.is_admin
        Ok(Json(user.api_user_info(uid)))
    }

    /// Returns `true` means that the server has been initialized
    #[oai(path = "/initialized", method = "get")]
    async fn initialized(&self, state: Data<&State>) -> Json<bool> {
        let cache = state.cache.read().await;
        Json(!cache.users.is_empty())
    }

    /// Get the system metrics
    #[oai(path = "/metrics", method = "get")]
    async fn get_metrics(&self, state: Data<&State>, token: Token) -> Result<Json<Metrics>> {
        if !token.is_admin {
            return Err(Error::from_status(StatusCode::FORBIDDEN));
        }

        let cache = state.cache.read().await;
        Ok(Json(Metrics {
            user_count: cache.users.iter().filter(|user| !user.1.is_guest).count(),
            group_count: cache.groups.len(),
            online_user_count: cache
                .users
                .values()
                .filter(|user| !user.is_guest && user.is_online())
                .count(),
            version: env!("CARGO_PKG_VERSION").to_string(),
        }))
    }

    /// Get the organization info
    #[oai(path = "/organization", method = "get")]
    async fn get_organization(&self, state: Data<&State>) -> Result<Json<OrganizationConfig>> {
        let entry = state.load_dynamic_config::<OrganizationConfig>().await?;
        Ok(Json(entry.config))
    }

    /// Set the organization info
    #[oai(path = "/organization", method = "post")]
    async fn set_organization(
        &self,
        state: Data<&State>,
        token: Token,
        req: Json<OrganizationConfig>,
    ) -> Result<()> {
        if !token.is_admin {
            return Err(Error::from_status(StatusCode::FORBIDDEN));
        }
        state
            .set_dynamic_config(DynamicConfigEntry {
                enabled: true,
                config: req.0,
            })
            .await?;
        Ok(())
    }

    /// Upload the organization logo
    #[oai(path = "/organization/logo", method = "post")]
    async fn upload_organization_logo(
        &self,
        state: Data<&State>,
        token: Token,
        logo: UploadLogoRequest,
    ) -> Result<()> {
        if !token.is_admin {
            return Err(Error::from_status(StatusCode::FORBIDDEN));
        }

        let UploadLogoRequest::Image(data) = logo;
        let logo = image::load_from_memory(&data).map_err(InternalServerError)?;
        let logo = logo.thumbnail(240, 240);
        let path = state.config.system.data_dir.join("organization.png");
        logo.save_with_format(path, ImageFormat::Png)
            .map_err(InternalServerError)?;
        Ok(())
    }

    /// Send email(only for test)
    #[oai(path = "/send_mail", method = "post")]
    async fn send_mail(
        &self,
        state: Data<&State>,
        token: Token,
        req: Json<SendMailRequest>,
    ) -> Result<()> {
        if !token.is_admin {
            return Err(Error::from_status(StatusCode::FORBIDDEN));
        }

        let smtp_config = state
            .get_dynamic_config_instance::<SmtpConfig>()
            .await
            .ok_or_else(|| Error::from_status(StatusCode::SERVICE_UNAVAILABLE))?;
        Ok(send_mail(&smtp_config, &req.to, &req.subject, &req.content).await?)
    }

    /// Get the secret for third-party authentication
    #[oai(path = "/third_party_secret", method = "get")]
    async fn third_party_secret(
        &self,
        state: Data<&State>,
        token: Token,
    ) -> Result<PlainText<String>> {
        if !token.is_admin {
            return Err(Error::from_status(StatusCode::FORBIDDEN));
        }
        let key_config = state.key_config.read().await;
        Ok(PlainText(key_config.third_party_secret.clone()))
    }

    /// Update third-party secret
    #[oai(path = "/third_party_secret", method = "post")]
    async fn update_third_party_secret(
        &self,
        state: Data<&State>,
        token: Token,
    ) -> Result<PlainText<String>> {
        if !token.is_admin {
            return Err(Error::from_status(StatusCode::FORBIDDEN));
        }

        let mut key_config = state.key_config.write().await;
        let new_third_party_secret = create_random_str(32);
        key_config.third_party_secret = new_third_party_secret.clone();

        let key_config_path = state.config.system.data_dir.join("key.json");
        std::fs::write(
            key_config_path,
            serde_json::to_vec(&*key_config).map_err(InternalServerError)?,
        )
        .map_err(InternalServerError)?;

        Ok(PlainText(new_third_party_secret))
    }

    /// Get the frontend url
    #[oai(path = "/frontend_url", method = "get")]
    async fn get_frontend_url(
        &self,
        state: Data<&State>,
        token: Token,
    ) -> Result<PlainText<String>> {
        if !token.is_admin {
            return Err(Error::from_status(StatusCode::FORBIDDEN));
        }

        Ok(PlainText(
            state
                .get_dynamic_config_instance::<FrontendUrlConfig>()
                .await
                .and_then(|config| config.url.clone())
                .unwrap_or_default(),
        ))
    }

    /// Update the frontend url
    #[oai(path = "/update_frontend_url", method = "post")]
    async fn update_frontend_url(
        &self,
        state: Data<&State>,
        token: Token,
        frontend_url: PlainText<String>,
    ) -> Result<()> {
        if !token.is_admin {
            return Err(Error::from_status(StatusCode::FORBIDDEN));
        }

        let frontend_url = frontend_url.0.trim_end_matches('/');
        let re = regex::Regex::new(r#"^https?://[\w\-\.]+(:\d+)?$"#).unwrap();
        if !re.is_match(frontend_url) {
            return Err(Error::from_string(
                "Bad url format!",
                StatusCode::BAD_REQUEST,
            ));
        }

        state
            .set_dynamic_config(DynamicConfigEntry {
                enabled: true,
                config: FrontendUrlConfig {
                    url: Some(frontend_url.to_string()),
                },
            })
            .await?;
        Ok(())
    }

    /// Get system common settings
    #[oai(path = "/common", method = "get")]
    async fn get_common(&self, state: Data<&State>) -> Result<Json<CommonConfig>> {
        let entry = state.load_dynamic_config::<CommonConfig>().await?;
        Ok(Json(entry.config))
    }

    /// Update system common settings
    #[oai(path = "/common", method = "put")]
    async fn update_common(
        &self,
        state: Data<&State>,
        token: Token,
        req: Json<UpdateCommonConfigRequest>,
    ) -> Result<()> {
        if !token.is_admin {
            return Err(Error::from_status(StatusCode::FORBIDDEN));
        }

        let mut entry = state.load_dynamic_config::<CommonConfig>().await?;
        if let Some(v) = req.0.show_user_online_status {
            entry.config.show_user_online_status = v;
        }
        if let Some(v) = req.0.webclient_auto_update {
            entry.config.webclient_auto_update = v;
        }
        if let Some(v) = req.0.contact_verification_enable {
            entry.config.contact_verification_enable = v;
        }
        if let Some(v) = req.0.chat_layout_mode {
            entry.config.chat_layout_mode = v;
        }
        if let Some(v) = req.0.max_file_expiry_mode {
            entry.config.max_file_expiry_mode = v;
        }
        if let Some(v) = req.0.only_admin_can_create_group {
            entry.config.only_admin_can_create_group = v;
        }
        if let Some(v) = req.0.who_can_invite_users {
            entry.config.who_can_invite_users = v;
        }
        match req.0.ext_setting {
            MaybeUndefined::Value(v) => entry.config.ext_setting = Some(v),
            MaybeUndefined::Null => entry.config.ext_setting = None,
            MaybeUndefined::Undefined => {}
        }
        if let Some(v) = req.0.msg_smtp_notify_enable {
            entry.config.msg_smtp_notify_enable = v;
        }
        if let Some(v) = req.0.msg_smtp_notify_delay_seconds {
            entry.config.msg_smtp_notify_delay_seconds = v;
        }
        if let Some(v) = req.0.dm_enable {
            entry.config.dm_enable = v;
        }
        if let Some(v) = req.0.add_friend_enable {
            entry.config.add_friend_enable = v;
        }
        if let Some(v) = req.0.search_user_enable {
            entry.config.search_user_enable = v;
        }
        if let Some(v) = req.0.hide_user_email {
            entry.config.hide_user_email = Some(v);
        }

        state
            .set_dynamic_config(DynamicConfigEntry {
                enabled: true,
                config: entry.config,
            })
            .await?;
        Ok(())
    }
}

#[test]
fn test_frontend_url() {
    let re = regex::Regex::new(r#"^https?://[\w\-\.]+(:\d+)?$"#).unwrap();
    assert!(re.is_match("http://1.2.3.4:4000"));
    assert!(re.is_match("http://domain.com"));
    assert!(re.is_match("http://domain.com:3000"));
    assert!(re.is_match("https://domain.com:3000"));
    assert!(re.is_match("http://127.0.0.1"));
    assert!(re.is_match("http://127.0.0.1:3000"));
    assert!(re.is_match("https://127.0.0.1:3000"));
    assert!(!re.is_match("ftp://127.0.0.1:3000"));
}

#[test]
fn test_replace_config() {
    let a = r#"frontend_url = "http://a.com/""#;
    let re = regex::Regex::new(r#"frontend_url\s*=\s*".*?""#).unwrap();
    let b = re.replace(a, format!(r#"frontend_url = "{}""#, "http://b.com/"));
    assert_eq!(b, r#"frontend_url = "http://b.com/""#);
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::test_harness::TestServer;

    #[tokio::test]
    async fn set_organization() {
        let server = TestServer::new().await;
        let admin_token = server.login_admin().await;

        let resp = server.get("/api/admin/system/organization").send().await;
        resp.assert_status_is_ok();
        resp.assert_json(&json!({
            "name": "unknown",
            "description": null,
        }))
        .await;

        server
            .post("/api/admin/system/organization")
            .header("X-API-Key", &admin_token)
            .body_json(&json!({
                "name": "abc",
                "description": "def"
            }))
            .send()
            .await
            .assert_status_is_ok();

        let resp = server.get("/api/admin/system/organization").send().await;
        resp.assert_status_is_ok();
        resp.assert_json(&json!({
            "name": "abc",
            "description": "def",
        }))
        .await;
    }

    #[tokio::test]
    async fn test_update_frontend_url() {
        let server = TestServer::new().await;
        let admin_token = server.login_admin().await;

        let resp = server
            .post("/api/admin/system/update_frontend_url")
            .header("X-API-Key", &admin_token)
            .content_type("text/plain")
            .body("http://1.2.3.4:4000")
            .send()
            .await;
        resp.assert_status_is_ok();
    }

    #[tokio::test]
    async fn test_system_common_get_and_put() {
        let server = TestServer::new().await;
        let admin_token = server.login_admin().await;
        server.create_user(&admin_token, "user1@voce.chat").await;
        let user_token = server.login("user1@voce.chat").await;

        let resp = server.get("/api/admin/system/common").send().await;
        resp.assert_status_is_ok();
        resp.assert_json(&json!({
            "show_user_online_status": true,
            "webclient_auto_update": true,
            "contact_verification_enable": false,
            "chat_layout_mode": "Left",
            "max_file_expiry_mode": "Off",
            "only_admin_can_create_group": false,
            "who_can_invite_users": false,
            "ext_setting": null,
            "msg_smtp_notify_enable": false,
            "msg_smtp_notify_delay_seconds": 0,
            "dm_enable": true,
            "add_friend_enable": true,
            "search_user_enable": true,
        }))
        .await;

        // Non-admin cannot update common settings
        server
            .put("/api/admin/system/common")
            .header("X-API-Key", &user_token)
            .body_json(&json!({ "chat_layout_mode": "SelfRight" }))
            .send()
            .await
            .assert_status(poem::http::StatusCode::FORBIDDEN);

        // Admin partial update preserves other fields
        server
            .put("/api/admin/system/common")
            .header("X-API-Key", &admin_token)
            .body_json(&json!({
                "chat_layout_mode": "SelfRight",
                "ext_setting": "{\"only_admin_can_see_channel_members\":true}",
                "dm_enable": false
            }))
            .send()
            .await
            .assert_status_is_ok();

        let resp = server.get("/api/admin/system/common").send().await;
        resp.assert_status_is_ok();
        resp.assert_json(&json!({
            "show_user_online_status": true,
            "webclient_auto_update": true,
            "contact_verification_enable": false,
            "chat_layout_mode": "SelfRight",
            "max_file_expiry_mode": "Off",
            "only_admin_can_create_group": false,
            "who_can_invite_users": false,
            "ext_setting": "{\"only_admin_can_see_channel_members\":true}",
            "msg_smtp_notify_enable": false,
            "msg_smtp_notify_delay_seconds": 0,
            "dm_enable": false,
            "add_friend_enable": true,
            "search_user_enable": true,
        }))
        .await;

        // Clearing ext_setting to null works without touching other fields
        server
            .put("/api/admin/system/common")
            .header("X-API-Key", &admin_token)
            .body_json(&json!({ "ext_setting": null }))
            .send()
            .await
            .assert_status_is_ok();

        let resp = server.get("/api/admin/system/common").send().await;
        resp.assert_status_is_ok();
        let body = resp.json().await;
        body.value().object().get("ext_setting").assert_null();
        body.value()
            .object()
            .get("chat_layout_mode")
            .assert_string("SelfRight");
    }

    #[test]
    fn test_common_config_tolerates_newer_and_nullable_schema() {
        let cfg: super::CommonConfig = serde_json::from_str(
            r#"{
                "show_user_online_status": null,
                "chat_layout_mode": null,
                "max_file_expiry_mode": 0,
                "who_can_invite_users": "EveryOne",
                "msg_smtp_notify_delay_seconds": null,
                "ext_setting": {"k": 1},
                "future_field": [1, 2, 3]
            }"#,
        )
        .unwrap();
        assert!(cfg.show_user_online_status);
        assert_eq!(cfg.chat_layout_mode, "Left");
        assert_eq!(cfg.max_file_expiry_mode, "Off");
        assert!(!cfg.who_can_invite_users);
        assert_eq!(cfg.msg_smtp_notify_delay_seconds, 0);
        assert_eq!(cfg.ext_setting.as_deref(), Some("{\"k\":1}"));
        assert_eq!(cfg.hide_user_email, None);
    }
}
