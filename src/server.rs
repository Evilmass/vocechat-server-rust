use std::{collections::HashSet, path::Path, sync::Arc};

use anyhow::Result;
use itertools::Itertools;
use poem::{
    middleware::{Cors, TokioMetrics, Tracing},
    Endpoint, EndpointExt, Route,
};
use rc_msgdb::MsgDb;
use sqlx::migrate::{MigrateDatabase, Migrator};
use tokio::sync::{broadcast, mpsc, RwLock};

use crate::{
    api,
    api::{
        get_merged_message, AgoraConfig, CommonConfig, FcmConfig, FrontendUrlConfig, LoginConfig,
        OrganizationConfig, SmtpConfig,
    },
    config::{KeyConfig, TemplateConfig},
    create_user::{CreateUser, CreateUserBy},
    state::{
        forward_chat_messages_to_webhook, BroadcastEvent, Cache, DynamicConfigEntry, Template,
        Templates,
    },
    Config, SqlitePool, State,
};

pub static MIGRATOR: Migrator = {
    let mut migrator = sqlx::migrate!();
    migrator.ignore_missing = true;
    migrator
};
const EVENT_CHANNEL_CAPACITY: usize = 4096;
const DEFAULT_REGISTER_BY_EMAIL_TEMPLATE: &str =
    include_str!("templates/register_by_email.html");
const DEFAULT_LOGIN_BY_EMAIL_TEMPLATE: &str =
    include_str!("templates/login_by_email.html");

pub async fn run_migrations(db_pool: &SqlitePool) -> Result<()> {
    MIGRATOR.run(db_pool).await?;

    let known_versions: HashSet<i64> = MIGRATOR.iter().map(|m| m.version).collect();
    let applied: Vec<(i64, String)> = sqlx::query_as(
        "select version, description from _sqlx_migrations order by version asc",
    )
    .fetch_all(db_pool)
    .await?;

    let unknown: Vec<String> = applied
        .into_iter()
        .filter(|(version, _)| !known_versions.contains(version))
        .map(|(version, description)| format!("{version} ({description})"))
        .collect();

    if !unknown.is_empty() {
        tracing::warn!(
            migrations = unknown.join(", ").as_str(),
            "found previously applied migrations missing from this build; continuing with ignore_missing enabled"
        );
    }

    Ok(())
}

pub fn create_random_str(len: usize) -> String {
    String::from_utf8(
        (0..len)
            .map(|_| fastrand::alphanumeric() as u8)
            .collect_vec(),
    )
    .unwrap()
}

pub async fn create_state(config_path: &Path, config: Arc<Config>) -> Result<State> {
    // load key config
    let mut key_config = None;
    let key_config_path = config.system.data_dir.join("key.json");
    if key_config_path.exists() {
        if let Ok(data) = std::fs::read(&key_config_path) {
            if let Ok(cfg) = serde_json::from_slice::<KeyConfig>(&data) {
                key_config = Some(cfg);
            }
        }
    }

    std::fs::create_dir_all(&config.system.data_dir).expect("create data dir");

    if key_config.is_none() {
        let cfg = KeyConfig {
            server_id: create_random_str(32),
            server_key: create_random_str(32),
            third_party_secret: create_random_str(32),
        };
        std::fs::write(&key_config_path, serde_json::to_vec(&cfg)?)?;
        key_config = Some(cfg);
    }
    let key_config = key_config.unwrap();

    std::fs::create_dir_all(config.system.tmp_dir()).expect("create tmp dir");
    std::fs::create_dir_all(config.system.db_dir()).expect("create db dir");
    std::fs::create_dir_all(config.system.msg_dir()).expect("create message dir");
    std::fs::create_dir_all(config.system.thumbnail_dir()).expect("create thumbnails dir");
    std::fs::create_dir_all(config.system.file_dir()).expect("create file dir");
    std::fs::create_dir_all(config.system.avatar_dir()).expect("create avatars dir");
    std::fs::create_dir_all(config.system.group_avatar_dir()).expect("create group avatars dir");

    // open sqlite db
    let dsn = format!("sqlite:{}", config.system.sqlite_filename().display());
    if !config.system.sqlite_filename().exists() {
        tracing::info!(dsn = dsn.as_str(), "create sqlite db.");
        sqlx::Sqlite::create_database(&dsn).await?;
    }

    tracing::info!(dsn = dsn.as_str(), "open sqlite db.");
    let db_pool = SqlitePool::connect(&dsn).await?;
    run_migrations(&db_pool).await?;

    // open message db
    tracing::info!(
        path = config.system.msg_dir().display().to_string().as_str(),
        "open message db."
    );
    let msg_db = MsgDb::open(config.system.msg_dir())?;

    let (groups, users) = futures_util::try_join!(
        State::load_groups_cache(&msg_db, &db_pool),
        State::load_users_cache(&db_pool),
    )?;

    // load templates
    let templates = Templates {
        register_by_email: load_template(
            config_path,
            config.template.register_by_email.as_ref(),
            Some(DEFAULT_REGISTER_BY_EMAIL_TEMPLATE),
        )?,
        login_by_email: load_template(
            config_path,
            config.template.login_by_email.as_ref(),
            Some(DEFAULT_LOGIN_BY_EMAIL_TEMPLATE),
        )?,
    };

    let (msg_updated_tx, msg_updated_rx) = mpsc::unbounded_channel();

    let state = State {
        key_config: Arc::new(RwLock::new(key_config)),
        config: config.clone(),
        config_path: config_path.to_owned(),
        db_pool,
        msg_db: Arc::new(msg_db),
        cache: Arc::new(RwLock::new(Cache {
            dynamic_config: Default::default(),
            groups,
            users,
            codes: Default::default(),
        })),
        event_sender: Arc::new(broadcast::channel(EVENT_CHANNEL_CAPACITY).0),
        templates: Arc::new(templates),
        pending_oidc: Default::default(),
        msg_updated_channel: Arc::new(msg_updated_tx),
        invalid_device_tokens: Default::default(),
        send_msg_lock: Default::default(),
    };

    // load dynamic config
    state
        .initialize_dynamic_config::<OrganizationConfig>()
        .await?;
    state.initialize_dynamic_config::<CommonConfig>().await?;
    state
        .initialize_dynamic_config::<FrontendUrlConfig>()
        .await?;
    state.initialize_dynamic_config::<SmtpConfig>().await?;
    state
        .initialize_dynamic_config_with::<FcmConfig, _>(|| DynamicConfigEntry {
            enabled: true,
            config: FcmConfig {
                use_official: true,
                ..Default::default()
            },
        })
        .await?;
    if let Some(fcm_client) = state.get_dynamic_config_instance::<FcmConfig>().await {
        if fcm_client.is_configured() {
            tracing::info!(
                project_id = fcm_client.credentials().project_id.as_str(),
                "FCM push notifications enabled"
            );
        } else {
            tracing::warn!(
                "FCM is enabled in dynamic config, but Firebase credentials are empty"
            );
        }
    } else if !state.config.offical_fcm_config.project_id.trim().is_empty()
        && !state.config.offical_fcm_config.private_key.trim().is_empty()
        && !state.config.offical_fcm_config.client_email.trim().is_empty()
    {
        tracing::warn!(
            project_id = state.config.offical_fcm_config.project_id.as_str(),
            "FCM is disabled in database config (enabled=0), so VOCECHAT_FCM_* environment credentials are inactive; enable Firebase in admin settings to send FCM push notifications"
        );
    } else {
        tracing::info!("FCM push notifications disabled");
    }
    state.initialize_dynamic_config::<AgoraConfig>().await?;
    state.initialize_dynamic_config::<LoginConfig>().await?;

    // create users
    for user in &config.users {
        let create_user = CreateUser::new(
            &user.name,
            CreateUserBy::Password {
                email: &user.email,
                password: &user.password,
            },
            false,
        )
        .gender(user.gender)
        .set_admin(user.is_admin)
        .language(&user.language);
        let _ = state.create_user(create_user).await;
    }

    tokio::spawn(process_msg_updated(state.clone(), msg_updated_rx));
    tokio::spawn(forward_chat_messages_to_webhook(state.clone()));
    Ok(state)
}

async fn process_msg_updated(state: State, mut rx: mpsc::UnboundedReceiver<i64>) {
    while let Some(mid) = rx.recv().await {
        // process pinned messages
        if let Ok(merged_msg) = get_merged_message(&state.msg_db, mid) {
            let mut cache = state.cache.write().await;
            let Cache { groups, users, .. } = &mut *cache;

            for (gid, group) in groups {
                if let Some((idx, pinned_msg)) = group
                    .pinned_messages
                    .iter_mut()
                    .enumerate()
                    .find(|(_, pinned_msg)| pinned_msg.mid == mid)
                {
                    let targets = if group.ty.is_public() {
                        users.iter().map(|(uid, _)| *uid).collect()
                    } else {
                        group.members.clone()
                    };

                    match merged_msg {
                        Some(merged_msg) => {
                            // pinned message updated

                            // update cache
                            pinned_msg.content = merged_msg.content;

                            // broadcast
                            let _ = state.event_sender.send(Arc::new(
                                BroadcastEvent::PinnedMessageUpdated {
                                    targets,
                                    gid: *gid,
                                    mid,
                                    msg: Some(pinned_msg.clone()),
                                },
                            ));
                        }
                        None => {
                            // pinned message deleted

                            // update cache
                            group.pinned_messages.remove(idx);

                            // update database
                            if let Err(err) =
                                sqlx::query("delete from pinned_message where gid = ? and mid = ?")
                                    .bind(gid)
                                    .bind(mid)
                                    .execute(&state.db_pool)
                                    .await
                            {
                                tracing::error!(
                                    gid = gid,
                                    mid = mid,
                                    error = %err,
                                    "failed to delete pinned message"
                                );
                            }

                            // broadcast
                            let _ = state.event_sender.send(Arc::new(
                                BroadcastEvent::PinnedMessageUpdated {
                                    targets,
                                    gid: *gid,
                                    mid,
                                    msg: None,
                                },
                            ));
                        }
                    }
                    break;
                }
            }
        }
    }
}

pub fn load_template(
    config_path: &Path,
    template_cfg: Option<&TemplateConfig>,
    embedded_fallback: Option<&str>,
) -> Result<Option<Template>> {
    match template_cfg {
        Some(cfg) => {
            let file = config_path.join(&cfg.file);
            tracing::info!(path = %file.display(), "load template");

            let parser = liquid::ParserBuilder::with_stdlib().build().unwrap();
            let template = match std::fs::read_to_string(&file) {
                Ok(content) => parser.parse(&content)?,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    if let Some(fallback) = embedded_fallback {
                        tracing::warn!(
                            path = %file.display(),
                            "template file not found on disk; falling back to embedded default template"
                        );
                        parser.parse(fallback)?
                    } else {
                        return Err(err.into());
                    }
                }
                Err(err) => return Err(err.into()),
            };
            Ok(Some(Template {
                subject: cfg.subject.clone(),
                template,
            }))
        }
        None => Ok(None),
    }
}

pub async fn create_endpoint(state: State) -> impl Endpoint {
    let mut api_service = state.config.network.domain.iter().fold(
        api::create_api_service().server("http://localhost:3000/api"),
        |acc, domain| acc.server(format!("https://{}/api", domain)),
    );
    let frontend_url = state
        .get_dynamic_config_instance::<FrontendUrlConfig>()
        .await
        .and_then(|config| config.url.clone())
        .or_else(|| {
            if !state.config.network.frontend_url.is_empty() {
                Some(state.config.network.frontend_url.clone())
            } else {
                None
            }
        });
    if let Some(frontend_url) = frontend_url {
        api_service = api_service.server(if frontend_url.ends_with('/') {
            format!("{}api", frontend_url)
        } else {
            format!("{}/api", frontend_url)
        });
    };

    let metrics = TokioMetrics::new();

    Route::new()
        .nest(
            "/",
            poem::endpoint::StaticFilesEndpoint::new(state.config.system.wwwroot_dir())
                .index_file("index.html"),
        )
        .at("/health", poem::endpoint::make_sync(|_| ()))
        .at("/metrics", metrics.exporter())
        .nest("/api/doc", api_service.swagger_ui())
        .nest("/api/doc2", api_service.rapidoc())
        .nest("/api/swagger", api_service.swagger_ui())
        .nest("/api/doc3", api_service.redoc())
        .nest("/api/spec", api_service.spec_endpoint())
        .nest("/api", api_service)
        .with(Tracing)
        .with(Cors::new().allow_credentials(true))
        .with(metrics)
        .inspect_err(|err: &sqlx::Error| {
            tracing::error!(error = %err, "sqlite error");
        })
        .data(state)
}

#[cfg(test)]
mod tests {
    use poem::{
        listener::{Acceptor, Listener, TcpListener},
        Server,
    };
    use reqwest::{Certificate, StatusCode};

    use super::*;
    use crate::{
        config::{NetworkConfig, SystemConfig, TlsConfig},
        self_signed::create_self_signed_config,
    };

    #[tokio::test]
    async fn test_tls_server() {
        let tempdir = tempfile::TempDir::new().unwrap();
        let config = Config {
            system: SystemConfig {
                data_dir: tempdir.path().to_path_buf(),
                token_expiry_seconds: 60 * 60,
                refresh_token_expiry_seconds: 60 * 60,
                magic_token_expiry_seconds: 60 * 15,
                upload_avatar_limit: 1024 * 1024,
                send_image_limit: 1024 * 1024,
                upload_timeout_seconds: 300,
                file_expiry_days: 30 * 3,
                max_favorite_archives: 100,
            },
            network: NetworkConfig {
                domain: Vec::new(),
                bind: "127.0.0.1:0".to_string(),
                tls: Some(TlsConfig::SelfSigned),
                frontend_url: "https://127.0.0.1:3000".to_string(),
            },
            template: Default::default(),
            users: vec![],
            webclient_url: None,
            offical_fcm_config: Default::default(),
        };
        let state = create_state(tempdir.path(), Arc::new(config))
            .await
            .unwrap();
        let ep = create_endpoint(state).await;
        let acceptor = TcpListener::bind("127.0.0.1:0")
            .rustls(create_self_signed_config())
            .into_acceptor()
            .await
            .unwrap();
        let addr = acceptor.local_addr().remove(0);
        tokio::spawn(async move {
            Server::new_with_acceptor(acceptor).run(ep).await.unwrap();
        });
        let port = addr.as_socket_addr().unwrap().port();

        let client = reqwest::Client::builder()
            .use_rustls_tls()
            .add_root_certificate(Certificate::from_pem(include_bytes!("../cert/ca.crt")).unwrap())
            .danger_accept_invalid_certs(true)
            .no_proxy()
            .build()
            .unwrap();
        let url = format!("https://localhost:{}/health", port);
        let resp = client.get(url).send().await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_run_migrations_ignores_newer_applied_migrations() {
        let tempdir = tempfile::TempDir::new().unwrap();
        let db_dir = tempdir.path().join("db");
        std::fs::create_dir_all(&db_dir).unwrap();
        let dsn = format!("sqlite:{}", db_dir.join("db.sqlite").display());
        sqlx::Sqlite::create_database(&dsn).await.unwrap();
        let db_pool = SqlitePool::connect(&dsn).await.unwrap();

        run_migrations(&db_pool).await.unwrap();

        sqlx::query(
            "insert into _sqlx_migrations (version, description, success, checksum, execution_time) values (?, ?, 1, ?, 1)",
        )
        .bind(20230330074234_i64)
        .bind("newer upstream migration")
        .bind(&[0_u8][..])
        .execute(&db_pool)
        .await
        .unwrap();

        // Re-running migrations should succeed and preserve the newer migration record.
        run_migrations(&db_pool).await.unwrap();

        let (count,): (i64,) = sqlx::query_as(
            "select count(*) from _sqlx_migrations where version = ?",
        )
        .bind(20230330074234_i64)
        .fetch_one(&db_pool)
        .await
        .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn test_load_template_falls_back_to_embedded_when_missing() {
        let tempdir = tempfile::TempDir::new().unwrap();
        let cfg = TemplateConfig {
            subject: "Register code".to_string(),
            file: "templates/register_by_email.html".to_string(),
        };

        // Missing file on disk falls back cleanly to embedded template
        let tpl = load_template(
            tempdir.path(),
            Some(&cfg),
            Some(DEFAULT_REGISTER_BY_EMAIL_TEMPLATE),
        )
        .unwrap()
        .unwrap();
        let rendered = tpl
            .template
            .render(&liquid::object!({
                "url": "http://192.168.31.131:3009",
                "email": "test@example.com",
                "gid": "",
                "magic_token": "tok123",
            }))
            .unwrap();
        assert!(rendered.contains("tok123"));

        // Existing custom file on disk takes precedence over embedded fallback
        let custom_dir = tempdir.path().join("templates");
        std::fs::create_dir_all(&custom_dir).unwrap();
        std::fs::write(
            custom_dir.join("register_by_email.html"),
            "custom:{{ magic_token }}",
        )
        .unwrap();
        let custom_tpl = load_template(
            tempdir.path(),
            Some(&cfg),
            Some(DEFAULT_REGISTER_BY_EMAIL_TEMPLATE),
        )
        .unwrap()
        .unwrap();
        let rendered_custom = custom_tpl
            .template
            .render(&liquid::object!({ "magic_token": "tok999" }))
            .unwrap();
        assert_eq!(rendered_custom, "custom:tok999");
    }
}
