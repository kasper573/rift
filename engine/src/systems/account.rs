use bevy_ecs::component::Component;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{Content, RowCheck, SchemaMark};
use crate::core::net::auth::TokenClaims;
use crate::systems::GameSettings;

#[derive(Component, Clone, Debug, PartialEq, Eq)]
#[component(immutable)]
pub struct AccountIdentity {
    pub id: AccountId,
    pub name: String,
    pub roles: Vec<RoleWord>,
}

/// The stable id an account's sign-in gives it: what is saved about a character is saved under it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AccountId(pub String);

impl AccountIdentity {
    /// The account `claims` sign in, with the roles they grant it in the game `content` holds.
    pub fn of(content: &Content, claims: TokenClaims) -> AccountIdentity {
        let roles = content
            .built::<GameSettings>()
            .roles
            .iter()
            .filter(|role| claims.listed(&role.claim).contains(&role.value))
            .map(|role| role.word.clone())
            .collect();
        AccountIdentity {
            name: claims.display_name(),
            id: AccountId(claims.sub),
            roles,
        }
    }

    /// Whether the account holds any of `roles`.
    pub fn holds_any(&self, roles: &[RoleWord]) -> bool {
        roles.iter().any(|role| self.roles.contains(role))
    }
}

/// What a command names a role of the game's settings by.
#[derive(JsonSchema, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
#[schemars(transform = SchemaMark::Role.with(true))]
pub struct RoleWord(pub String);

/// A standing some accounts hold, by which a game lets them do what others may not. An account
/// holds it when the access token it signed in with lists `value` in its claim `claim`.
#[derive(JsonSchema, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = SchemaMark::Tabled.with(true))]
pub struct AccountRole {
    /// The word it is named by, wherever a command asks for it.
    #[schemars(transform = SchemaMark::Identity.with(true))]
    pub word: RoleWord,
    /// What the role is called.
    pub name: String,
    /// Where the sign-in's token lists what its account may do: a JSON pointer into its claims.
    ///
    /// It leads to a list or to words with spaces between them.
    #[schemars(transform = SchemaMark::Explained.with(true))]
    #[schemars(title = "Where the sign-in lists it")]
    pub claim: String,
    /// What the token lists there for an account that holds the role.
    #[schemars(transform = SchemaMark::Explained.with(true))]
    pub value: String,
}

impl AccountRole {
    /// Refuses, at `pointer` of the settings, roles that share a word, and one no sign-in could
    /// grant or that any sign-in might by saying nothing.
    pub fn check_all(roles: &[AccountRole], pointer: &str, check: &mut RowCheck) {
        for (index, role) in roles.iter().enumerate() {
            let at = format!("{pointer}/{index}");
            for (field, text) in [("word", &role.word.0), ("name", &role.name)] {
                check.text(format!("{at}/{field}"), text, 1, 100);
            }
            if role.value.is_empty() {
                check.gap(
                    format!("{at}/value"),
                    "nothing",
                    "what the claim lists for it",
                );
            } else {
                check.text(format!("{at}/value"), &role.value, 1, 100);
            }
            if roles[..index]
                .iter()
                .any(|earlier| earlier.word == role.word)
            {
                check.error(
                    format!("{at}/word"),
                    "word twice",
                    &role.word.0,
                    "a word of its own for each role, as commands name it by",
                );
            }
            if role.claim.is_empty() {
                check.gap(
                    format!("{at}/claim"),
                    "nothing",
                    "where the sign-in lists it, such as /realm_access/roles",
                );
            } else if !role.claim.starts_with('/') {
                check.error(
                    format!("{at}/claim"),
                    "not a pointer",
                    &role.claim,
                    "a JSON pointer into the token, such as /realm_access/roles",
                );
            }
        }
    }
}
