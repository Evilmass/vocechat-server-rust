use std::ops::Deref;

use anyhow::Result;
use chrono::Utc;
use once_cell::sync::Lazy;
use poem::Request;
use tokio::sync::Mutex;
use vc_license::License;

use crate::state::State;

pub static VOCE_LICENSE_DEFAULT: &str = "333RgyjbHG5BoTXJaHDwAwcqZD1FZo24LKyByKvM4EgRGoyZFfrDhVgNVu9PFSaUoT6funBzzHWxNJRTcXfUEhx16WoSng9hukM51nmsA6EF5bNA76UDdjxyTRqp3EdpcWZhs58oiuwun1CF5HMYGT54pD9xb35u3Aq15iHqCkWBcoU4DHJRtg9HPVqGskbmwSAYbpfgWZE9NQMxt4RZxB8arik1CCUyAxpW8tKPLdt1JzeJi1KcWXn8Vmm8Nzb7hFfpjVb8yeAGc2QXyGLkGq92BgRdA6iPpc4HZQkfDFZ69xP2YFiH5fZbmAFAX2UGYKPkFQU5jQodVTtqZXxexczPCNtZQY2K5cdLcnQEoVjSKQ3cp2m15Twyus9JFbS3dm22aeX3ZBu2unXoV6mDwDndTJ3tBU6FxVyg3zckAHj5Kh2yfAcVdqnaU3JQAZcFsQVHw319qbUywm2PenD1jnSBAtuy6N6oqzXj9n8yQFrqJLFKCg8VaVhke9fUCKGYey4iVgQsHLHK6CMcjYMGWfB3tatPn44wGNpegdm9i4vEo3729HQBu6Ba4MCrNkkX8o244WehVHSaage6UVdMQMd8uh3QBEJJQTd3Vchz9Z4W4389iW5iA2pyzXTGmKEh8NiqUQZJgoE3HZysdaHpahxbCs2ihU7M9da5DtJMxjic7fKNtTinSomQ9E8TS5mBBGJsSYsAb94kpRrT9wxmH5Am81WWaY3UWR68Kxb4DHHtU7MA1ptJuQNCuBMBGeG7tj5f3TmsxB7FR4Mh4Fz";

pub const VOCE_LICENSE_PUBLIC_KEY_PEM: &str = r#"-----BEGIN RSA PUBLIC KEY-----
MIIBCgKCAQEApqGLPAiVzx42qRkjDGqCT4+BrS3BReJA7UAXQt3YNfw2HIB+CJSD
F22KnpqmnsaLWmxrUP1Q+ttb+fZhMZ569s5ZLs9h6pq2oTBK8kBUKz127rpwHSpG
VnuGbkPB4NUcTOYiDTLT7iD9NSN38Cr1ITTD3+4EiSiCuf9aUpggfo06fqF69ebD
C0pPSTRvIDgKrJiku93c3d1uDq1DWfYKu3GP23ie5+3WwQcsd/XG/0xyMk1hfVQJ
qTf5Z2rVdmhVGt0XjV6cmaVshJOxGeoAubPLJX4G4DLTvXKGy/WlQlQTqIBz8xUB
dnwtOymXGQpaS/Vfo0q1kGzZoXsCx3v7BQIDAQAB
-----END RSA PUBLIC KEY-----"#;

// pub static mut g_license: Lazy<License> = Lazy::new(||License::default());
pub static G_LICENSE: Lazy<Mutex<License>> = Lazy::new(|| Mutex::new(License::default()));
static G_LICENSE_BS58: Lazy<Mutex<String>> = Lazy::new(|| Mutex::new(String::new()));

fn extract_domain_from_url(value: &str) -> Option<String> {
    let u = url::Url::parse(value.trim()).ok()?;
    u.domain()
        .map(|v| v.to_string())
        .or_else(|| u.host().map(|v| v.to_string()))
}

/// inline always, Increase the difficulty of disassembly
#[inline(always)]
pub fn get_referer_domain(req: &Request) -> Option<String> {
    req.header("Referer")
        .and_then(extract_domain_from_url)
        .or_else(|| req.header("Origin").and_then(extract_domain_from_url))
}

fn default_license() -> Result<(License, String)> {
    let base58 = VOCE_LICENSE_DEFAULT.to_string();
    let license = License::from_string(base58.clone())?;
    Ok((license, base58))
}

pub(crate) fn resolve_startup_license(raw: &str) -> Result<(License, String, Option<&'static str>)> {
    let trimmed = raw.trim();
    match License::from_string(trimmed.to_string()) {
        Ok(license) => {
            if vc_license::rsa_check_license(&license, VOCE_LICENSE_PUBLIC_KEY_PEM).is_ok() {
                Ok((license, trimmed.to_string(), None))
            } else {
                let (fallback, base58) = default_license()?;
                Ok((
                    fallback,
                    base58,
                    Some("existing license signature is incompatible with this build"),
                ))
            }
        }
        Err(_) => {
            let (fallback, base58) = default_license()?;
            Ok((
                fallback,
                base58,
                Some("existing license format could not be parsed by this build"),
            ))
        }
    }
}

async fn set_active_license(license: License, base58: String) {
    let mut guard = G_LICENSE.lock().await;
    guard.created_at = license.created_at;
    guard.expired_at = license.expired_at;
    guard.user_limit = license.user_limit;
    guard.domains = license.domains;
    guard.sign = license.sign;
    drop(guard);

    *G_LICENSE_BS58.lock().await = base58;
}

pub async fn get_active_license() -> (License, String, bool) {
    let guard = G_LICENSE.lock().await;
    let license = License {
        domains: guard.domains.clone(),
        user_limit: guard.user_limit,
        created_at: guard.created_at,
        expired_at: guard.expired_at,
        sign: guard.sign.clone(),
    };
    drop(guard);

    let sign_is_ok = vc_license::rsa_check_license(&license, VOCE_LICENSE_PUBLIC_KEY_PEM).is_ok();
    let stored_bs58 = G_LICENSE_BS58.lock().await.clone();
    let base58 = if stored_bs58.is_empty() {
        license.to_string()
    } else {
        stored_bs58
    };
    (license, base58, sign_is_ok)
}

pub async fn load_license(state: &State) -> Result<()> {
    let mut license_path = state.config.system.data_dir.clone();
    license_path.push("license");
    if !license_path.exists() {
        tokio::fs::write(&license_path, VOCE_LICENSE_DEFAULT).await?;
    }
    let license_bs58 = tokio::fs::read_to_string(&license_path).await?;
    let (license, active_bs58, fallback_reason) = resolve_startup_license(&license_bs58)?;
    if let Some(reason) = fallback_reason {
        tracing::warn!(
            path = %license_path.display(),
            reason,
            "falling back to built-in default license in memory; original license file left untouched on disk"
        );
    }

    set_active_license(license, active_bs58).await;

    Ok(())
}

pub async fn update_license(state: &State, new_license: &str) -> Result<()> {
    let trimmed = new_license.trim();
    let license = vc_license::License::from_string(trimmed.to_string())?;
    let mut license_path = state.config.system.data_dir.clone();
    license_path.push("license");
    std::fs::write(license_path, trimmed.as_bytes())?;

    set_active_license(license, trimmed.to_string()).await;

    Ok(())
}

/// inline always, Increase the difficulty of disassembly
#[inline(always)]
pub async fn check_license(state: &State, req: &Request) -> Result<()> {
    if cfg!(test) && req.header("Referer").is_none() && req.header("Origin").is_none() {
        return Ok(());
    }
    let domain = get_referer_domain(req)
        .ok_or_else(|| anyhow::anyhow!("License error: Referer is empty."))?;
    let license_guard = G_LICENSE.lock().await;
    let license = license_guard.deref();
    if domain == "localhost" {
        return Ok(());
    }
    if !license.domains.contains(&domain) && !license.domains.contains(&"*".to_string()) {
        return Err(anyhow::anyhow!("License error: Domain incorrect."));
    }
    if license.expired_at < Utc::now() {
        return Err(anyhow::anyhow!("License error: Expired."));
    }
    if vc_license::rsa_check_license(license, VOCE_LICENSE_PUBLIC_KEY_PEM).is_err() {
        return Err(anyhow::anyhow!("License error: Sign invalid."));
    }
    let cache = state.cache.read().await;
    if cache
        .users
        .iter()
        .filter(|(_, user)| !user.is_guest)
        .count()
        > license.user_limit as usize
    {
        return Err(anyhow::anyhow!("License error: Users reached limit."));
    }
    Ok(())
}

#[macro_export]
macro_rules! check_license_wrap {
    ($($tt: expr),*) => {
        $crate::license::check_license($($tt),*).await.map_err(|err| {
            tracing::warn!(error = %err, "license check failed");
            Error::from_string(err.to_string(), StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS)
        })?;
    }
}
pub(crate) use check_license_wrap;

#[cfg(test)]
mod tests {
    use poem::Request;

    use super::*;

    #[test]
    fn test_get_referer_domain_supports_referer_and_origin_fallback() {
        let req_referer = Request::builder()
            .header("Referer", "http://192.168.31.131:3009/#/login")
            .finish();
        assert_eq!(
            get_referer_domain(&req_referer).as_deref(),
            Some("192.168.31.131")
        );

        let req_origin = Request::builder()
            .header("Origin", "http://192.168.31.131:3009")
            .finish();
        assert_eq!(
            get_referer_domain(&req_origin).as_deref(),
            Some("192.168.31.131")
        );

        let req_both = Request::builder()
            .header("Referer", "https://chat.example.com/login")
            .header("Origin", "https://other.example.com")
            .finish();
        assert_eq!(
            get_referer_domain(&req_both).as_deref(),
            Some("chat.example.com")
        );

        let req_empty = Request::builder().finish();
        assert_eq!(get_referer_domain(&req_empty), None);
    }

    #[test]
    fn test_resolve_startup_license_falls_back_on_incompatible_license() {
        let (default_lic, default_bs58, reason) =
            resolve_startup_license(&format!("  {}\n", VOCE_LICENSE_DEFAULT)).unwrap();
        assert!(reason.is_none());
        assert_eq!(default_bs58, VOCE_LICENSE_DEFAULT);
        assert_eq!(default_lic.domains, vec!["*".to_string()]);
        assert_eq!(default_lic.user_limit, 20);

        // Incompatible signature (e.g. license generated by a newer official build)
        let foreign_sig_license = "Jym9MkwzuPBfKKPkYVKJfGeGVbpx8pHeWrLM5zPNoSf3GrrwNCowRGgowUX2LULLzMpdLUcSvrHTHLpYRhKDc5JFyPVNqoKxiWfcCwGzn";
        let (fallback, bs58, reason) = resolve_startup_license(foreign_sig_license).unwrap();
        assert!(reason.is_some());
        assert_eq!(bs58, VOCE_LICENSE_DEFAULT);
        assert_eq!(fallback.domains, vec!["*".to_string()]);
        assert_eq!(fallback.user_limit, 20);

        // Unparseable format
        let (fallback2, bs58_2, reason2) = resolve_startup_license("not-a-valid-license").unwrap();
        assert!(reason2.is_some());
        assert_eq!(bs58_2, VOCE_LICENSE_DEFAULT);
        assert_eq!(fallback2.domains, vec!["*".to_string()]);
    }
}
