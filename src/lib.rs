#![forbid(unsafe_code)]

pub mod background;
pub mod companion_bundle;
pub mod companion_install;
pub mod companion_location;
pub mod delivery;
pub mod github;
pub mod gnome;
pub mod install_link;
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

// Error injection is available only in unit-test builds. It cannot be
// enabled by environment variables or arguments to the production binary.
#[cfg(test)]
mod faults {
    use std::cell::Cell;
    use std::io;

    thread_local! {
        static NEXT: Cell<Option<&'static str>> = const { Cell::new(None) };
    }

    pub fn arm(point: &'static str) {
        NEXT.with(|next| next.set(Some(point)));
    }

    pub fn hit(point: &str) -> io::Result<()> {
        NEXT.with(|next| {
            if next.get() == Some(point) {
                next.set(None);
                Err(io::Error::other("injected transaction I/O error"))
            } else {
                Ok(())
            }
        })
    }

    pub fn consumed() -> bool {
        NEXT.with(|next| next.get().is_none())
    }
}
