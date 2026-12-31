//! The wire side of one OpenCode generation: the request, its route fallback,
//! the startup retry, and the shared deadline. The parent module decides which
//! model, if any, a request names.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use color_eyre::eyre::{Result, WrapErr, eyre};
use serde::{Deserialize, Serialize};

use super::Model;
use crate::desktop::opencode_service::Service;

/// Newest one-shot generation route first; older OpenCode V2 builds only serve the later name.
const GENERATE_ENDPOINTS: [&str; 2] = ["/api/experimental/generate", "/api/generate"];

#[derive(Serialize)]
pub(super) struct Request<'a> {
    pub(super) prompt: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) model: Option<&'a Model>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Response {
    Success { data: ResponseData },
    Error { message: String },
}

#[derive(Deserialize)]
pub(super) struct ResponseData {
    pub(super) text: String,
}

pub(super) fn remaining_generation_deadline(
    started: Instant,
    deadline: Duration,
) -> Result<Duration> {
    let remaining = deadline.saturating_sub(started.elapsed());
    if remaining.is_zero() {
        Err(eyre!(
            "OpenCode generation exceeded {} seconds",
            deadline.as_secs()
        ))
    } else {
        Ok(remaining)
    }
}

pub(super) fn generate_single_model(
    prompt: &str,
    model: Option<&Model>,
    started: Instant,
    deadline: Duration,
    cancelled: &AtomicBool,
    mut post: impl FnMut(&str, Duration, &AtomicBool) -> Result<Response>,
) -> Result<String> {
    let request = Request { prompt, model };
    let data = serde_json::to_string(&request)?;
    for attempt in 0..2 {
        let remaining = remaining_generation_deadline(started, deadline)?;
        match post(&data, remaining, cancelled)? {
            Response::Success { data } => return Ok(data.text),
            // OpenCode may report a reset on its upstream Go connection.
            // Retry only this stateless generation, never the caller's tool loop.
            Response::Error { message }
                if model.is_some_and(|m| m.provider == "opencode-go")
                    && message.starts_with("ECONNRESET:") =>
            {
                tracing::warn!(
                    retry = attempt == 0,
                    "OpenCode Go connection reset (ECONNRESET)"
                );
                if attempt != 0 {
                    return Err(eyre!("OpenCode Go connection reset (ECONNRESET)"));
                }
                wait_for_generation_retry(started, deadline, cancelled)?;
            }
            Response::Error { message }
                if attempt == 0 && retryable_generation_error(&message, model.is_some()) =>
            {
                tracing::warn!(%message, "OpenCode model unavailable during startup; retrying");
                wait_for_generation_retry(started, deadline, cancelled)?;
            }
            Response::Error { message } => {
                return Err(eyre!("OpenCode generation failed: {message}"));
            }
        }
    }
    unreachable!("generation loop returns on its second attempt")
}

/// Go always names a single model. Recheck the grant after service discovery
/// and before every attempt, including a retry while the provider warms up.
pub(super) fn go_request(
    service: &Service,
    prompt: &str,
    started: Instant,
    deadline: Duration,
    cancelled: &AtomicBool,
    authorized: impl Fn() -> bool,
) -> Result<String> {
    generate_single_model(
        prompt,
        Some(&super::go_model()),
        started,
        deadline,
        cancelled,
        |data, _, cancelled| {
            if !authorized() {
                return Err(eyre!("Model request authorization changed"));
            }
            let response = service.request(
                "POST",
                "/api/experimental/generate/text",
                Some(data.as_bytes()),
                None,
                remaining_generation_deadline(started, deadline)?,
                cancelled,
            )?;
            // The fallback reason reaches History and logs. Never copy a
            // provider error body (which may echo the prompt) into it.
            decode_go_reply(response.status, &response.body)
        },
    )
}

fn decode_go_reply(status: u16, body: &[u8]) -> Result<Response> {
    match serde_json::from_slice::<Response>(body) {
        Ok(reply @ Response::Success { .. }) if status == 200 => Ok(reply),
        Ok(Response::Error { message }) if retryable_generation_error(&message, true) => {
            Ok(Response::Error {
                message: "Model unavailable: OpenCode Go".into(),
            })
        }
        Ok(Response::Error { message }) if message.starts_with("ECONNRESET:") => {
            Ok(Response::Error {
                message: "ECONNRESET: OpenCode Go".into(),
            })
        }
        _ if status != 200 => Err(eyre!("OpenCode Go HTTP {status}")),
        _ => Err(eyre!("OpenCode Go returned an invalid generation response")),
    }
}

/// Posts to the newest generation route and falls back to the older name only
/// when the server reports that route missing (a 404 that isn't OpenCode's
/// own error). Every attempt shares one deadline.
pub(super) fn post_generation(
    service: &Service,
    data: &str,
    deadline: Duration,
    cancelled: &AtomicBool,
) -> Result<Response> {
    let started = Instant::now();
    let mut response = None;
    for path in GENERATE_ENDPOINTS {
        let attempt = service.request(
            "POST",
            path,
            Some(data.as_bytes()),
            None,
            deadline.saturating_sub(started.elapsed()),
            cancelled,
        )?;
        let missing = route_missing(&attempt);
        response = Some(attempt);
        if !missing {
            break;
        }
    }
    let response = response.expect("at least one generation route");
    if route_missing(&response) {
        return Err(eyre!("OpenCode does not serve a generation route"));
    }
    serde_json::from_slice(&response.body)
        .wrap_err("OpenCode returned an invalid generation response")
}

/// A 404 means the route is missing only when it isn't OpenCode's own tagged
/// error (such as "Model not found"), which the route answered.
fn route_missing(response: &crate::desktop::opencode_service::Response) -> bool {
    response.status == 404
        && !serde_json::from_slice::<serde_json::Value>(&response.body).is_ok_and(|value| {
            value.get("_tag").is_some()
                && value
                    .get("message")
                    .is_some_and(serde_json::Value::is_string)
        })
}

/// OpenCode answers a model it is still loading with "Model unavailable", and
/// a named model whose provider hasn't finished loading with "Model not found"
/// (#2849); either is asked once more within the same deadline. A request that
/// names no model never sees the latter.
pub(super) fn retryable_generation_error(message: &str, names_model: bool) -> bool {
    message.starts_with("Model unavailable:")
        || (names_model && message.starts_with("Model not found:"))
}

pub(super) fn wait_for_generation_retry(
    started: Instant,
    deadline: Duration,
    cancelled: &AtomicBool,
) -> Result<()> {
    let wait_started = Instant::now();
    while wait_started.elapsed() < Duration::from_millis(1_500) {
        if cancelled.load(Ordering::Acquire) {
            return Err(eyre!("OpenCode generation was cancelled"));
        }
        if started.elapsed() >= deadline {
            return Err(eyre!(
                "OpenCode generation exceeded {} seconds",
                deadline.as_secs()
            ));
        }
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_reset_retries_the_same_generation_once() {
        let mut requests = Vec::new();
        let result = generate_single_model(
            "test",
            Some(&super::super::go_model()),
            Instant::now(),
            Duration::from_secs(5),
            &AtomicBool::new(false),
            |body, remaining, _| {
                requests.push((body.to_owned(), remaining));
                if requests.len() == 1 {
                    Ok(Response::Error {
                        message: "ECONNRESET: upstream closed".into(),
                    })
                } else {
                    Ok(Response::Success {
                        data: ResponseData { text: "ok".into() },
                    })
                }
            },
        )
        .unwrap();
        assert_eq!(result, "ok");
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].0, requests[1].0);
        assert!(requests[0].1 > requests[1].1);
    }

    #[test]
    fn go_reset_stops_after_two_attempts_and_redacts_server_details() {
        let mut attempts = 0;
        let error = generate_single_model(
            "test",
            Some(&super::super::go_model()),
            Instant::now(),
            Duration::from_secs(5),
            &AtomicBool::new(false),
            |_, _, _| {
                attempts += 1;
                Ok(Response::Error {
                    message: "ECONNRESET: private detail".into(),
                })
            },
        )
        .unwrap_err();
        assert_eq!(attempts, 2);
        assert_eq!(
            error.to_string(),
            "OpenCode Go connection reset (ECONNRESET)"
        );
    }

    #[test]
    fn go_http_reset_is_retryable_without_exposing_provider_details() {
        let body = br#"{"_tag":"ProviderRequestError","providerID":"opencode-go","reason":"provider","message":"ECONNRESET: private upstream detail"}"#;
        let reply = decode_go_reply(502, body).unwrap();
        assert!(matches!(
            reply,
            Response::Error { message } if message == "ECONNRESET: OpenCode Go"
        ));
        let error = decode_go_reply(502, br#"{"message":"other private detail"}"#)
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "OpenCode Go HTTP 502");
    }
}
