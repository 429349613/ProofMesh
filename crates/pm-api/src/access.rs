use axum::{
    extract::FromRequestParts,
    http::{HeaderMap, header, request::Parts},
};
use pm_core::{Error, auth::Actor};
use std::sync::Arc;

use crate::{Api, ApiError};

pub(super) fn credential(headers: &HeaderMap) -> Option<&str> {
    // An explicit Authorization header always wins, even if malformed.
    if let Some(header) = headers.get(header::AUTHORIZATION) {
        if headers.get_all(header::AUTHORIZATION).iter().count() != 1 {
            return None;
        }
        let (scheme, token) = header.to_str().ok()?.split_once(' ')?;
        let token = token.trim();
        return (scheme.eq_ignore_ascii_case("Bearer") && !token.is_empty()).then_some(token);
    }
    let mut cookies = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().strip_prefix("__Host-proofmesh_session="));
    let value = cookies.next()?;
    let suffix = value.strip_prefix("pm_web_")?;
    (cookies.next().is_none()
        && suffix.len() == 43
        && suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
    .then_some(value)
}

pub(super) async fn identify(api: &Api, headers: &HeaderMap) -> pm_core::Result<Actor> {
    api.auth
        .authenticate(credential(headers).ok_or(Error::Unauthorized)?)
        .await
}

pub(super) struct Member(pub Actor);
pub(super) struct Participant(pub Actor);

impl FromRequestParts<Arc<Api>> for Member {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, api: &Arc<Api>) -> Result<Self, ApiError> {
        Ok(Self(identify(api, &parts.headers).await?))
    }
}

impl FromRequestParts<Arc<Api>> for Participant {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, api: &Arc<Api>) -> Result<Self, ApiError> {
        let actor = identify(api, &parts.headers).await?;
        actor.require_participant()?;
        Ok(Self(actor))
    }
}
