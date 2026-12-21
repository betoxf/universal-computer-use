use clap::CommandFactory;
use std::collections::BTreeSet;
use std::path::Path;

use super::Cli;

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
    (
        "skills/agent-desktop-ffi/references/build-and-link.md",
        include_str!("../../skills/agent-desktop-ffi/references/build-and-link.md"),
    ),
    (
        "skills/agent-desktop-ffi/references/error-handling.md",
        include_str!("../../skills/agent-desktop-ffi/references/error-handling.md"),
    ),
    (
        "skills/agent-desktop-ffi/references/ownership.md",
        include_str!("../../skills/agent-desktop-ffi/references/ownership.md"),
    ),
    (
        "skills/agent-desktop-ffi/references/threading.md",
        include_str!("../../skills/agent-desktop-ffi/references/threading.md"),
    ),
];

const FFI_HEADER: &str = include_str!("../../crates/ffi/include/agent_desktop.h");

const SHELL_FENCES: &[&str] = &["", "sh", "bash", "shell", "zsh"];

fn root_command() -> clap::Command {
    Cli::command().subcommand(crate::mcp::command())
}

fn long_flags() -> BTreeSet<String> {
    fn walk(command: &clap::Command, flags: &mut BTreeSet<String>) {
        for argument in command.get_arguments() {
            if let Some(long) = argument.get_long() {
                flags.insert(format!("--{long}"));
            }
        }
        for subcommand in command.get_subcommands() {
            walk(subcommand, flags);
        }
    }
    let mut flags = BTreeSet::new();
    walk(&root_command(), &mut flags);
    flags
}

fn top_level_commands() -> BTreeSet<String> {
    root_command()
        .get_subcommands()
        .map(|command| command.get_name().to_owned())
        .filter(|name| name != "help")
        .collect()
}

/// Every whole `ad_*` identifier the FFI header names, so a truncated name is not
/// accepted as a prefix of a declared one.
fn header_symbols() -> BTreeSet<&'static str> {
    FFI_HEADER
        .split(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
        .filter(|symbol| symbol.starts_with("ad_") && symbol.len() > 3)
        .collect()
}

/// Fenced code blocks in a skill, with the info string that labels each one.
fn fenced_blocks(body: &str) -> Vec<(&str, String)> {
    let mut blocks = Vec::new();
    let mut language: Option<&str> = None;
    let mut current = String::new();
    for line in body.lines() {
        if let Some(info) = line.strip_prefix("```") {
            match language.take() {
                None => language = Some(info),
                Some(info) => blocks.push((info, std::mem::take(&mut current))),
            }
            continue;
        }
        if language.is_some() {
            current.push_str(line);
            current.push('\n');
        }
    }
    blocks
}

fn fence_language(info: &str) -> &str {
    info.split_whitespace().next().unwrap_or("")
}

fn strip_comment(line: &str) -> &str {
    match line.find('#') {
        Some(index) if index == 0 || line[..index].ends_with(char::is_whitespace) => &line[..index],
        _ => line,
    }
}

/// The shell statements of a fenced block, with comments removed and line
/// continuations joined.
fn shell_statements(block: &str) -> Vec<String> {
    let mut statements = Vec::new();
    let mut current = String::new();
    for line in block.lines() {
        let line = strip_comment(line).trim_end();
        let continued = line.ends_with('\\');
        let line = if continued {
            line[..line.len() - 1].trim_end()
        } else {
            line
        };
        if current.is_empty() {
            current.push_str(line);
        } else {
            current.push(' ');
            current.push_str(line.trim_start());
        }
        if !continued {
            statements.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        statements.push(current);
    }
    statements
}

fn command_line(statement: &str) -> Option<String> {
    let at = statement.find("agent-desktop ")?;
    Some(statement[at..].trim_end().to_owned())
}

/// The `agent-desktop` invocations a skill shows inside fenced shell examples.
fn fenced_invocations(body: &str) -> Vec<String> {
    fenced_blocks(body)
        .into_iter()
        .filter(|(language, _)| SHELL_FENCES.contains(&fence_language(language)))
        .flat_map(|(_, block)| shell_statements(&block))
        .filter_map(|statement| command_line(&statement))
        .collect()
}

/// Every `agent-desktop` invocation a skill shows, from inline code spans and
/// from fenced shell examples.
fn invocations(body: &str) -> Vec<String> {
    let mut lines: Vec<String> = body
        .match_indices("`agent-desktop ")
        .map(|marker| {
            let rest = &body[marker.0 + 1..];
            let end = rest.find('`').unwrap_or(rest.len());
            rest[..end].to_owned()
        })
        .collect();
    lines.extend(fenced_invocations(body));
    lines
}

fn invocation_words(line: &str) -> Vec<&str> {
    line.strip_prefix("agent-desktop ")
        .unwrap_or(line)
        .split(|character: char| character.is_whitespace() || character == '`' || character == '=')
        .filter(|word| !word.is_empty())
        .collect()
}

fn unknown_commands(skills: &[(&str, &str)]) -> Vec<String> {
    let commands = top_level_commands();
    let mut unknown = BTreeSet::new();
    for (path, body) in skills {
        for line in invocations(body) {
            let token = invocation_words(&line).first().copied().unwrap_or("");
            if token.is_empty() || token.starts_with('-') || token.starts_with('<') {
                continue;
            }
            if !commands.contains(token) {
                unknown.insert(format!("{path}: agent-desktop {token}"));
            }
        }
    }
    unknown.into_iter().collect()
}

fn unknown_flags(skills: &[(&str, &str)]) -> Vec<String> {
    let flags = long_flags();
    let external = ["--profile", "--force-renderer-accessibility"];
    let mut unknown = BTreeSet::new();
    for (path, body) in skills {
        let mut rest = *body;
        while let Some(at) = rest.find("`--") {
            rest = &rest[at + 1..];
            let token = rest
                .split(|character: char| {
                    character.is_whitespace() || character == '`' || character == '='
                })
                .next()
                .unwrap_or("");
            if token.len() > 2
                && !matches!(token, "--help" | "--version")
                && !external.contains(&token)
                && !flags.contains(token)
            {
                unknown.insert(format!("{path}: {token}"));
            }
        }
        for line in fenced_invocations(body) {
            for token in invocation_words(&line).into_iter().skip(1) {
                if token == "--" {
                    break;
                }
                if token.len() > 2
                    && token.starts_with("--")
                    && !matches!(token, "--help" | "--version")
                    && !external.contains(&token)
                    && !flags.contains(token)
                {
                    unknown.insert(format!("{path}: {token}"));
                }
            }
        }
    }
    unknown.into_iter().collect()
}

fn unknown_symbols(skills: &[(&str, &str)]) -> Vec<String> {
    let symbols = header_symbols();
    let mut missing = BTreeSet::new();
    for (path, body) in skills.iter().filter(|(path, _)| path.contains("ffi")) {
        let mut rest = *body;
        while let Some(at) = rest.find("`ad_") {
            rest = &rest[at + 1..];
            let token = rest
                .split(|character: char| {
                    character.is_whitespace()
                        || character == '`'
                        || character == '('
                        || character == ')'
                        || character == ','
                })
                .next()
                .unwrap_or("")
                .trim_end_matches(['.', ';', ':']);
            if token.contains(['*', '{', '}']) || token.is_empty() {
                continue;
            }
            if !symbols.contains(token) {
                missing.insert(format!("{path}: {token}"));
            }
        }
    }
    missing.into_iter().collect()
}

#[test]
fn every_agent_desktop_invocation_names_a_real_command() {
    let unknown = unknown_commands(SKILLS);
    assert!(
        unknown.is_empty(),
        "skills name commands the CLI does not have:\n{}",
        unknown.join("\n")
    );
}

#[test]
fn every_flag_in_a_skill_exists_in_the_cli() {
    let unknown = unknown_flags(SKILLS);
    assert!(
        unknown.is_empty(),
        "skills name flags the CLI does not accept:\n{}",
        unknown.join("\n")
    );
}

#[test]
fn every_ad_symbol_in_an_ffi_skill_exists_in_the_header() {
    let missing = unknown_symbols(SKILLS);
    assert!(
        missing.is_empty(),
        "FFI skills name symbols the header does not export:\n{}",
        missing.join("\n")
    );
}

#[test]
fn fenced_examples_are_validated_like_inline_invocations() {
    let real = [(
        "synthetic/SKILL.md",
        "# S\n\n```bash\nagent-desktop snapshot --app \"<app>\"\n```\n",
    )];
    assert!(
        unknown_commands(&real).is_empty(),
        "a real command inside a fence must pass: {:?}",
        unknown_commands(&real)
    );
    assert!(
        unknown_flags(&real).is_empty(),
        "a real flag inside a fence must pass: {:?}",
        unknown_flags(&real)
    );
    let bogus = [(
        "synthetic/SKILL.md",
        "# S\n\n```bash\nagent-desktop frobnicate --invented-flag\n```\n",
    )];
    assert_eq!(
        unknown_commands(&bogus),
        vec!["synthetic/SKILL.md: agent-desktop frobnicate".to_owned()]
    );
    assert_eq!(
        unknown_flags(&bogus),
        vec!["synthetic/SKILL.md: --invented-flag".to_owned()]
    );
}

#[test]
fn a_truncated_ffi_symbol_name_is_reported() {
    let truncated = [(
        "skills/agent-desktop-ffi/SKILL.md",
        "Read `ad_last_error` for the reason.\n",
    )];
    assert_eq!(
        unknown_symbols(&truncated),
        vec!["skills/agent-desktop-ffi/SKILL.md: ad_last_error".to_owned()]
    );
    let declared = [(
        "skills/agent-desktop-ffi/SKILL.md",
        "Read `ad_last_error_code()` for the reason.\n",
    )];
    assert!(
        unknown_symbols(&declared).is_empty(),
        "a declared symbol must pass: {:?}",
        unknown_symbols(&declared)
    );
}

#[test]
fn every_repo_path_in_a_skill_exists() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repository root");
    let mut missing = Vec::new();
    for (path, body) in SKILLS {
        let mut rest = *body;
        while let Some(at) = rest.find('`') {
            rest = &rest[at + 1..];
            let end = rest.find('`').unwrap_or(rest.len());
            let token = &rest[..end];
            let token = token.split(':').next().unwrap_or(token);
            if !["crates/", "src/", "docs/", "scripts/", "tests/", "apps/"]
                .iter()
                .any(|prefix| token.starts_with(prefix))
            {
                continue;
            }
            if token
                .chars()
                .any(|character| matches!(character, '<' | '>' | '*' | '{' | '}' | '|'))
                || token.contains(' ')
            {
                continue;
            }
            if !root.join(token).exists() {
                missing.push(format!("{path}: {token}"));
            }
            rest = &rest[end.min(rest.len())..];
        }
    }
    assert!(
        missing.is_empty(),
        "skills name paths the repository does not have:\n{}",
        missing.join("\n")
    );
}
