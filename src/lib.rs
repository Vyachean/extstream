#![forbid(unsafe_code)]

pub mod github;
pub mod gnome;
pub mod package;
pub mod prepare;
pub mod source;
pub mod state;
pub mod transaction;

use std::time::Duration;
use ureq::tls::{RootCerts, TlsConfig};

pub(crate) fn https_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .tls_config(
            TlsConfig::builder()
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .new_agent()
}
