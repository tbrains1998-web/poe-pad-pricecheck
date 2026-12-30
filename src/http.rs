//! Shared blocking HTTP GET (v1: foundation, finished; v2 owner: icons). Trade POST lives in trade.rs.

use crate::types::{AppError, Result};
use std::time::Duration;

/// Generic UA only (no contact details, privacy rule).
pub const USER_AGENT: &str = "poe-pad-pricecheck/0.1 (personal tool)";

/// One agent config for everything: 10 s timeout, non-2xx statuses come back as responses (not errors).
pub fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .http_status_as_error(false)
        .user_agent(USER_AGENT)
        .build()
        .into()
}

/// GET `url`, return body text. 404 -> NotFound, other non-2xx -> Http.
pub fn get(url: &str) -> Result<String> {
    let mut resp = agent().get(url).header("Accept", "application/json").call()?;
    let status = resp.status().as_u16();
    match status {
        200..=299 => Ok(resp.body_mut().with_config().limit(32 * 1024 * 1024).read_to_string()?),
        404 => Err(AppError::NotFound(url.to_string())),
        _ => Err(AppError::Http { status, url: url.to_string() }),
    }
}

/// v2 (owner: icons): GET `url` as bytes (icons), same agent / UA, size cap 2 MB. 404 -> NotFound, other non-2xx -> Http.
pub fn get_bytes(url: &str) -> Result<Vec<u8>> {
    let mut resp = agent().get(url).header("Accept", "image/png,image/*").call()?;
    let status = resp.status().as_u16();
    match status {
        200..=299 => Ok(resp.body_mut().with_config().limit(2 * 1024 * 1024).read_to_vec()?),
        404 => Err(AppError::NotFound(url.to_string())),
        _ => Err(AppError::Http { status, url: url.to_string() }),
    }
}
