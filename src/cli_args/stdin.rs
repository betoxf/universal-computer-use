use crate::Commands;
use agent_desktop_core::AppError;
use std::io::{IsTerminal, Read};

const MAX_STDIN_BYTES: usize = 128 * 1024;
const BATCH_STDIN_ARGUMENT: &str = "-";
const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

pub(crate) fn resolve_stdin_text(
    command: &mut Commands,
    reader: impl Read + IsTerminal,
) -> Result<(), AppError> {
    let terminal = reader.is_terminal();
    resolve_input(command, reader, terminal)
}

fn resolve_input(
    command: &mut Commands,
    reader: impl Read,
    terminal: bool,
) -> Result<(), AppError> {
    if let Commands::Batch(args) = command
        && args.commands_json == BATCH_STDIN_ARGUMENT
    {
        refuse_terminal(terminal, "batch -")?;
        args.commands_json = read_batch_json(reader)?;
        args.from_stdin = true;
    } else if let Some(value) = input(command) {
        refuse_terminal(terminal, "--stdin")?;
        *value = Some(read_text(reader)?);
    }
    Ok(())
}

/// Reads the batch array from stdin. The batch limit is applied to the bytes
/// after a leading byte order mark, before any UTF-8 decode, so a character cut
/// at the limit reports the size instead of a decode failure.
fn read_batch_json(mut reader: impl Read) -> Result<String, AppError> {
    let mut mark = [0u8; UTF8_BOM.len()];
    let marked = read_available(&mut reader, &mut mark)?;
    let mut bytes = Vec::new();
    if !mark[..marked].starts_with(UTF8_BOM) {
        bytes.extend_from_slice(&mark[..marked]);
    }
    let remaining = crate::batch::preparation::MAX_BATCH_JSON_BYTES.saturating_sub(bytes.len());
    bytes.extend(read_capped(reader, remaining)?);
    crate::batch::preparation::check_json_size(bytes.len())?;
    decode(bytes)
}

fn refuse_terminal(terminal: bool, source: &str) -> Result<(), AppError> {
    if terminal {
        return Err(AppError::invalid_input(format!(
            "{source} requires a pipe or redirected file"
        )));
    }
    Ok(())
}

pub(crate) fn input(command: &mut Commands) -> Option<&mut Option<String>> {
    match command {
        Commands::Type(args) if args.stdin => Some(&mut args.text),
        Commands::SetValue(args) if args.stdin => Some(&mut args.value),
        Commands::ClipboardSet(args) if args.stdin => Some(&mut args.text),
        _ => None,
    }
}

/// The same commands `input` names: each one carries text the caller asked to
/// write. A batch that reads its JSON from stdin repeats that text in the
/// readback and in error details, so those results must drop it.
pub(crate) fn is_sensitive_text_command(command: &Commands) -> bool {
    matches!(
        command,
        Commands::Type(_) | Commands::SetValue(_) | Commands::ClipboardSet(_)
    )
}

pub(crate) fn redact_result(
    mut result: Result<serde_json::Value, AppError>,
    stdin: bool,
) -> Result<serde_json::Value, AppError> {
    if stdin {
        let data = match &mut result {
            Ok(data) => Some(data),
            Err(AppError::Adapter(error)) => error.details.as_mut(),
            _ => None,
        };
        if let Some(data) = data {
            omit_values(data);
        }
    }
    result
}

fn omit_values(data: &mut serde_json::Value) {
    match data {
        serde_json::Value::Object(fields) => {
            fields.remove("value");
            fields.values_mut().for_each(omit_values);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(omit_values),
        _ => {}
    }
}

pub(crate) fn read_text(reader: impl Read) -> Result<String, AppError> {
    let bytes = read_capped(reader, MAX_STDIN_BYTES)?;
    validate_bytes(&bytes)?;
    decode(bytes)
}

/// Reads at most `limit + 1` bytes, so the caller can tell an input over `limit` from one at it.
fn read_capped(reader: impl Read, limit: usize) -> Result<Vec<u8>, AppError> {
    let mut bytes = Vec::new();
    reader
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| AppError::invalid_input("Could not read text from stdin"))?;
    Ok(bytes)
}

/// Fills `prefix` until it is full or the input ends, so a byte order mark split
/// across reads is still read whole.
fn read_available(reader: &mut impl Read, prefix: &mut [u8]) -> Result<usize, AppError> {
    let mut filled = 0;
    while filled < prefix.len() {
        match reader.read(&mut prefix[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(AppError::invalid_input("Could not read text from stdin")),
        }
    }
    Ok(filled)
}

fn decode(bytes: Vec<u8>) -> Result<String, AppError> {
    String::from_utf8(bytes)
        .map_err(|_| AppError::invalid_input("stdin must contain valid UTF-8 text"))
}

pub(crate) fn validate_bytes(bytes: &[u8]) -> Result<(), AppError> {
    if bytes.len() > MAX_STDIN_BYTES {
        return Err(AppError::invalid_input(
            "stdin text exceeds the 128 KiB limit",
        ));
    }
    if bytes.contains(&0) {
        return Err(AppError::invalid_input(
            "stdin text cannot contain NUL bytes",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "stdin_tests.rs"]
mod tests;
