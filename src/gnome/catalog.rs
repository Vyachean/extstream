//! Exact UUID queries against the official GNOME extension catalog.

use std::fmt;

use serde::Deserialize;

use crate::source::ExtensionUuid;

const CATALOG: &str = "https://extensions.gnome.org/api/v1/extensions";
const MAX_RESPONSE: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogStatus {
    Listed,
    NotFound,
}

#[derive(Debug)]
pub struct CatalogError;

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Cannot establish official GNOME catalog status")
    }
}

impl std::error::Error for CatalogError {}

#[derive(Deserialize)]
struct Extension {
    uuid: ExtensionUuid,
}

#[derive(Deserialize)]
struct NotFound {
    detail: String,
}

/// The API's exact UUID endpoint uses the full extension queryset in the
/// reviewed upstream implementation. A 404 is still a point-in-time result,
/// not proof that an extension cannot become listed later.
pub fn catalog_status(uuid: &ExtensionUuid) -> Result<CatalogStatus, CatalogError> {
    let url = format!("{CATALOG}/{uuid}/");
    let mut response = crate::https_agent()
        .get(url)
        .header("Accept", "application/json")
        .header("Accept-Language", "en")
        .header(
            "User-Agent",
            concat!("extstream/", env!("CARGO_PKG_VERSION")),
        )
        .call()
        .map_err(|_| CatalogError)?;
    let code = response.status().as_u16();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .ok_or(CatalogError)?;
    if !matches!(code, 200 | 404)
        || content_type.split(';').next().map(str::trim) != Some("application/json")
    {
        return Err(CatalogError);
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE)
        .read_to_vec()
        .map_err(|_| CatalogError)?;
    classify(uuid, code, &body)
}

fn classify(uuid: &ExtensionUuid, code: u16, body: &[u8]) -> Result<CatalogStatus, CatalogError> {
    match code {
        200 => {
            let extension: Extension = serde_json::from_slice(body).map_err(|_| CatalogError)?;
            if extension.uuid != *uuid {
                return Err(CatalogError);
            }
            Ok(CatalogStatus::Listed)
        }
        404 => {
            let missing: NotFound = serde_json::from_slice(body).map_err(|_| CatalogError)?;
            if missing.detail != "Not found."
                && missing.detail != "No Extension matches the given query."
            {
                return Err(CatalogError);
            }
            Ok(CatalogStatus::NotFound)
        }
        _ => Err(CatalogError),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_requires_exact_uuid_and_recognizable_absence() {
        let uuid = "test@example.org".parse().unwrap();
        assert_eq!(
            classify(&uuid, 200, br#"{"uuid":"test@example.org"}"#).unwrap(),
            CatalogStatus::Listed
        );
        assert_eq!(
            classify(&uuid, 404, br#"{"detail":"Not found."}"#).unwrap(),
            CatalogStatus::NotFound
        );
        assert!(classify(&uuid, 200, br#"{"uuid":"other@example.org"}"#).is_err());
        assert!(classify(&uuid, 404, b"<html>Not found</html>").is_err());
        assert!(classify(&uuid, 404, br#"{"detail":"proxy unavailable"}"#).is_err());
        assert!(classify(&uuid, 503, br#"{"detail":"Not found."}"#).is_err());
    }
}
