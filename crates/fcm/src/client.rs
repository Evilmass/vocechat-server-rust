use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use thiserror::Error;
use tokio::sync::Mutex;

use crate::{
    jwt::{Claims, JwtSigner},
    ApplicationCredentials,
};

const GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";
const SCOPES: &[&str] = &["https://www.googleapis.com/auth/firebase.messaging"];
const DEFAULT_TOKEN_URI: &str = "https://oauth2.googleapis.com/token";
pub const ANDROID_NOTIFICATION_CHANNEL_ID: &str = "vocechat_messages";

#[derive(Debug, Error)]
pub enum FcmError {
    #[error("FCM is not configured (missing project_id, private_key, or client_email)")]
    NotConfigured,
    #[error("FCM OAuth token request failed ({status}): {body}")]
    OAuthError { status: StatusCode, body: String },
    #[error("FCM API error ({status}, error_code={error_code:?}): {body}")]
    ApiError {
        status: StatusCode,
        error_code: Option<String>,
        body: String,
    },
}

impl FcmError {
    /// Returns true only when FCM explicitly indicates the registration token is invalid or unregistered.
    pub fn is_invalid_token(&self) -> bool {
        match self {
            FcmError::ApiError {
                status,
                error_code,
                body,
            } => {
                if matches!(error_code.as_deref(), Some("UNREGISTERED")) {
                    return true;
                }
                if *status == StatusCode::NOT_FOUND && body.contains("UNREGISTERED") {
                    return true;
                }
                if *status == StatusCode::BAD_REQUEST
                    && (body.contains("not a valid FCM registration token")
                        || body.contains("Invalid registration token"))
                {
                    return true;
                }
                false
            }
            _ => false,
        }
    }
}

fn extract_fcm_error_code(body: &str) -> Option<String> {
    let json: Value = serde_json::from_str(body).ok()?;
    let details = json.get("error")?.get("details")?.as_array()?;
    for detail in details {
        if let Some(code) = detail.get("errorCode").and_then(Value::as_str) {
            return Some(code.to_string());
        }
    }
    None
}

#[derive(Deserialize, Debug)]
struct Token {
    access_token: String,
    #[serde(
        deserialize_with = "deserialize_expires_in",
        rename(deserialize = "expires_in")
    )]
    expires_at: Option<DateTime<Utc>>,
}

impl Token {
    fn has_expired(&self) -> bool {
        self.expires_at
            .map(|expiration_time| expiration_time - Duration::seconds(30) <= Utc::now())
            .unwrap_or(false)
    }

    fn as_str(&self) -> &str {
        &self.access_token
    }
}

fn deserialize_expires_in<'de, D>(deserializer: D) -> Result<Option<DateTime<Utc>>, D::Error>
where
    D: Deserializer<'de>,
{
    let s: Option<i64> = Deserialize::deserialize(deserializer)?;
    Ok(s.map(|seconds_from_now| Utc::now() + Duration::seconds(seconds_from_now)))
}

pub(crate) fn build_fcm_message(
    device_token: &str,
    title: &str,
    message: &str,
    data: &impl Serialize,
    android_tag: Option<&str>,
) -> Value {
    let mut android_notification = serde_json::json!({
        "channel_id": ANDROID_NOTIFICATION_CHANNEL_ID,
        "sound": "default",
        "notification_priority": "PRIORITY_HIGH",
        "visibility": "PUBLIC",
        "default_vibrate_timings": true,
        "default_light_settings": true,
    });
    if let Some(tag) = android_tag.map(str::trim).filter(|tag| !tag.is_empty()) {
        android_notification["tag"] = Value::String(tag.to_string());
    }

    serde_json::json!({
        "message": {
            "notification": {
                "title": title,
                "body": message,
            },
            "data": data,
            "token": device_token,
            "android": {
                "priority": "HIGH",
                "notification": android_notification,
            },
            "apns": {
                "headers": {
                    "apns-priority": "10",
                },
                "payload": {
                    "aps": {
                        "sound": "default",
                    }
                }
            }
        }
    })
}

pub struct FcmClient {
    client: Client,
    credentials: ApplicationCredentials,
    token: Mutex<Option<Token>>,
}

impl FcmClient {
    pub fn new(mut credentials: ApplicationCredentials) -> Self {
        if credentials.token_uri.trim().is_empty() {
            credentials.token_uri = DEFAULT_TOKEN_URI.to_string();
        }
        Self {
            client: Client::new(),
            credentials,
            token: Default::default(),
        }
    }

    pub fn credentials(&self) -> &ApplicationCredentials {
        &self.credentials
    }

    pub fn is_configured(&self) -> bool {
        !self.credentials.project_id.trim().is_empty()
            && !self.credentials.private_key.trim().is_empty()
            && !self.credentials.client_email.trim().is_empty()
            && !self.credentials.token_uri.trim().is_empty()
    }

    async fn refresh_token(&self) -> Result<Token> {
        let signer = JwtSigner::new(&self.credentials.private_key)?;
        let claims = Claims::new(&self.credentials, SCOPES, None);
        let signed = signer.sign_claims(&claims)?;
        let resp = self
            .client
            .post(&self.credentials.token_uri)
            .form(&[("grant_type", GRANT_TYPE), ("assertion", signed.as_str())])
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(FcmError::OAuthError { status, body }.into());
        }
        let token = resp.json::<Token>().await?;
        Ok(token)
    }

    pub async fn send(
        &self,
        device_token: &str,
        title: &str,
        message: &str,
        data: &impl Serialize,
    ) -> Result<()> {
        self.send_with_tag(device_token, title, message, data, None)
            .await
    }

    pub async fn send_with_tag(
        &self,
        device_token: &str,
        title: &str,
        message: &str,
        data: &impl Serialize,
        android_tag: Option<&str>,
    ) -> Result<()> {
        if !self.is_configured() {
            return Err(FcmError::NotConfigured.into());
        }

        let token = loop {
            let mut token = self.token.lock().await;
            match &*token {
                Some(token) if !token.has_expired() => break token.as_str().to_string(),
                _ => *token = Some(self.refresh_token().await?),
            }
        };

        let url = format!(
            "https://fcm.googleapis.com/v1/projects/{}/messages:send",
            self.credentials.project_id
        );

        let payload = build_fcm_message(device_token, title, message, data, android_tag);

        let resp = self
            .client
            .post(url)
            .bearer_auth(token)
            .json(&payload)
            .send()
            .await?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            let error_code = extract_fcm_error_code(&body);
            return Err(FcmError::ApiError {
                status,
                error_code,
                body,
            }
            .into());
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn test_build_fcm_v1_payload_schema() {
        let payload = build_fcm_message(
            "test-token",
            "Alice",
            "Hello lockscreen",
            &json!({
                "vocechat_server_id": "srv1",
                "vocechat_from_uid": "2",
                "vocechat_to_uid": "1",
                "vocechat_mid": "42",
            }),
            Some("vocechat_msg_42"),
        );

        let message = &payload["message"];
        assert_eq!(message["token"], "test-token");
        assert_eq!(message["notification"]["title"], "Alice");
        assert_eq!(message["notification"]["body"], "Hello lockscreen");
        // FCM HTTP v1 forbids "sound" directly under message.notification.
        assert!(message["notification"].get("sound").is_none());

        assert_eq!(message["android"]["priority"], "HIGH");
        assert_eq!(
            message["android"]["notification"]["channel_id"],
            ANDROID_NOTIFICATION_CHANNEL_ID
        );
        assert_eq!(message["android"]["notification"]["tag"], "vocechat_msg_42");
        assert_eq!(message["android"]["notification"]["sound"], "default");
        assert_eq!(
            message["android"]["notification"]["notification_priority"],
            "PRIORITY_HIGH"
        );
        assert_eq!(message["android"]["notification"]["visibility"], "PUBLIC");
        assert_eq!(
            message["android"]["notification"]["default_vibrate_timings"],
            true
        );
        assert_eq!(
            message["android"]["notification"]["default_light_settings"],
            true
        );

        assert_eq!(message["apns"]["headers"]["apns-priority"], "10");
        assert_eq!(message["apns"]["payload"]["aps"]["sound"], "default");

        let untagged = build_fcm_message("test-token", "Alice", "Hi", &json!({}), None);
        assert!(untagged["message"]["android"]["notification"]
            .get("tag")
            .is_none());
    }

    #[test]
    fn test_fcm_error_invalid_token_classification() {
        let unregistered_body = r#"{
            "error": {
                "code": 404,
                "message": "Requested entity was not found.",
                "status": "NOT_FOUND",
                "details": [{
                    "@type": "type.googleapis.com/google.firebase.fcm.v1.FcmError",
                    "errorCode": "UNREGISTERED"
                }]
            }
        }"#;
        let err = FcmError::ApiError {
            status: StatusCode::NOT_FOUND,
            error_code: extract_fcm_error_code(unregistered_body),
            body: unregistered_body.to_string(),
        };
        assert!(err.is_invalid_token());

        let invalid_token_body = r#"{
            "error": {
                "code": 400,
                "message": "The registration token is not a valid FCM registration token",
                "status": "INVALID_ARGUMENT"
            }
        }"#;
        let err = FcmError::ApiError {
            status: StatusCode::BAD_REQUEST,
            error_code: extract_fcm_error_code(invalid_token_body),
            body: invalid_token_body.to_string(),
        };
        assert!(err.is_invalid_token());

        let payload_err_body = r#"{
            "error": {
                "code": 400,
                "message": "Invalid JSON payload received. Unknown name \"sound\"",
                "status": "INVALID_ARGUMENT"
            }
        }"#;
        let err = FcmError::ApiError {
            status: StatusCode::BAD_REQUEST,
            error_code: extract_fcm_error_code(payload_err_body),
            body: payload_err_body.to_string(),
        };
        assert!(!err.is_invalid_token());

        let mismatch_err = FcmError::ApiError {
            status: StatusCode::FORBIDDEN,
            error_code: Some("SENDER_ID_MISMATCH".to_string()),
            body: "sender id mismatch".to_string(),
        };
        assert!(!mismatch_err.is_invalid_token());
    }

    #[test]
    fn test_is_configured_and_default_token_uri() {
        let empty = FcmClient::new(ApplicationCredentials::default());
        assert!(!empty.is_configured());
        assert_eq!(empty.credentials().token_uri, DEFAULT_TOKEN_URI);

        let configured = FcmClient::new(ApplicationCredentials {
            project_id: "proj".to_string(),
            private_key: "key".to_string(),
            client_email: "sa@proj.iam.gserviceaccount.com".to_string(),
            token_uri: String::new(),
        });
        assert!(configured.is_configured());
        assert_eq!(configured.credentials().token_uri, DEFAULT_TOKEN_URI);
    }

    #[tokio::test]
    #[ignore = "requires live Firebase service account and device token"]
    async fn test_send() {
        let credentials = ApplicationCredentials {
            project_id: "Your project".to_string(),
            private_key: "Your key".to_string(),
            client_email: "Your client email".to_string(),
            token_uri: "https://oauth2.googleapis.com/token".to_string(),
        };

        let client = FcmClient::new(credentials);
        let device_token = "Your client token";
        client
            .send(
                device_token,
                "title",
                "hello!",
                &json!({
                    "vocechat_server_id": "your server id",
                    "vocechat_from_uid": "123",
                    "vocechat_to_uid": "123123",
                }),
            )
            .await
            .unwrap();
    }
}
