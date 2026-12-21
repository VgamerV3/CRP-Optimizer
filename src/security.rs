use std::io::Read;
use std::path::Path;
use std::time::Duration;

use reqwest::blocking::Client;
use reqwest::redirect::Policy;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};
use subtle::ConstantTimeEq;
use thiserror::Error;

pub const APP_USER_AGENT: &str = concat!("CRP-Optimizer/", env!("CARGO_PKG_VERSION"));

pub const CARTIER_ALLOWED_HOSTS: &[&str] = &["web.cartier-rp.com"];

pub const DOWNLOAD_ALLOWED_HOSTS: &[&str] = &[
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
    "api.adoptium.net",
    "api.modrinth.com",
    "cdn.modrinth.com",
    "meta.fabricmc.net",
    "maven.fabricmc.net",
];

pub const DRIVER_ALLOWED_HOSTS: &[&str] = &[
    "www.nvidia.com",
    "gfwsl.geforce.com",
    "us.download.nvidia.com",
    "international.download.nvidia.com",
    "uk.download.nvidia.com",
    "eu.download.nvidia.com",
    "download.nvidia.com",
    "www.amd.com",
    "drivers.amd.com",
    "downloadmirror.intel.com",
    "dsadata.intel.com",
    "www.intel.com",
];

const DRIVER_BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Debug, Error)]
pub enum SecurityError {
    #[error("URL invalid sau nesecurizat (este permis doar HTTPS pe gazde verificate).")]
    UntrustedUrl,
    #[error("Eroare de retea: nu s-a putut contacta serverul.")]
    Network,
    #[error("Verificarea integritatii (checksum) a esuat pentru fisierul descarcat.")]
    ChecksumMismatch,
    #[error("Eroare I/O locala: {0}")]
    Io(#[from] std::io::Error),
}

fn is_allowed_https_parsed_url(parsed: &reqwest::Url, allowed_hosts: &[&str]) -> bool {
    if parsed.scheme() != "https" || parsed.cannot_be_a_base() {
        return false;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.port().is_some() {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    allowed_hosts
        .iter()
        .any(|allowed| host.eq_ignore_ascii_case(allowed))
}

pub fn is_allowed_https_url(raw_url: &str, allowed_hosts: &[&str]) -> bool {
    let Ok(parsed) = reqwest::Url::parse(raw_url) else {
        return false;
    };
    is_allowed_https_parsed_url(&parsed, allowed_hosts)
}

pub fn build_strict_client(allowed_hosts: &'static [&'static str], timeout_secs: u64) -> Result<Client, SecurityError> {
    let policy = Policy::custom(move |attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("Prea multe redirectionari.");
        }
        if !is_allowed_https_parsed_url(attempt.url(), allowed_hosts) {
            return attempt.error("Redirectionare catre o gazda neautorizata blocata.");
        }
        attempt.follow()
    });

    Client::builder()
        .user_agent(APP_USER_AGENT)
        .https_only(true)
        .redirect(policy)
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|_| SecurityError::Network)
}

pub fn build_driver_client(timeout_secs: u64, browser_ua: bool) -> Result<Client, SecurityError> {
    let policy = Policy::custom(move |attempt| {
        if attempt.previous().len() >= 6 {
            return attempt.error("Prea multe redirectionari.");
        }
        if !is_allowed_https_parsed_url(attempt.url(), DRIVER_ALLOWED_HOSTS) {
            return attempt.error("Redirectionare catre o gazda neautorizata blocata.");
        }
        attempt.follow()
    });

    let ua = if browser_ua {
        DRIVER_BROWSER_UA
    } else {
        APP_USER_AGENT
    };

    Client::builder()
        .user_agent(ua)
        .https_only(true)
        .redirect(policy)
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|_| SecurityError::Network)
}

pub fn sha256_bytes(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

pub fn sha512_bytes(data: &[u8]) -> String {
    let mut hasher = Sha512::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

pub fn sha1_bytes(data: &[u8]) -> String {
    let mut hasher = Sha1::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

pub fn sha256_file(path: &Path) -> Result<String, std::io::Error> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn constant_time_hex_eq(actual_lower: &str, expected_hex: &str, expected_len: usize) -> bool {
    let expected = expected_hex.trim().to_ascii_lowercase();
    if expected.len() != expected_len || actual_lower.len() != expected_len {
        return false;
    }
    if !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    actual_lower.as_bytes().ct_eq(expected.as_bytes()).into()
}

pub fn verify_sha256_bytes(data: &[u8], expected_hex: &str) -> Result<(), SecurityError> {
    let actual = sha256_bytes(data);
    if constant_time_hex_eq(&actual, expected_hex, 64) {
        Ok(())
    } else {
        Err(SecurityError::ChecksumMismatch)
    }
}

pub fn verify_sha512_bytes(data: &[u8], expected_hex: &str) -> Result<(), SecurityError> {
    let actual = sha512_bytes(data);
    if constant_time_hex_eq(&actual, expected_hex, 128) {
        Ok(())
    } else {
        Err(SecurityError::ChecksumMismatch)
    }
}

pub fn verify_sha1_bytes(data: &[u8], expected_hex: &str) -> Result<(), SecurityError> {
    let actual = sha1_bytes(data);
    if constant_time_hex_eq(&actual, expected_hex, 40) {
        Ok(())
    } else {
        Err(SecurityError::ChecksumMismatch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_http_and_untrusted_hosts() {
        assert!(is_allowed_https_url(
            "https://web.cartier-rp.com/api/optimizer/auth/start",
            CARTIER_ALLOWED_HOSTS
        ));
        assert!(!is_allowed_https_url(
            "http://web.cartier-rp.com/api/optimizer/auth/start",
            CARTIER_ALLOWED_HOSTS
        ));
        assert!(!is_allowed_https_url(
            "https://evil.example.com/api/optimizer/auth/start",
            CARTIER_ALLOWED_HOSTS
        ));
        assert!(!is_allowed_https_url(
            "javascript:alert(1)",
            CARTIER_ALLOWED_HOSTS
        ));
        assert!(!is_allowed_https_url(
            "https://evil@web.cartier-rp.com/api/optimizer/auth/start",
            CARTIER_ALLOWED_HOSTS
        ));
        assert!(!is_allowed_https_url(
            "https://web.cartier-rp.com:8443/api/optimizer/auth/start",
            CARTIER_ALLOWED_HOSTS
        ));
    }

    #[test]
    fn checksum_verification_passes_and_fails_strictly() {
        let payload = b"cartier-rp-verified-artifact";
        let good = sha256_bytes(payload);
        assert!(verify_sha256_bytes(payload, &good).is_ok());
        assert!(verify_sha256_bytes(payload, &good.to_uppercase()).is_ok());
        assert!(verify_sha256_bytes(payload, "0000000000000000").is_err());

        let good512 = sha512_bytes(payload);
        assert!(verify_sha512_bytes(payload, &good512).is_ok());
        assert!(verify_sha512_bytes(payload, "deadbeef").is_err());
    }
}
