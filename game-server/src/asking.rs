use std::sync::{Arc, Mutex};

use axum::http::{HeaderMap, StatusCode, header};
use engine::core::content::id::Leaf;
use engine::core::content::{Content, ContentScope, with_content};
use engine::core::net::auth::TokenClaims;
use engine::systems::account::AccountIdentity;
use serde::de::DeserializeOwned;

/// How the server knows who asks something of it.
#[derive(Clone)]
pub enum Auth {
    Oidc(Arc<Mutex<oidc::TokenVerifier>>),
    Fake,
}

impl Auth {
    pub fn oidc(settings: oidc::TokenCheckSettings) -> Auth {
        let mut verifier = oidc::TokenVerifier::new(settings);
        match verifier.warm() {
            Ok(()) => println!("auth enabled, issuer {}", verifier.issuer()),
            Err(error) => println!(
                "auth enabled, issuer {} (jwks warm-up failed: {error})",
                verifier.issuer()
            ),
        }
        Auth::Oidc(Arc::new(Mutex::new(verifier)))
    }

    /// The account of the token `headers` carry.
    pub fn identity(
        &self,
        content: &Content,
        headers: &HeaderMap,
    ) -> Result<AccountIdentity, StatusCode> {
        let authorization = headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        let token = authorization
            .strip_prefix("Bearer ")
            .unwrap_or(authorization);
        let claims = match self {
            Auth::Oidc(verifier) => verifier
                .lock()
                .expect("verifier lock")
                .verify::<TokenClaims>(token)
                .ok(),
            Auth::Fake => TokenClaims::read_unverified(token),
        }
        .filter(|claims| !claims.sub.is_empty())
        .ok_or(StatusCode::UNAUTHORIZED)?;
        Ok(AccountIdentity::of(content, claims))
    }

    /// Whether it can tell who asks yet.
    pub fn ready(&self) -> bool {
        match self {
            Auth::Oidc(verifier) => verifier.lock().expect("verifier lock").ready(),
            Auth::Fake => true,
        }
    }
}

/// `body` read as what is asked, every file it names by its path one the game has.
pub fn parse_in<T: DeserializeOwned>(
    content: &Content,
    body: &str,
) -> Result<T, (StatusCode, String)> {
    let (parsed, scope) = with_content(ContentScope::of(content), || {
        serde_json::from_str::<T>(body)
    });
    let parsed = parsed.map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    match scope.leaves().iter().find_map(Leaf::reported) {
        Some(problem) => Err((StatusCode::BAD_REQUEST, problem.to_string())),
        None => Ok(parsed),
    }
}
