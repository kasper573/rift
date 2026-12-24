use bevy::app::AppExit;
use std::sync::Arc;

use engine::core::jobs;
use engine::core::os::{Http, Profile, SignIn, StartParams, exit_when_stdin_closes};
use engine::core::timeline;
use engine::core::update;
use engine::systems::client_app;
use engine::systems::launch::{
    AuthMode, BUILD_INFO_FLAG, CLIENT_ENV_PREFIX, ClientConfig, LaunchSettings, build_info_line,
};

service::windowed_allocator!();

fn main() -> AppExit {
    timeline::start();
    if std::env::args().any(|arg| arg == BUILD_INFO_FLAG) {
        println!("{}", build_info_line());
        return AppExit::Success;
    }
    let settings = LaunchSettings::of_this_binary();
    let config: ClientConfig = settings.get(CLIENT_ENV_PREFIX);
    let http = Http::default();
    let sign_in = match (config.access_token, config.auth) {
        (Some(token), _) => SignIn::Token(token),
        (None, AuthMode::Fake) => SignIn::AnyAccount,
        (None, AuthMode::Oidc) => SignIn::Browser(Arc::new(oidc::BrowserSignIn::new(
            settings.get(oidc::ENV_PREFIX),
            http.0.clone(),
        ))),
    };
    let params = StartParams {
        sign_in,
        game_server_url: config.game_server_url,
        other_build: update::answer(
            config.releases_url.as_deref(),
            update::release_key(),
            config.updated_from.as_deref(),
        ),
        strict_settings: config.strict_settings,
    };
    let profile = Profile(settings.path(&config.profile_dir));
    profile.install_derived(config.derived_most);
    let mut app = client_app(profile, http, params, config.probe);
    if config.exit_on_stdin_eof {
        exit_when_stdin_closes(&mut app);
    }
    jobs::run(&mut app)
}
