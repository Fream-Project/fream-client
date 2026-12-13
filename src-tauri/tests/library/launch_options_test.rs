//! Tests for `src/library/launch_options.rs`, included there as child module `tests`

use super::*;
use crate::library::execution::ExecutionContext;
use std::collections::HashMap;
use std::path::PathBuf;

/// Helper Method: Env pairs as owned strings
///
/// # Arguments
/// * `pairs` - name and value
///
/// # Returns
/// List of pairs
fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// Without command everything is arguments
#[test]
fn without_command_everything_is_arguments() {
    let o = LaunchOptions::parse("  -fullscreen -nointro ");
    assert_eq!(o, LaunchOptions { args: "-fullscreen -nointro".into(), ..Default::default() });
    assert_eq!(LaunchOptions::parse(""), LaunchOptions::default());
}

/// Variables wrappers and arguments around command
#[test]
fn variables_wrappers_and_arguments_around_command() {
    let o = LaunchOptions::parse(r#"DXVK_HUD=fps PROTON_LOG=1 NAME="a b" gamemoderun mangohud %command% -fullscreen "-x y""#);
    assert_eq!(o.env, env(&[("DXVK_HUD", "fps"), ("PROTON_LOG", "1"), ("NAME", "a b")]));
    assert_eq!(o.wrapper, vec!["gamemoderun".to_string(), "mangohud".to_string()]);
    assert_eq!(o.args, r#"-fullscreen "-x y""#);
}

/// The users old option now means what it says
#[test]
fn the_users_old_option_now_means_what_it_says() {
    // Was passed to ACFC.exe literally as three arguments before
    let o = LaunchOptions::parse("SDL_VIDEO_DRIVER=wayland %command% -fullscreen");
    assert_eq!(o.env, env(&[("SDL_VIDEO_DRIVER", "wayland")]));
    assert!(o.wrapper.is_empty());
    assert_eq!(o.args, "-fullscreen");
}

/// Only leading words are variables
#[test]
fn only_leading_words_are_variables() {
    // As in a shell: after the first program word, `X=1` is an argument of that program
    let o = LaunchOptions::parse("A=1 taskset -c 0-3 B=2 %command%");
    assert_eq!(o.env, env(&[("A", "1")]));
    assert_eq!(o.wrapper, vec!["taskset", "-c", "0-3", "B=2"]);
    assert_eq!(o.args, "");
    // Not a variable name: a program word
    let o = LaunchOptions::parse("1X=2 =3 %command%");
    assert!(o.env.is_empty());
    assert_eq!(o.wrapper, vec!["1X=2", "=3"]);
    // Empty value is fine
    assert_eq!(LaunchOptions::parse("EMPTY= %command%").env, env(&[("EMPTY", "")]));
}

/// Only command or only variables
#[test]
fn only_command_or_only_variables() {
    assert_eq!(LaunchOptions::parse("%command%"), LaunchOptions::default());
    let o = LaunchOptions::parse("%command% -a %command%");
    assert_eq!(o.args, "-a %command%", "only the first stands for the start command");
}

/// Wrapping the start command
#[test]
fn wrapping_the_start_command() {
    let o = LaunchOptions::parse("gamemoderun taskset -c 2 %command%");
    let (program, args) = o.wrap(PathBuf::from("/proton/proton"), vec!["run".into(), "Game.exe".into()]);
    assert_eq!(program, PathBuf::from("gamemoderun"));
    assert_eq!(args, vec!["taskset", "-c", "2", "/proton/proton", "run", "Game.exe"]);

    let (program, args) = LaunchOptions::parse("-x").wrap(PathBuf::from("/game"), vec!["-a".into()]);
    assert_eq!((program, args), (PathBuf::from("/game"), vec!["-a".to_string()]));
}

/// Variables win over the plan but ld preload is joined
#[test]
fn variables_win_over_the_plan_but_ld_preload_is_joined() {
    let mut vars: HashMap<String, String> =
        [("WINEDLLOVERRIDES", "plan"), ("LD_PRELOAD", "/shim.so")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    LaunchOptions::parse("WINEDLLOVERRIDES=dinput8=n,b LD_PRELOAD=/mine.so NEW=1 %command%").apply_env(&mut vars);
    assert_eq!(vars["WINEDLLOVERRIDES"], "dinput8=n,b");
    assert_eq!(vars["LD_PRELOAD"], "/shim.so:/mine.so");
    assert_eq!(vars["NEW"], "1");
}

/// The plan placeholder gets only the arguments
#[test]
fn the_plan_placeholder_gets_only_the_arguments() {
    let ctx = ExecutionContext {
        launch_options: Some("DXVK_HUD=1 gamemoderun %command% -windowed".into()),
        ..Default::default()
    };
    assert_eq!(ctx.to_variable_map()["LAUNCH_OPTIONS"], "-windowed");
    let ctx = ExecutionContext { launch_options: Some("-old -style".into()), ..Default::default() };
    assert_eq!(ctx.to_variable_map()["LAUNCH_OPTIONS"], "-old -style");
}
