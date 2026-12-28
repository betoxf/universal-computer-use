use super::*;
use agent_desktop_core::ErrorCode;
use std::collections::BTreeSet;

const ENVELOPE_DOCS: &[(&str, &str)] = &[
    (
        "docs/json-output.md",
        include_str!("../../docs/json-output.md"),
    ),
    (
        ".github/ISSUE_TEMPLATE/bug_report.yml",
        include_str!("../../.github/ISSUE_TEMPLATE/bug_report.yml"),
    ),
];

const ABI_DOCS: &[(&str, &str)] = &[(
    "skills/agent-desktop-ffi/references/build-and-link.md",
    include_str!("../../skills/agent-desktop-ffi/references/build-and-link.md"),
)];

const FFI_HEADER: &str = include_str!("../../crates/ffi/include/agent_desktop.h");
const FFI_API_DOCS: &str = include_str!("../../apps/docs/content/docs/ffi/api.mdx");
const DOCS_INDEX: &str = include_str!("../../apps/docs/content/docs/index.mdx");
const WAIT_REFERENCE: &str = include_str!("../../apps/docs/content/docs/commands/wait.mdx");
const HELD_INPUT_COMMANDS: &[&str] = &["key-down", "key-up", "mouse-down", "mouse-up"];

const SKILLS: &[(&str, &str)] = &[
    (
        "skills/agent-desktop/SKILL.md",
        include_str!("../../skills/agent-desktop/SKILL.md"),
    ),
    (
        "skills/agent-desktop-macos/SKILL.md",
        include_str!("../../skills/agent-desktop-macos/SKILL.md"),
    ),
    (
        "skills/agent-desktop-windows/SKILL.md",
        include_str!("../../skills/agent-desktop-windows/SKILL.md"),
    ),
    (
        "skills/agent-desktop-linux/SKILL.md",
        include_str!("../../skills/agent-desktop-linux/SKILL.md"),
    ),
    (
        "skills/agent-desktop-ffi/SKILL.md",
        include_str!("../../skills/agent-desktop-ffi/SKILL.md"),
    ),
];

const ERROR_CODE_DOCS: &[(&str, &str)] = &[
    (
        "docs/json-output.md",
        include_str!("../../docs/json-output.md"),
    ),
    (
        "apps/docs/content/docs/errors-and-recovery.mdx",
        include_str!("../../apps/docs/content/docs/errors-and-recovery.mdx"),
    ),
];

fn quoted_values_after<'a>(text: &'a str, marker: &str) -> Vec<&'a str> {
    text.match_indices(marker)
        .filter_map(|(at, _)| {
            let rest = text[at + marker.len()..].trim_start();
            let rest = rest.strip_prefix('"')?;
            rest.split('"').next()
        })
        .collect()
}

fn integers_after(text: &str, marker: &str) -> Vec<u32> {
    text.match_indices(marker)
        .filter_map(|(at, _)| {
            let digits: String = text[at + marker.len()..]
                .trim_start_matches([' ', '`', '=', '('])
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse().ok()
        })
        .collect()
}

#[test]
fn documented_envelope_versions_match_the_code_constant() {
    for (path, text) in ENVELOPE_DOCS {
        let found = [
            quoted_values_after(text, "\"version\":"),
            quoted_values_after(text, "version: "),
        ]
        .concat();
        assert!(
            !found.is_empty(),
            "{path} no longer shows an envelope version"
        );
        for version in found {
            assert_eq!(
                version,
                agent_desktop_core::response::output::ENVELOPE_VERSION,
                "{path} documents envelope version {version}"
            );
        }
    }
}

#[test]
fn documented_abi_major_matches_the_header() {
    let header_major = integers_after(FFI_HEADER, "#define AD_ABI_VERSION_MAJOR")[0];
    for (path, text) in ABI_DOCS {
        let found = [
            integers_after(text, "ad_init("),
            integers_after(text, "AD_ABI_VERSION_MAJOR"),
            integers_after(text, "AD_ABI_VERSION_MAJOR` is currently"),
            integers_after(text, "the ABI major, currently"),
            integers_after(text, "ABI major is"),
        ]
        .concat();
        assert!(!found.is_empty(), "{path} no longer states the ABI major");
        for major in found {
            assert_eq!(major, header_major, "{path} documents ABI major {major}");
        }
    }
}

fn header_enum_constants(header: &str) -> Vec<(&str, i64)> {
    header
        .lines()
        .filter_map(|line| {
            let (name, value) = line.trim().split_once(" = ")?;
            if !name.starts_with("AD_") {
                return None;
            }
            let value = value.strip_suffix(',')?.parse().ok()?;
            Some((name, value))
        })
        .collect()
}

#[test]
fn documented_ffi_enum_constants_match_the_header() {
    let constants = header_enum_constants(FFI_HEADER);
    assert!(
        constants.len() >= 100,
        "agent_desktop.h parsing found {} enum constants, expected the full set",
        constants.len()
    );
    for (name, value) in constants {
        let documented = format!("<code>{name}</code> {value}");
        assert!(
            FFI_API_DOCS.contains(&documented),
            "apps/docs/content/docs/ffi/api.mdx must list {documented}"
        );
    }
}

#[test]
fn documented_command_counts_match_the_cli() {
    let total = cli_command_names()
        .iter()
        .filter(|name| name.as_str() != "help")
        .count();
    assert!(
        DOCS_INDEX.contains(&format!("the same {total} command names")),
        "apps/docs/content/docs/index.mdx must state {total} command names"
    );
    for held in HELD_INPUT_COMMANDS {
        assert!(
            DOCS_INDEX.contains(&format!("`{held}`")),
            "apps/docs/content/docs/index.mdx must name `{held}` as failing closed"
        );
    }
}

/// The wait reference documents every flag the `wait` subcommand accepts, so a
/// new wait mode cannot ship without its line in the reference. The flags come
/// from the clap tree the binary runs, never from a list kept beside the docs.
#[test]
fn wait_reference_documents_every_wait_flag() {
    let wait = Cli::command()
        .get_subcommands()
        .find(|command| command.get_name() == "wait")
        .expect("the wait subcommand exists")
        .clone();
    let mut flags = wait
        .get_arguments()
        .filter(|argument| !matches!(argument.get_id().as_str(), "help" | "version"))
        .filter_map(|argument| argument.get_long())
        .collect::<Vec<_>>();
    flags.sort_unstable();
    assert!(
        flags.contains(&"surface"),
        "wait accepts --surface: {flags:?}"
    );
    for flag in flags {
        assert!(
            documents_flag(WAIT_REFERENCE, flag),
            "apps/docs/content/docs/commands/wait.mdx does not document --{flag}"
        );
    }
}

/// Whether `reference` names `flag` as a whole flag: a `--window` line does not
/// document `--window-id`, and a longer flag containing the name documents
/// nothing.
fn documents_flag(reference: &str, flag: &str) -> bool {
    let named = format!("--{flag}");
    reference.match_indices(&named).any(|(at, matched)| {
        reference[at + matched.len()..]
            .chars()
            .next()
            .is_none_or(|next| !(next.is_ascii_alphanumeric() || next == '-'))
    })
}

fn error_codes_in_markdown_table(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter_map(|line| {
            let code = line.trim_start().strip_prefix("| `")?.split('`').next()?;
            (code.len() > 2 && code.chars().all(|c| c.is_ascii_uppercase() || c == '_'))
                .then(|| code.to_owned())
        })
        .collect()
}

fn error_codes_in_html_table(text: &str) -> BTreeSet<String> {
    let section = text.split("## Error codes").nth(1).unwrap_or_default();
    let table = section.split("</table>").next().unwrap_or_default();
    table
        .lines()
        .filter(|line| line.trim_start().starts_with("<tr>"))
        .filter_map(|row| {
            let first_cell = row.split("<td>").nth(1)?;
            let code = first_cell.split("<code>").nth(1)?.split("</code>").next()?;
            (code.len() > 2 && code.chars().all(|c| c.is_ascii_uppercase() || c == '_'))
                .then(|| code.to_owned())
        })
        .collect()
}

/// Every error code the envelope can carry has exactly one row in both the
/// contract and the user-facing page, and the page's count matches.
#[test]
fn documented_error_codes_match_the_enum() {
    let expected: BTreeSet<String> = ErrorCode::ALL
        .iter()
        .map(|code| code.as_str().to_owned())
        .collect();
    assert_eq!(
        expected.len(),
        ErrorCode::ALL.len(),
        "two ErrorCode variants share one code"
    );
    for (path, text) in ERROR_CODE_DOCS {
        let found = if path.ends_with(".mdx") {
            error_codes_in_html_table(text)
        } else {
            error_codes_in_markdown_table(text)
        };
        assert_eq!(&found, &expected, "{path} error-code table drifted");
    }
    let page = ERROR_CODE_DOCS[1].1;
    let claims = code_count_claims(page);
    assert!(
        !claims.is_empty(),
        "apps/docs/content/docs/errors-and-recovery.mdx no longer states how many codes it lists"
    );
    for claim in claims {
        assert_eq!(
            claim,
            ErrorCode::ALL.len() as u32,
            "errors-and-recovery.mdx states {claim} error codes; the enum has {}",
            ErrorCode::ALL.len()
        );
    }
}

fn code_count_claims(text: &str) -> Vec<u32> {
    let mut claims = Vec::new();
    for marker in ["all ", "One of the "] {
        for (at, matched) in text.match_indices(marker) {
            let rest = &text[at + matched.len()..];
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if digits.is_empty() {
                continue;
            }
            let after = &rest[digits.len()..];
            if after.starts_with(" error codes") || after.starts_with(" codes") {
                if let Ok(claim) = digits.parse() {
                    claims.push(claim);
                }
            }
        }
    }
    claims
}

/// Every command name is documented in a shipped skill. The list comes from the
/// clap tree the binary runs, so a new command cannot ship without its line in
/// the skill an agent reads.
#[test]
fn every_command_name_is_documented_in_a_skill() {
    for command in Cli::command()
        .get_subcommands()
        .map(|command| command.get_name().to_owned())
        .filter(|name| name != "help")
    {
        assert!(
            SKILLS
                .iter()
                .any(|(_, body)| mentions_command(body, &command)),
            "no shipped skill documents the `{command}` command"
        );
    }
}

/// An envelope field, an identifier or a longer word never documents a command.
#[test]
fn a_word_in_prose_does_not_document_a_command() {
    assert!(!mentions_command(
        "the tree reports a maximized window",
        "maximize"
    ));
    assert!(!mentions_command(r#"{ "version": "2.7" }"#, "version"));
    assert!(!mentions_command("ad_abi_version()", "version"));
    assert!(mentions_command("Read `version` for the build.", "version"));
    assert!(mentions_command("agent-desktop version", "version"));
}

/// Whether `body` documents `command` as a command: a backticked name or an
/// `agent-desktop <command>` invocation. A word that appears in prose, an
/// envelope field or another identifier does not document it.
fn mentions_command(body: &str, command: &str) -> bool {
    if body.contains(&format!("`{command}`")) {
        return true;
    }
    let invocation = format!("agent-desktop {command}");
    body.match_indices(&invocation).any(|(at, _)| {
        let after = body[at + invocation.len()..].chars().next();
        !after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    })
}
