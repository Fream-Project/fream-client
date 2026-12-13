use super::*;

/// Helper Method: Placeholder values from pairs
///
/// # Arguments
/// * `pairs` - name and value
///
/// # Returns
/// Map name to value
fn vars(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// Room nickname from any username
#[test]
fn room_nickname_from_any_username() {
    let v = vars(&[("USERNAME", "Jörg der Große!")]);
    // A room nickname: 4-20 of a-z A-Z 0-9 . _ - (space allowed by such programs, kept out here for shell quoting)
    assert_eq!(replace_text_options("{USERNAME_4_20_\"^a-zA-Z0-9._-\"}", &v), "J_rg_der_Gro_e_");
    assert_eq!(replace_text_options("-m \"{USERNAME_4_20_\"^a-zA-Z0-9._-\"_\"\"}@x\"", &v), "-m \"JrgderGroe@x\"");
}

/// Cuts and fills to the length
#[test]
fn cuts_and_fills_to_the_length() {
    let v = vars(&[("USERNAME", "Al"), ("LOBBY_NAME", "Eine sehr lange Lobby")]);
    assert_eq!(replace_text_options("{USERNAME_4_20}", &v), "Al__");
    assert_eq!(replace_text_options("{USERNAME_4_20_\"\"_\"x\"}", &v), "Alxx");
    assert_eq!(replace_text_options("{LOBBY_NAME_0_9}", &v), "Eine sehr");
    // 0 = no maximum, min larger than max: max wins
    assert_eq!(replace_text_options("{LOBBY_NAME_0_0}", &v), "Eine sehr lange Lobby");
    assert_eq!(replace_text_options("{USERNAME_8_3}", &v), "Al_");
}

/// Forbidden characters are replaced or removed
#[test]
fn forbidden_characters_are_replaced_or_removed() {
    let v = vars(&[("USERNAME", "a-b c\"d")]);
    assert_eq!(replace_text_options("{USERNAME_0_0_\" \\\"\"}", &v), "a-b_c_d");
    assert_eq!(replace_text_options("{USERNAME_0_0_\" \\\"\"_\"\"}", &v), "a-bcd");
    assert_eq!(replace_text_options("{USERNAME_0_0_\"\\-\"_\"+\"}", &v), "a+b c\"d");
    assert_eq!(replace_text_options("{USERNAME_0_0_\"- \"_\".\"}", &v), "a.b.c\"d");
}

/// Character sets
#[test]
fn character_sets() {
    let set = CharSet::parse("^a-zA-Z0-9._-");
    for ok in ['a', 'Z', '5', '.', '_', '-'] {
        assert!(!set.forbids(ok), "{} allowed", ok);
    }
    for bad in [' ', '!', 'ö', ':', '@'] {
        assert!(set.forbids(bad), "{} forbidden", bad);
    }
    assert!(CharSet::parse("\\^").forbids('^'));
    assert!(!CharSet::parse("z-a").forbids('A'));
    assert!(CharSet::parse("z-a").forbids('m'));
}

/// Plain and unknown placeholders stay
#[test]
fn plain_and_unknown_placeholders_stay() {
    let v = vars(&[("USERNAME", "Alice")]);
    // Plain names are the normal variables, other braces are left alone
    assert_eq!(replace_text_options("{USERNAME} {USERNAME_X} {OTHER_1_2} ${HOME}", &v), "{USERNAME} {USERNAME_X} {OTHER_1_2} ${HOME}");
    // Not available in this phase: the plain name, so the plan check reports it
    assert_eq!(replace_text_options("{LOBBY_NAME_4_20}", &v), "{LOBBY_NAME}");
}
