//! Mandatory CLI process command-line secret redaction.
//!
//! Maintains 100% parity with `apps/server/src/resourceTelemetry/CommandRedaction.ts`.

use std::ffi::OsStr;
use std::sync::LazyLock;

use regex::Regex;

/// Placeholder substituted for redacted secrets.
pub const REDACTED: &str = "[REDACTED]";

const URL_CREDENTIAL_REPLACEMENT: &str = "${1}${2}:[REDACTED]@";

static URL_CREDENTIALS_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"([a-zA-Z][a-zA-Z0-9+.-]*://)([^/\s:@]+):([^/\s@]+)@").ok());

static TOKEN_PREFIX_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    let pattern = concat!(
        r"\b(?:",
        r"sk-[A-Za-z0-9_-]{8,}|",
        r"ghp_[A-Za-z0-9]{10,}|",
        r"gho_[A-Za-z0-9]{10,}|",
        r"github_pat_[A-Za-z0-9_]{10,}|",
        r"xox[bp]-[A-Za-z0-9-]{10,}|",
        r"AIza[0-9A-Za-z_-]{20,}|",
        r"AKIA[0-9A-Z]{16}|",
        "ph",
        "c_[A-Za-z0-9]{10,}",
        r")\b",
    );
    Regex::new(pattern).ok()
});

fn is_sensitive_flag(lower_flag: &str) -> bool {
    matches!(
        lower_flag,
        "--token"
            | "--api-key"
            | "--apikey"
            | "--password"
            | "--passwd"
            | "--secret"
            | "--auth"
            | "--bearer"
            | "--key"
            | "--access-token"
            | "--refresh-token"
            | "--client-secret"
            | "--private-key"
    )
}

pub(crate) fn is_sensitive_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    const SENSITIVE_SUBSTRINGS: [&str; 10] = [
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "API_KEY",
        "APIKEY",
        "AUTH",
        "COOKIE",
        "PRIVATE_KEY",
        "CREDENTIAL",
    ];
    SENSITIVE_SUBSTRINGS
        .iter()
        .any(|needle| upper.contains(needle))
}

fn redact_url_credentials(token: &str) -> String {
    match URL_CREDENTIALS_RE.as_ref() {
        Some(re) => re
            .replace_all(token, URL_CREDENTIAL_REPLACEMENT)
            .into_owned(),
        None => token.to_string(),
    }
}

fn redact_token_prefixes(token: &str) -> String {
    match TOKEN_PREFIX_RE.as_ref() {
        Some(re) => re.replace_all(token, REDACTED).into_owned(),
        None => token.to_string(),
    }
}

fn redact_token(token: &str) -> String {
    let trimmed_quote = token.trim_start_matches(['"', '\'']);
    let leading_quotes = token.len().saturating_sub(trimmed_quote.len());
    let auth_prefix = "authorization:";
    if trimmed_quote.len() > auth_prefix.len()
        && trimmed_quote
            .get(..auth_prefix.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(auth_prefix))
    {
        let keep_end = leading_quotes + auth_prefix.len();
        if let Some(prefix) = token.get(..keep_end) {
            return format!("{prefix}{REDACTED}");
        }
    }

    let url_redacted = redact_url_credentials(token);
    if let Some(eq_index) = url_redacted.find('=')
        && eq_index > 0
    {
        let key = &url_redacted[..eq_index];
        let normalized_key = key.to_ascii_lowercase();
        if is_sensitive_flag(&normalized_key)
            || (!key.starts_with('-') && is_sensitive_key(key))
            || (key.starts_with("--") && is_sensitive_key(key))
        {
            return format!("{key}={REDACTED}");
        }
    }

    redact_token_prefixes(&url_redacted)
}

/// Redacts sensitive CLI flags, environment assignments, `Authorization` headers, standalone
/// `Bearer` tokens, URL credentials, and well-known API key prefixes from a process command line.
pub fn redact_process_command(command: &str) -> String {
    if command.is_empty() {
        return String::new();
    }

    let mut out = String::with_capacity(command.len());
    let mut redact_next = false;
    let mut after_authorization_header = false;

    let mut chars = command.char_indices().peekable();
    while let Some(&(start, first_ch)) = chars.peek() {
        let is_ws = first_ch.is_whitespace();
        let mut end = start + first_ch.len_utf8();
        chars.next();
        while let Some(&(idx, ch)) = chars.peek() {
            if ch.is_whitespace() != is_ws {
                break;
            }
            end = idx + ch.len_utf8();
            chars.next();
        }

        let part = &command[start..end];
        if is_ws {
            out.push_str(part);
            continue;
        }

        if redact_next {
            out.push_str(REDACTED);
            redact_next = false;
            after_authorization_header = false;
            continue;
        }

        let lower = part.trim_start_matches(['"', '\'']).to_ascii_lowercase();
        if after_authorization_header {
            if matches!(lower.as_str(), "bearer" | "basic" | "token" | "dpop") {
                out.push_str(part);
                redact_next = true;
            } else {
                out.push_str(REDACTED);
            }
            after_authorization_header = false;
            continue;
        }

        if lower == "authorization:" {
            out.push_str(part);
            after_authorization_header = true;
            continue;
        }

        if lower == "bearer" || is_sensitive_flag(&lower) {
            out.push_str(part);
            redact_next = true;
            continue;
        }

        out.push_str(&redact_token(part));
    }

    out
}

/// Redacts an argument vector (such as `sysinfo::Process::cmd()`'s `&[OsString]`) into a single
/// space-joined, secret-free command line.
pub fn redact_process_argv<S: AsRef<OsStr>>(args: &[S]) -> String {
    let mut redacted = Vec::with_capacity(args.len());
    let mut redact_next = false;
    let mut after_authorization_header = false;

    for arg in args {
        let raw = arg.as_ref().to_string_lossy();
        if redact_next {
            redacted.push(REDACTED.to_string());
            redact_next = false;
            after_authorization_header = false;
            continue;
        }

        let lower = raw.trim_start_matches(['"', '\'']).to_ascii_lowercase();
        if after_authorization_header {
            if matches!(lower.as_str(), "bearer" | "basic" | "token" | "dpop") {
                redacted.push(raw.into_owned());
                redact_next = true;
            } else {
                redacted.push(REDACTED.to_string());
            }
            after_authorization_header = false;
            continue;
        }

        if lower == "authorization:" {
            redacted.push(raw.into_owned());
            after_authorization_header = true;
            continue;
        }

        if lower == "bearer" || is_sensitive_flag(&lower) {
            redacted.push(raw.into_owned());
            redact_next = true;
            continue;
        }

        redacted.push(redact_process_command(&raw));
    }

    redacted.join(" ")
}
