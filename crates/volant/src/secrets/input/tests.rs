// SPDX-License-Identifier: GPL-3.0-or-later
//! Cases measured on ansible-core 2.22.1.

use super::*;

fn named(text: &str) -> Result<Vec<String>, String> {
    named_in(text.as_bytes(), Path::new("/in.yml")).map_err(|err| err.to_string())
}

#[test]
fn a_file_names_its_secrets_in_yaml_or_json() {
    let secrets = Ok(vec!["one".to_string(), "t{{ '\\n' }}o".to_string()]);
    assert_eq!(
        named("version: 1\nsecrets:\n  - one\n  - !unsafe \"t{{ '\\\\n' }}o\"\n"),
        secrets
    );
    assert_eq!(
        named(r#"{"version": 1.0, "secrets": ["one", "t{{ '\\n' }}o"]}"#),
        secrets
    );
}

#[rstest::rstest]
#[case("version: 2\nsecrets: [hush]\n", "has an unsupported version 2;")]
#[case("version: true\nsecrets: [hush]\n", "has an unsupported version True;")]
#[case("version: '1'\nsecrets: [hush]\n", "has an unsupported version '1';")]
#[case("secrets: [hush]\n", "has an unsupported version None;")]
#[case("- hush\n", "must contain a mapping, not a list.")]
#[case("", "must contain a mapping, not a NoneType.")]
#[case("version: 1\nsecrets: hush\n", "must contain a 'secrets' list.")]
#[case(
    "version: 1\nsecrets: [hush, 1234567]\n",
    "entry secrets[1] must be a string, not a int."
)]
#[case(
    "version: 1\nsecrets: [2020-01-01]\n",
    "entry secrets[0] must be a string, not a date."
)]
#[case(
    "version: 1\nsecrets: [hush: : hush\n",
    "(source not shown: content redacted)"
)]
fn a_refused_file_never_shows_a_value(#[case] text: &str, #[case] said: &str) {
    let message = named(text).unwrap_err();
    assert!(message.contains(said), "{message}");
    assert!(
        !message.contains("hush") && !message.contains("1234567"),
        "{message}"
    );
}
