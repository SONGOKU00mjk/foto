//! Small shared helpers.

use std::time::{SystemTime, UNIX_EPOCH};

/// Split a command line into arguments.
///
/// Supports whitespace separation, double quotes and backslash escapes, which
/// covers desktop `Exec` values and simple `terminal = "foot -e"` configs.
pub fn split_command_line(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut in_quotes = false;
    let mut chars = input.chars();

    while let Some(c) = chars.next() {
        if in_quotes {
            match c {
                '\\' => {
                    if let Some(next) = chars.next() {
                        if next == '"' || next == '\\' || next == '`' || next == '$' {
                            current.push(next);
                        } else {
                            current.push('\\');
                            current.push(next);
                        }
                    } else {
                        current.push('\\');
                    }
                }
                '"' => in_quotes = false,
                _ => current.push(c),
            }
        } else {
            match c {
                '\\' => {
                    in_token = true;
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                '"' => {
                    in_quotes = true;
                    in_token = true;
                }
                c if c.is_whitespace() => {
                    if in_token {
                        args.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                }
                _ => {
                    current.push(c);
                    in_token = true;
                }
            }
        }
    }
    if in_token {
        args.push(current);
    }
    let _ = in_quotes;
    args
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_plain_and_quoted_arguments() {
        assert_eq!(split_command_line("foot --hold"), vec!["foot", "--hold"]);
        assert_eq!(
            split_command_line("app --name \"two words\" --flag"),
            vec!["app", "--name", "two words", "--flag"]
        );
        assert_eq!(split_command_line(""), Vec::<String>::new());
        assert_eq!(split_command_line("a \"\" b"), vec!["a", "", "b"]);
    }

    #[test]
    fn handles_escapes() {
        assert_eq!(
            split_command_line(r#"prog a\ b \"q\""#),
            vec!["prog", "a b", "\"q\""]
        );
    }
}
