use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use engine::core::content::Content;
use engine::systems::account::AccountId;
use engine::systems::launch::{TEST_CHARACTER_ROUTE, TestCharacterRequest};
use engine::systems::player::characters::OnlineCharacters;
use engine::systems::player::snapshot::JoinAs;
use engine::systems::staging::{STAGING_ROUTE, Staging};

use crate::asking::{Auth, parse_in};

/// The test characters handed out to the accounts that asked for one, each until its account signs in
/// and joins as it.
#[derive(Clone)]
pub struct TestCharacters {
    pending: Arc<Mutex<HashMap<AccountId, JoinAs>>>,
    online: OnlineCharacters,
    stages: Sender<StageAsked>,
}

impl TestCharacters {
    /// Hands out test characters to accounts none of whose characters is `online`, and sends every
    /// scene asked for to `stages`.
    pub fn new(online: OnlineCharacters, stages: Sender<StageAsked>) -> TestCharacters {
        TestCharacters {
            pending: Arc::default(),
            online,
            stages,
        }
    }

    pub fn take(&self, account: &AccountId) -> Option<JoinAs> {
        self.pending.lock().expect("pending lock").remove(account)
    }

    /// The name of the test character staged for `account`, waiting for it to join.
    pub fn staged(&self, account: &AccountId) -> Option<String> {
        self.pending
            .lock()
            .expect("pending lock")
            .get(account)
            .map(|join_as| join_as.snapshot.name.clone())
    }
}

/// A scene asked for the character of `account`, and where to tell how it went.
pub struct StageAsked {
    pub account: AccountId,
    pub staging: Staging,
    pub answer: tokio::sync::oneshot::Sender<Result<(), String>>,
}

/// Where an account asks for a test character and for a scene around it: nowhere on a server that
/// hands out none.
pub fn routes(characters: Option<TestCharacters>, auth: Auth, content: Content) -> Router {
    let Some(characters) = characters else {
        return Router::new();
    };
    Router::new()
        .route(TEST_CHARACTER_ROUTE, post(test_character))
        .route(STAGING_ROUTE, post(stage_scene))
        .with_state(Desk {
            characters,
            auth,
            content,
        })
}

#[derive(Clone)]
struct Desk {
    characters: TestCharacters,
    auth: Auth,
    content: Content,
}

async fn test_character(State(desk): State<Desk>, headers: HeaderMap, body: String) -> Response {
    let identity = match desk.auth.identity(&desk.content, &headers) {
        Ok(identity) => identity,
        Err(status) => return status.into_response(),
    };
    let request = match parse_in::<TestCharacterRequest>(&desk.content, &body) {
        Ok(request) => request,
        Err(rejection) => return rejection.into_response(),
    };
    let join_as = match request.staged(&desk.content) {
        Ok(join_as) => join_as,
        Err(problem) => return (StatusCode::BAD_REQUEST, problem).into_response(),
    };
    if desk.characters.online.of(&identity.id).is_some() {
        return (StatusCode::CONFLICT, "already in a world").into_response();
    }
    desk.characters
        .pending
        .lock()
        .expect("pending lock")
        .insert(identity.id, join_as);
    StatusCode::NO_CONTENT.into_response()
}

async fn stage_scene(State(desk): State<Desk>, headers: HeaderMap, body: String) -> Response {
    let identity = match desk.auth.identity(&desk.content, &headers) {
        Ok(identity) => identity,
        Err(status) => return status.into_response(),
    };
    let staging = match parse_in::<Staging>(&desk.content, &body) {
        Ok(staging) => staging,
        Err(rejection) => return rejection.into_response(),
    };
    let (answer, staged) = tokio::sync::oneshot::channel();
    let asked = StageAsked {
        account: identity.id,
        staging,
        answer,
    };
    if desk.characters.stages.send(asked).is_err() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    match staged.await {
        Ok(Ok(())) => StatusCode::NO_CONTENT.into_response(),
        Ok(Err(problem)) => (StatusCode::CONFLICT, problem).into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}
